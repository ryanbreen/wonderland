//! Get a certificate: which one it is, the challenges, and what is kept of it.
use crate::acme::{self, Acme, Order, Pace, Problem};
use crate::answer::{self, Kind as How, Wanted};
use crate::cert::{self, Certificate};
use crate::conf::{Conf, Item, FOLDERS, OPTIONS};
use crate::keys::{self, Kind};
use crate::lineage::{self, Fresh, Lineage, VERSION};
use crate::options::{Value, Wrong};
use crate::{accounts, clock, files, site, stop, talk::shown, Failure, Run};
use bu_cipher::{ec, pem, private::Private};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What answers the challenges, in the words of its help. The plug-ins for the DNS follow.
const PLUGINS: [(&str, &str); 5] = [
    (
        "apache",
        "Answers the challenges through an Apache web server that runs, and installs certificates \
         in it.",
    ),
    (
        "nginx",
        "Answers the challenges through an nginx or teapot web server that runs, and installs \
         certificates in it.",
    ),
    (
        "standalone",
        "Answers the challenges with a small web server of its own, which listens on port 80 until \
         the authority has asked. For a machine where no web server runs. It has only HTTP \
         challenges, and so no wildcards.",
    ),
    (
        "webroot",
        "Puts the answers to the challenges into the folder .well-known/acme-challenge of a web \
         server that runs, which has to serve files from there. It has only HTTP challenges, and \
         so no wildcards.",
    ),
    (
        "manual",
        "Shows you the answers to the challenges, or gives them to a command of yours \
         (--manual-auth-hook), to put them where the authority looks.",
    ),
];
/// All of them with their descriptions.
pub fn plugins() -> impl Iterator<Item = (&'static str, &'static str)> {
    let dns = crate::dns::PLUGINS.iter().map(|own| (own.name, own.about));
    PLUGINS.into_iter().chain(dns)
}

/// The one with this name.
pub fn known(name: &str) -> Result<&'static str, Failure> {
    let own = plugins().map(|(own, _)| own).find(|own| *own == name);
    own.ok_or_else(|| {
        Failure::Plain(format!(
            "The requested {name} plugin does not appear to be installed"
        ))
    })
}

/// Which plug-in answers. The user is asked if no option says it.
pub fn plugin(run: &Run) -> Result<&'static str, Failure> {
    if let Some(name) = run.options.text("authenticator") {
        let name = known(name)?;
        let options = run.options;
        let folders = options.webroots.iter();
        let mut folders = folders.chain(options.folders.iter().map(|(_, folder)| folder));
        let missing = folders.find(|folder| name == "webroot" && !Path::new(folder).is_dir());
        if let Some(folder) = missing {
            return Err(Failure::Plain(format!(
                "{folder} does not exist or is not a directory"
            )));
        }
        if name == "manual" {
            crate::manual::check(run)?;
        }
        return Ok(name);
    }
    if run.talk.alone() {
        return Err(no_plugin());
    }
    let there = |name| site::Kind::named(name).is_none_or(|kind| kind.usable(run));
    let plugins = || plugins().filter(|(name, _)| there(name));
    let choices: Vec<_> = plugins()
        .map(|(name, about)| format!("{about} ({name})"))
        .collect();
    let chosen = run.talk.menu(
        "How would you like to authenticate with the ACME CA?",
        &choices,
    )?;
    let chosen = chosen.and_then(|index| plugins().nth(index));
    chosen.map(|(name, _)| name).ok_or_else(|| {
        Failure::Plain("authenticator could not be determined or is not installed".into())
    })
}

pub fn no_plugin() -> Failure {
    Failure::Plain(
        "Missing command line flags. For non-interactive execution, you will need to specify a \
         plugin on the command line.  Run with '--help plugins' to see a list of options, and see \
         https://eff.org/letsencrypt-plugins for more detail on what the plugins do and how to use \
         them."
            .into(),
    )
}
pub fn no_names() -> Failure {
    Failure::Plain(
        "Please specify --domains, or --installer that will help in domain names autodiscovery, or \
         --cert-name for an existing certificate name."
            .into(),
    )
}

/// "A", "A and B", or "A and 2 more domains".
fn several(names: &[String]) -> String {
    match names {
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [one, more @ ..] => format!("{one} and {} more domains", more.len()),
        [] => String::new(),
    }
}

/// How long an authority can take to look at the answers.
const CHALLENGES: Duration = Duration::from_secs(90);
/// The answers that a server did not find, for the names that have them.
struct Refused(Vec<String>);

/// Prove that the names of an order are ours. Err(Ok) are the names that were refused, if
/// that is what went wrong.
fn authorize(
    run: &Run,
    acme: &mut Acme,
    plugin: &str,
    order: &Order,
) -> Result<Result<(), Refused>, Failure> {
    let mut open = Vec::new();
    for url in &order.authorizations {
        let (own, _) = acme.authorization(url)?;
        match own.status.as_str() {
            "valid" => {}
            "pending" => open.push(own),
            status => {
                let name = &own.name;
                return Err(Failure::Unexpected(format!(
                    "The authorization of {name} is {status}"
                )));
            }
        }
    }
    if open.is_empty() {
        return Ok(Ok(()));
    }
    let print = acme
        .signer
        .as_ref()
        .map(|signer| signer.thumbprint())
        .unwrap_or_default();
    let kinds = answer::kinds(plugin, run.options.text("pref_challs"));
    if kinds.is_empty() {
        return Err(Failure::Plain(
            "None of the preferred challenges are supported by the selected plugin".into(),
        ));
    }
    let mut wanted = Vec::new();
    let mut challenges = Vec::new();
    for own in &open {
        let found = kinds.iter().find_map(|kind| {
            let mut all = own.challenges.iter();
            all.find(|one| one.kind == kind.name())
                .map(|one| (*kind, one))
        });
        let Some((kind, found)) = found else {
            return Err(Failure::Plain(
                "Client with the currently selected authenticator does not support any combination \
                 of challenges that will satisfy the CA."
                    .into(),
            ));
        };
        if !answer::is_token(&found.token) {
            return Err(Failure::Unexpected(format!(
                "The server's token for {} is no token",
                own.name
            )));
        }
        wanted.push(Wanted::new(kind, &own.name, &found.token, &print));
        challenges.push(found);
    }
    let answers = answer::put(run, plugin, &wanted)?;
    if run.options.on("debug_challenges") {
        let mut text = "Challenges loaded. Press continue to submit to CA.".to_string();
        if run.talk.verbose() {
            for one in &wanted {
                let what = match one.kind {
                    How::Http => "",
                    How::Dns => "the TXT record of ",
                };
                text += &format!(
                    "\n\nThe authority will ask for\n{what}{}\nand expects\n{}",
                    one.place(),
                    one.text
                );
            }
        } else {
            text += "\nPass \"-v\" for more info about challenges.";
        }
        run.talk.pause(&text)?;
    }
    for challenge in challenges {
        acme.ready(challenge)?;
    }
    run.talk.info("Waiting for verification...");
    let end = Instant::now() + CHALLENGES;
    let mut refused = Vec::new();
    for own in &open {
        let mut pace = Pace::new();
        loop {
            let (now, wait) = acme.authorization(&own.url)?;
            match now.status.as_str() {
                "valid" => break,
                "pending" | "processing" => {
                    pace.wait(
                        wait,
                        end,
                        "The server did not look at the challenges in time",
                    )?;
                }
                status => {
                    let problem = now.challenges.into_iter().find_map(|one| one.problem);
                    let problem = problem.unwrap_or_else(|| Problem {
                        kind: status.into(),
                        detail: "The server does not say why".into(),
                        ..Problem::default()
                    });
                    refused.push((own.name.clone(), problem));
                    break;
                }
            }
        }
    }
    refused.sort_by(|(a, _), (b, _)| a.cmp(b));
    if !refused.is_empty() {
        run.talk.notice(&report(run, plugin, &refused, &wanted));
    }
    run.talk.info("Cleaning up challenges");
    drop(answers);
    if refused.is_empty() {
        return Ok(Ok(()));
    }
    Ok(Err(Refused(
        refused.into_iter().map(|(name, _)| name).collect(),
    )))
}
fn report(run: &Run, plugin: &str, refused: &[(String, Problem)], wanted: &[Wanted]) -> String {
    let own = crate::title();
    let mut text = format!(
        "\n{own} failed to authenticate some domains (authenticator: {plugin}). The Certificate \
         Authority reported these problems:"
    );
    for (name, problem) in refused {
        let name = name.strip_prefix("*.").unwrap_or(name);
        text += &format!(
            "\n  Domain: {name}\n  Type:   {}\n  Detail: {}\n",
            problem.kind, problem.detail
        );
    }
    let hint = if plugin == "manual" {
        crate::manual::hint(run, wanted)
    } else if let Some(plugin) = crate::dns::plugin(plugin) {
        plugin.hint(run)
    } else if let Some(kind) = site::Kind::named(plugin) {
        let server = kind.title();
        format!(
            "verify the temporary {server} configuration changes made by {own}. Ensure that the \
             listed domains point to this {server} server and that it is accessible from the \
             internet."
        )
    } else if plugin == "standalone" {
        format!(
            "download the challenge files from the temporary standalone webserver started by {own} on \
             {}:{}. Ensure that the listed domains point to this machine and that it can accept \
             inbound connections from the internet.",
            run.options.text("http01_address").unwrap_or_default(),
            run.options.number("http01_port").unwrap_or(80),
        )
    } else {
        format!(
            "download the temporary challenge files created by {own}. Ensure that the listed domains serve \
             their content from the provided --webroot-path/-w and that files created there can be \
             downloaded from the internet."
        )
    };
    text + "\nHint: The Certificate Authority failed to " + &hint + "\n"
}

/// The key for a certificate.
enum Key {
    /// A new one, as a PEM file.
    New(String),
    /// The one that the last version has.
    Old(String),
    /// Somebody else's, whose request this is.
    None(Vec<u8>),
}
/// A certificate from the server.
struct Issued {
    cert: String,
    chain: String,
    leaf: Certificate,
}

/// Get a certificate for these names, or for those of them that pass their challenges if
/// that is allowed.
fn issue(
    run: &Run,
    acme: &mut Acme,
    plugin: &str,
    names: &[String],
    key: &Key,
    replaces: Option<&str>,
) -> Result<Issued, Failure> {
    let options = run.options;
    let there = |own: &&str| acme.directory.profiles.contains_key(*own);
    let required = options.text("required_profile");
    if let Some(own) = required.filter(|own| !there(own)) {
        // A server that knows no profiles would leave the wish out of its answer.
        let all: Vec<_> = acme.directory.profiles.keys().map(String::as_str).collect();
        let all = if all.is_empty() {
            "none".into()
        } else {
            all.join(", ")
        };
        return Err(Failure::Plain(format!(
            "The server does not offer the required profile \"{own}\". It offers: {}",
            acme::clean(&all)
        )));
    }
    let profile = required.or_else(|| options.text("preferred_profile").filter(there));
    let (own, csr) = match key {
        Key::New(text) | Key::Old(text) => {
            let own = Private::read(text.as_bytes(), &mut || None).map_err(|_| Failure::Told)?;
            (Some(own), None)
        }
        Key::None(raw) => (None, Some(raw)),
    };
    let subset = options.on("allow_subset_of_names");
    let patience = options.number("issuance_timeout").unwrap_or(90);
    let mut names = names.to_vec();
    let certificate = loop {
        stop::check()?;
        let refused = match acme.order(&names, profile, replaces) {
            Ok(order) => match authorize(run, acme, plugin, &order)? {
                Ok(()) => {
                    let made = match (&own, csr) {
                        (_, Some(csr)) => csr.clone(),
                        (Some(own), _) => cert::request(own, &names, options.on("must_staple"))
                            .map_err(|error| Failure::io("request", &error))?,
                        _ => return Err(Failure::Told),
                    };
                    let tests = options.on("dry_run").then(|| order.authorizations.clone());
                    // The time for the challenges does not count.
                    let end = Instant::now() + Duration::from_secs(patience.max(1) as u64);
                    let place = acme.finish(order, &made, end)?;
                    // So that the next test has something to do.
                    for url in tests.into_iter().flatten() {
                        if let Err(failure) = acme.deactivate(&url) {
                            run.talk.debug(&failure.text());
                        }
                    }
                    break place;
                }
                Err(Refused(refused)) => refused,
            },
            // A server can turn down single names at once.
            Err(Failure::Server(problem)) if subset && !problem.parts.is_empty() => {
                let own = problem.parts.iter().map(|(name, _)| name.clone());
                let own: Vec<_> = own.filter(|name| names.contains(name)).collect();
                if own.is_empty() {
                    return Err(Failure::Server(problem));
                }
                run.talk.warning(&problem.text());
                own
            }
            Err(failure) => return Err(failure),
        };
        if !subset {
            return Err(Failure::Plain("Some challenges have failed.".into()));
        }
        names.retain(|name| !refused.contains(name));
        if names.is_empty() {
            return Err(Failure::Plain("All challenges have failed.".into()));
        }
        run.talk.notice(&format!(
            "Unable to obtain a certificate with every requested domain. Retrying without: {}",
            refused.join(", ")
        ));
    };
    let (first, others) = acme.certificate(&certificate)?;
    let mut chain = split(&first)?;
    if let Some(wish) = options.text("preferred_chain") {
        let fits = |chain: &[Certificate]| {
            chain
                .last()
                .is_some_and(|last| last.issuer.as_deref() == Some(wish))
        };
        let mut found = fits(&chain);
        for url in others {
            if found {
                break;
            }
            let other = split(&acme.certificate(&url)?.0)?;
            if fits(&other) {
                (chain, found) = (other, true);
            }
        }
        if !found {
            run.talk.warning(&format!(
                "{} has been configured to prefer certificate chains with issuer '{wish}', but no \
                 chain from the CA matched this issuer. Using the default certificate chain \
                 instead.",
                crate::title()
            ));
        }
    }
    let leaf = chain.remove(0);
    if own
        .as_ref()
        .is_some_and(|own| !keys::matches(own, &leaf.raw))
    {
        return Err(Failure::Unexpected(
            "The server's certificate is for another key".into(),
        ));
    }
    // They go into the settings and to the hooks.
    let has = |name: &String| leaf.names.iter().any(|own| own.eq_ignore_ascii_case(name));
    let good = |name: &String| crate::options::domain(name).is_ok();
    if !names.iter().all(has) || !leaf.names.iter().all(good) {
        return Err(Failure::Unexpected(
            "The server's certificate is for other names".into(),
        ));
    }
    let text = |own: &Certificate| pem::encode("CERTIFICATE", &own.raw);
    Ok(Issued {
        cert: text(&leaf),
        chain: chain.iter().map(text).collect(),
        leaf,
    })
}
/// The certificates of a chain, of which there are two at least.
fn split(text: &str) -> Result<Vec<Certificate>, Failure> {
    let chain = Certificate::all(text.as_bytes()).unwrap_or_default();
    if chain.len() < 2 {
        return Err(Failure::Plain(
            "failed to parse fullchain into cert and chain: less than 2 certificates in chain"
                .into(),
        ));
    }
    Ok(chain)
}

fn kind_name(kind: Kind) -> &'static str {
    if matches!(kind, Kind::Rsa(_)) {
        "rsa"
    } else {
        "ecdsa"
    }
}
/// Settings of an older original can lack the kind of the key. Put in what is there.
pub fn note_kind(lineage: &mut Lineage) {
    if lineage.option("key_type").is_none() {
        let own = lineage.key().ok().and_then(|(_, key)| Kind::of(&key));
        if let Some(own) = own {
            lineage.conf.set(OPTIONS, "key_type", kind_name(own).into());
        }
    }
}
/// The kind of key to make: what the options of this run say, then what the settings of the
/// certificate say, and then what its key is.
fn kind(run: &Run, lineage: Option<&Lineage>, now: Option<Kind>) -> Result<Kind, Failure> {
    let typed = run.typed;
    let saved = |key: &str| lineage.and_then(|lineage| lineage.option(key));
    let known = |kind: &&str| matches!(*kind, "rsa" | "ecdsa");
    let kind = typed
        .text("key_type")
        .or_else(|| saved("key_type").filter(known))
        .or(now.map(kind_name))
        .unwrap_or("ecdsa");
    if let (Some(lineage), Some(old)) = (lineage, now.map(kind_name)) {
        let words = |kind: &str| kind.to_uppercase();
        // A renewal is about one certificate already.
        let asked = typed.given("key_type") && !typed.given("certname") && typed.verb != "renew";
        if kind != old && asked {
            return Err(Failure::Plain(format!(
                "Are you trying to change the key type of the certificate named {} from {} to {}? \
                 Please provide both --cert-name and --key-type on the command line to confirm the \
                 change you are trying to make.",
                lineage.name,
                words(old),
                words(kind)
            )));
        }
    }
    if kind == "rsa" {
        let typed = typed.number("rsa_key_size").map(|bits| bits as usize);
        let bits = typed
            .or_else(|| saved("rsa_key_size")?.parse().ok())
            .or(match now {
                Some(Kind::Rsa(bits)) => Some(bits),
                _ => None,
            });
        // Makes keys in steps of 8 bits.
        return Ok(Kind::Rsa(
            bits.unwrap_or(2048).clamp(2048, 8192).next_multiple_of(8),
        ));
    }
    let curve = typed.text("elliptic_curve").or(saved("elliptic_curve"));
    let curve = curve
        .and_then(Kind::curve)
        .or(now.filter(|now| matches!(now, Kind::Curve(_))));
    Ok(curve.unwrap_or(Kind::Curve(ec::Name::P256)))
}
fn key(run: &Run, old: Option<&Lineage>) -> Result<Key, Failure> {
    let fresh = |kind: Kind| {
        let made = kind
            .make()
            .map_err(|error| Failure::io("new key", &error))?;
        Ok(Key::New(made))
    };
    let Some(lineage) = old else {
        return fresh(kind(run, None, None)?);
    };
    let (text, own) = lineage.key()?;
    let kept = lineage.option("reuse_key") == Some("True");
    let reuse = (kept || run.typed.on("reuse_key")) && !run.typed.off("reuse_key");
    let now = Kind::of(&own);
    let wish = kind(run, Some(lineage), now)?;
    if !reuse || run.typed.on("new_key") {
        return fresh(wish);
    }
    if let Some(now) = now.filter(|now| *now != wish) {
        let option = match wish {
            wish if kind_name(wish) != kind_name(now) => "--key-type",
            Kind::Curve(_) => "--elliptic-curve",
            Kind::Rsa(_) => "--rsa-key-size",
        };
        return Err(Failure::Plain(format!(
            "Unable to change the {option} of this certificate because --reuse-key is set. To stop \
             reusing the private key, specify --no-reuse-key. To change the private key this one \
             time and then reuse it in future, add --new-key.",
        )));
    }
    Ok(Key::Old(text))
}

/// The options that a certificate is renewed with, in the order of the original's files.
const SAVED: [&str; 18] = [
    "reuse_key",
    "allow_subset_of_names",
    "account",
    "pre_hook",
    "post_hook",
    "renew_hook",
    "http01_port",
    "http01_address",
    "rsa_key_size",
    "key_type",
    "elliptic_curve",
    "must_staple",
    "preferred_profile",
    "required_profile",
    "preferred_chain",
    "pref_challs",
    "autorenew",
    "user_agent",
];

/// Put what the user gave now into the settings of a certificate, with the plug-in and the
/// names that it answers for if they are new.
pub fn remember(conf: &mut Conf, run: &Run, account: &str, answers: Option<(&str, &[String])>) {
    let typed = run.typed;
    conf.set(&[], "version", VERSION.into());
    if matches!(&*typed.verb, "run" | "certonly") {
        // The options of this run take the place of all that were there.
        let gone = |key: &str| !matches!(key, "account" | "key_type" | "webroot_path");
        let old: Vec<_> = conf
            .all(OPTIONS)
            .iter()
            .map(|(key, _)| key.to_string())
            .collect();
        for key in old.iter().filter(|key| gone(key)) {
            conf.remove(OPTIONS, key);
        }
    }
    for key in SAVED {
        let value = match (key, typed.value(key)) {
            ("account", _) => account.to_string(),
            (_, None) => continue,
            (_, Some(Value::On(on))) => if *on { "True" } else { "False" }.into(),
            (_, Some(Value::Number(number))) => number.to_string(),
            ("pref_challs", Some(Value::Text(kinds))) => {
                let kinds = kinds.split(',').map(|kind| match kind.trim() {
                    "http" => "http-01".to_string(),
                    "dns" => "dns-01".to_string(),
                    kind => kind.to_string(),
                });
                conf.set(OPTIONS, key, Item::List(kinds.collect()));
                continue;
            }
            (_, Some(Value::Text(text))) => text.clone(),
        };
        conf.set(OPTIONS, key, Item::Text(value));
    }
    let folders = run.folders;
    for (key, path) in [
        ("config_dir", &folders.config),
        ("work_dir", &folders.work),
        ("logs_dir", &folders.logs),
    ] {
        conf.set(OPTIONS, key, Item::Text(shown(path)));
    }
    conf.set(OPTIONS, "server", Item::Text(run.server.clone()));
    if let Some((plugin, names)) = answers {
        remember_plugin(conf, run, plugin, names);
    }
    for key in ["manual_auth_hook", "manual_cleanup_hook"] {
        if let Some(hook) = typed.text(key) {
            conf.set(OPTIONS, key, hook.into());
        }
    }
    site::remember(conf, run);
    if conf.get(OPTIONS, "key_type").is_none() {
        conf.set(OPTIONS, "key_type", "ecdsa".into());
    }
    // The original has no use for a profile that is preferred beside one that is required.
    if typed.given("preferred_profile") {
        conf.remove(OPTIONS, "required_profile");
    } else if typed.given("required_profile") {
        conf.remove(OPTIONS, "preferred_profile");
    }
}
fn remember_plugin(conf: &mut Conf, run: &Run, plugin: &str, names: &[String]) {
    conf.set(OPTIONS, "authenticator", plugin.into());
    if let Some(plugin) = crate::dns::plugin(plugin) {
        plugin.remember(conf, run);
    }
    if plugin != "webroot" {
        conf.remove(OPTIONS, "webroot_path");
        conf.remove_section(FOLDERS);
        return;
    }
    let asked = run.asked.borrow();
    let folder = |name: &String| {
        let own = run.options.folder(name).map(String::from);
        let own = own.or_else(|| run.options.webroots.last().cloned());
        let own = own.or_else(|| {
            let found = asked.iter().find(|(known, _)| known == name);
            found.map(|(_, folder)| folder.clone())
        });
        // A name that the server knew already needed no folder.
        own.or_else(|| asked.last().map(|(_, folder)| folder.clone()))
    };
    let all: Vec<_> = names
        .iter()
        .filter_map(|name| Some((name, folder(name)?)))
        .collect();
    if all.is_empty() {
        return;
    }
    let mut paths = run.options.webroots.clone();
    for (_, path) in &all {
        if !paths.contains(path) {
            paths.push(path.clone());
        }
    }
    conf.set(OPTIONS, "webroot_path", Item::List(paths));
    conf.remove_section(FOLDERS);
    for (name, path) in all {
        conf.set(FOLDERS, name, Item::Text(path));
    }
}

/// What to do about the names that are asked for.
enum Plan {
    /// A certificate that is not there yet, with this name.
    New(String),
    Renew(Box<Lineage>),
    Keep(Box<Lineage>),
}

/// waxseal certonly
pub fn certonly(run: &Run) -> Result<(), Failure> {
    let plugin = plugin(run)?;
    run.installer
        .set(run.options.text("installer").and_then(site::Kind::named));
    selected(run, plugin);
    if let Some(path) = run.options.path("csr") {
        return with_request(run, plugin, &path);
    }
    let got = get(run, plugin)?;
    match got {
        Got::New(_) => reload(run),
        Got::Old(_) => {
            run.talk
                .framed("Certificate not yet due for renewal; no action taken.");
            Ok(())
        }
        Got::Nothing => Ok(()),
    }
}
fn selected(run: &Run, plugin: &str) {
    let installer = run.installer.get().map_or("None", site::Kind::name);
    run.talk.info(&format!(
        "Plugins selected: Authenticator {plugin}, Installer {installer}"
    ));
}
/// Have the web server read a new certificate, if the settings of the certificate name one.
fn reload(run: &Run) -> Result<(), Failure> {
    match run.installer.get() {
        Some(kind) => kind.reload(run).map_err(Failure::Plain),
        None => Ok(()),
    }
}

/// waxseal run
pub fn run(run: &Run) -> Result<(), Failure> {
    let kind = site::installer(run)?;
    run.installer.set(Some(kind));
    // The same server answers, unless an option says something else.
    let plugin = match run.options.given("authenticator") {
        true => plugin(run)?,
        false => kind.name(),
    };
    selected(run, plugin);
    let lineage = match get(run, plugin)? {
        Got::New(lineage) => {
            run.talk.notice("");
            lineage
        }
        Got::Old(lineage) => lineage,
        Got::Nothing => return Ok(()),
    };
    let names = match run.options.domains.is_empty() {
        true => lineage.certificate().map_err(Failure::Plain)?.names,
        false => run.options.domains.clone(),
    };
    let files = site::Files::of(&lineage);
    site::install(run, kind, &files, &names, Some(&lineage.name))?;
    let sites: Vec<_> = names.iter().map(|name| format!("https://{name}")).collect();
    let sites = match &sites[..] {
        [one, two] => format!("{one} and {two}"),
        [some @ .., last] if !some.is_empty() => format!("{}, and {last}", some.join(", ")),
        _ => sites.concat(),
    };
    run.talk.notice(&format!(
        "Congratulations! You have successfully enabled HTTPS on {sites}"
    ));
    Ok(())
}

/// What came of asking for a certificate.
enum Got {
    New(Box<Lineage>),
    /// It is there already, and not due.
    Old(Box<Lineage>),
    /// It was only a test.
    Nothing,
}
fn get(run: &Run, plugin: &str) -> Result<Got, Failure> {
    // Trouble with the settings of a server comes out before the authority has work.
    for kind in site::ALL {
        if kind.name() == plugin || run.installer.get() == Some(kind) {
            kind.open(run)?;
        }
    }
    let mut acme = run.connect(&run.options.verb)?;
    let account = accounts::enter(run, &mut acme)?;
    let names = names(run)?;
    let old = match plan(run, &names)? {
        Plan::Keep(old) => return Ok(Got::Old(old)),
        Plan::New(name) => Err(name),
        Plan::Renew(old) => Ok(old),
    };
    let new = old.is_err();
    let key = key(run, old.as_deref().ok())?;
    run.hooks
        .before(run.talk, run.options, &run.folders.config)?;
    announce(run, &names, new);
    let issued = issue(run, &mut acme, plugin, &names, &key, None);
    let issued = issued.inspect_err(|_| run.hooks.count(false, &names))?;
    let names = &issued.leaf.names;
    run.hooks.count(true, names);
    let folder = &run.folders.config;
    if run.options.on("dry_run") {
        // A certificate that is not there yet has no folder that they could be told of.
        if let (Ok(old), true) = (&old, run.options.on("run_deploy_hooks")) {
            run.hooks
                .deploy(run.talk, run.options, folder, (&old.live, names, false));
        }
        run.hooks.after(run.talk);
        run.talk.notice("The dry run was successful.");
        return Ok(Got::Nothing);
    }
    let fresh = Fresh {
        cert: &issued.cert,
        chain: &issued.chain,
        key: match &key {
            Key::New(text) | Key::Old(text) => Some(text),
            Key::None(_) => None,
        },
    };
    let mut saved = Ok(());
    let lineage = match old {
        Ok(mut old) => {
            old.add(&fresh)
                .map_err(|error| Failure::io(&shown(&old.live), &error))?;
            note_kind(&mut old);
            remember(&mut old.conf, run, &account.id, Some((plugin, names)));
            saved = old.save_conf();
            *old
        }
        Err(name) => {
            let settings =
                |conf: &mut Conf| remember(conf, run, &account.id, Some((plugin, names)));
            Lineage::create(run.folders, &name, &fresh, settings)
                .map_err(|error| Failure::io(&shown(folder), &error))?
        }
    };
    // The certificate is in use now, whatever became of its settings.
    run.hooks
        .deploy(run.talk, run.options, folder, (&lineage.live, names, new));
    saved.map_err(|error| Failure::io(&shown(&lineage.conf_path), &error))?;
    run.hooks.after(run.talk);
    let next = if plugin == "manual" && !run.options.given("manual_auth_hook") {
        format!(
            "NEXT STEPS:\n- This certificate will not be renewed automatically, as only you can \
             answer its challenges. Give {0} a command that does it (--manual-auth-hook), or run \
             this {0} command again before the certificate expires.",
            crate::title()
        )
    } else if run.options.on("preconfigured_renewal") {
        format!(
            "{} has set up a scheduled task to automatically renew this certificate in the \
             background.",
            crate::title()
        )
    } else {
        format!(
            "NEXT STEPS:\n- Have \"{} renew\" run once or twice a day, as by cron(8). It renews \
             each certificate in time, and does nothing before.",
            crate::called()
        )
    };
    run.talk.notice(&format!(
        "\nSuccessfully received certificate.\nCertificate is saved at: {}\nKey is saved at:         \
         {}\nThis certificate expires on {}.\nThese files will be updated when the certificate \
         renews.\n{next}",
        shown(&lineage.link("fullchain")),
        shown(&lineage.link("privkey")),
        clock::format(issued.leaf.ends, "%Y-%m-%d"),
    ));
    Ok(Got::New(Box::new(lineage)))
}
fn announce(run: &Run, names: &[String], new: bool) {
    let what = match (run.options.on("dry_run"), new) {
        (false, true) => "Requesting a certificate for",
        (false, false) => "Renewing an existing certificate for",
        (true, true) => "Simulating a certificate request for",
        (true, false) => "Simulating renewal of an existing certificate for",
    };
    run.talk.notice(&format!("{what} {}", several(names)));
}

/// The names of the options, of the certificate that is named, or of the user.
fn names(run: &Run) -> Result<Vec<String>, Failure> {
    if !run.options.domains.is_empty() {
        return Ok(run.options.domains.clone());
    }
    if let Some(name) = run.options.text("certname") {
        if lineage::conf_path(run.folders, name).exists() {
            let old = lineage::named(run.folders, name)?;
            return Ok(old.certificate().map_err(Failure::Plain)?.names);
        }
    }
    if let Some(kind) = run.installer.get() {
        if let Some(names) = site::names(run, kind)? {
            return Ok(names);
        }
    }
    loop {
        let question = "Please enter the domain name(s) you would like on your certificate (comma \
                        and/or space separated)";
        let answer = run.talk.input(question, "--domains")?;
        let answer = answer.ok_or_else(no_names)?;
        let mut names: Vec<String> = Vec::new();
        let mut wrong = None;
        for part in answer.split([',', ' ']).filter(|part| !part.is_empty()) {
            match crate::options::domain(part) {
                Ok(name) if names.contains(&name) => {}
                Ok(name) => names.push(name),
                Err(Wrong::Plain(reason) | Wrong::Usage(reason)) => wrong = Some(reason),
            }
        }
        match wrong {
            Some(reason) => run.talk.error(&reason),
            None if !names.is_empty() => return Ok(names),
            None => {}
        }
    }
}

fn plan(run: &Run, names: &[String]) -> Result<Plan, Failure> {
    let (options, talk) = (run.options, run.talk);
    let new = || {
        let first = names[0].strip_prefix("*.").unwrap_or(&names[0]);
        options.text("certname").unwrap_or(first).to_string()
    };
    // A name says which certificate is meant, and then the other option adds nothing.
    if options.on("duplicate") && !options.given("certname") {
        return Ok(Plan::New(new()));
    }
    let wish: BTreeSet<&String> = names.iter().collect();
    if let Some(name) = options.text("certname") {
        if !lineage::conf_path(run.folders, name).exists() {
            return Ok(Plan::New(new()));
        }
        let old = lineage::named(run.folders, name)?;
        let certificate = old.certificate().map_err(Failure::Plain)?;
        let own: BTreeSet<&String> = certificate.names.iter().collect();
        if own == wish {
            return due(run, old, &certificate);
        }
        let known = [
            "renew_with_new_domains",
            "expand",
            "force_renewal",
            "dry_run",
        ];
        if !known.iter().any(|key| options.on(key)) {
            let list = |names: Vec<&&String>| {
                let names: Vec<_> = names.iter().map(|name| format!("- {name}")).collect();
                if names.is_empty() {
                    "(None)".into()
                } else {
                    names.join("\n")
                }
            };
            let question = format!(
                "You are updating certificate {name} to include new domain(s):\n{}\n\nYou are also \
                 removing previously included domain(s):\n{}\n\nDid you intend to make this change?",
                list(wish.difference(&own).collect()),
                list(own.difference(&wish).collect()),
            );
            if !talk.choose(
                &question,
                ["(U)pdate certificate", "(C)ancel"],
                "",
                Some(true),
            )? {
                return Err(Failure::Plain("The certificate stays as it is.".into()));
            }
        }
        return renew(run, old, &certificate);
    }
    // The certificate with the same names comes before one with a part of them.
    let mut part = None;
    for path in lineage::all(run.folders)? {
        let old = Lineage::open(&path).and_then(|old| old.certificate().map(|own| (old, own)));
        let (old, certificate) = match old {
            Ok(old) => old,
            Err(reason) => {
                let path = shown(&path);
                talk.info(&format!(
                    "Renewal configuration file {path} is broken: {reason}"
                ));
                continue;
            }
        };
        let own: BTreeSet<&String> = certificate.names.iter().collect();
        if own == wish {
            return due(run, old, &certificate);
        }
        if own.is_subset(&wish) && part.is_none() {
            part = Some((old, certificate));
        }
    }
    let Some((old, certificate)) = part else {
        return Ok(Plan::New(new()));
    };
    if !options.on("expand") && !options.on("force_renewal") {
        let has = certificate.names.join(", ");
        let question = format!(
            "You have an existing certificate that contains a portion of the domains you requested \
             (ref: {})\n\nIt contains these names: {has}\n\nYou requested these names for the new \
             certificate: {}.\n\nDo you want to expand and replace this existing certificate with \
             the new certificate?",
            shown(&old.conf_path),
            names.join(", ")
        );
        if !talk.choose(&question, ["(E)xpand", "(C)ancel"], "--expand", None)? {
            talk.notice(&format!(
                "To obtain a new certificate that contains these names without replacing your \
                 existing certificate for {has}, you must use the --duplicate option."
            ));
            return Err(Failure::Plain(
                "User chose to cancel the operation and may reinvoke the client.".into(),
            ));
        }
    }
    renew(run, old, &certificate)
}
fn due(run: &Run, old: Lineage, certificate: &Certificate) -> Result<Plan, Failure> {
    let (options, talk) = (run.options, run.talk);
    if !options.on("dry_run") {
        old.heal(talk)?;
    }
    if options.on("force_renewal")
        || options.on("dry_run")
        || old.renews_itself() && old.due(certificate)
    {
        return renew(run, old, certificate);
    }
    talk.notice("Certificate not yet due for renewal");
    if options.on("keep") || talk.alone() {
        return Ok(Plan::Keep(Box::new(old)));
    }
    let question = format!(
        "You have an existing certificate that has exactly the same domains or certificate name you \
         requested and isn't close to expiry.\n(ref: {})\n\nWhat would you like to do?",
        shown(&old.conf_path)
    );
    let choices = [
        match &*options.verb {
            "run" => "Attempt to reinstall this existing certificate".to_string(),
            _ => "Keep the existing certificate for now".to_string(),
        },
        "Renew & replace the certificate (may be subject to CA rate limits)".to_string(),
    ];
    match talk.menu(&question, &choices)? {
        Some(0) => Ok(Plan::Keep(Box::new(old))),
        Some(_) => renew(run, old, certificate),
        None => Err(Failure::Plain(
            "Operation canceled. You may re-run the client.".into(),
        )),
    }
}
fn is_test(server: &str) -> bool {
    server.contains("staging")
}
/// Refuse to put a certificate of a test server in the place of a real one.
pub fn keep_real(run: &Run, old: &Lineage, certificate: &Certificate) -> Result<(), Failure> {
    let real = !old.option("server").is_some_and(is_test);
    let allowed = run.options.on("dry_run") || run.options.on("break_my_certs");
    if is_test(&run.server) && real && !allowed {
        return Err(Failure::Plain(format!(
            "You've asked to renew/replace a seemingly valid certificate with a test certificate \
             (domains: {}). We will not do that unless you use the --break-my-certs flag!",
            certificate.names.join(", ")
        )));
    }
    Ok(())
}
fn renew(run: &Run, old: Lineage, certificate: &Certificate) -> Result<Plan, Failure> {
    keep_real(run, &old, certificate)?;
    if !run.options.on("dry_run") {
        old.heal(run.talk)?;
    }
    Ok(Plan::Renew(Box::new(old)))
}

/// Renew one certificate with the settings that it has. The names of the new one come back.
pub fn again(
    run: &Run,
    acme: &mut Acme,
    lineage: &mut Lineage,
    replaces: Option<&str>,
) -> Result<Vec<String>, Failure> {
    let plugin = plugin(run)?;
    let names = lineage.certificate().map_err(Failure::Plain)?.names;
    let account = accounts::enter(run, acme)?;
    let key = key(run, Some(lineage))?;
    run.hooks
        .before(run.talk, run.options, &run.folders.config)?;
    announce(run, &names, false);
    let issued = issue(run, acme, plugin, &names, &key, replaces)?;
    let names = issued.leaf.names;
    let config = &run.folders.config;
    if run.options.on("dry_run") {
        if run.options.on("run_deploy_hooks") {
            let new = (&*lineage.live, &names[..], false);
            run.hooks.deploy(run.talk, run.options, config, new);
        }
        return Ok(names);
    }
    let (Key::New(text) | Key::Old(text)) = &key else {
        return Err(Failure::Told);
    };
    let fresh = Fresh {
        cert: &issued.cert,
        chain: &issued.chain,
        key: Some(text),
    };
    lineage
        .add(&fresh)
        .map_err(|error| Failure::io(&shown(&lineage.live), &error))?;
    note_kind(lineage);
    remember(&mut lineage.conf, run, &account.id, Some((plugin, &names)));
    // The certificate is in use now, whatever becomes of its settings.
    let saved = lineage.save_conf();
    let new = (&*lineage.live, &names[..], false);
    run.hooks.deploy(run.talk, run.options, config, new);
    saved.map_err(|error| Failure::io(&shown(&lineage.conf_path), &error))?;
    if let Some(kind) = run.installer.get() {
        run.talk.notice(&format!(
            "Reloading {} server after certificate renewal",
            kind.name()
        ));
        reload(run)?;
    }
    Ok(names)
}

/// Get a certificate for somebody's own request. Only the certificate is kept.
fn with_request(run: &Run, plugin: &str, path: &Path) -> Result<(), Failure> {
    let file = files::read(path).map_err(|error| Failure::io(&shown(path), &error))?;
    let (raw, names) = cert::read_request(&file)
        .ok_or_else(|| Failure::Plain(format!("Failed to parse CSR file: {}", shown(path))))?;
    let mut own = Vec::new();
    for name in &names {
        match crate::options::domain(name) {
            Ok(name) => own.push(name),
            Err(Wrong::Plain(reason) | Wrong::Usage(reason)) => return Err(Failure::Plain(reason)),
        }
    }
    if own.is_empty() {
        return Err(Failure::Plain(
            "Unfortunately, your CSR needs to have a SubjectAltName for every domain".into(),
        ));
    }
    // The names of the request that the options leave out are asked for all the same.
    if run.options.domains.iter().any(|name| !own.contains(name)) {
        return Err(Failure::Plain(format!(
            "Inconsistent domain requests:\nFrom the CSR: {}\nFrom command line/config: {}",
            own.join(", "),
            run.options.domains.join(", ")
        )));
    }
    // Look for trouble with the places before there is something to lose.
    for key in ["cert_path", "chain_path", "fullchain_path"] {
        let path = run.options.path(key);
        if let Some(folder) = path.as_deref().and_then(Path::parent) {
            std::fs::create_dir_all(folder).map_err(|error| Failure::io(&shown(folder), &error))?;
        }
    }
    let mut acme = run.connect("certonly")?;
    accounts::enter(run, &mut acme)?;
    run.hooks
        .before(run.talk, run.options, &run.folders.config)?;
    announce(run, &own, true);
    let issued = issue(run, &mut acme, plugin, &own, &Key::None(raw), None);
    let issued = issued.inspect_err(|_| run.hooks.count(false, &own))?;
    run.hooks.count(true, &own);
    if run.options.on("dry_run") {
        run.hooks.after(run.talk);
        run.talk.notice("The dry run was successful.");
        return Ok(());
    }
    let whole = format!("{}{}", issued.cert, issued.chain);
    let mut paths = Vec::new();
    for (key, usual, text) in [
        ("cert_path", "cert.pem", &issued.cert),
        ("chain_path", "chain.pem", &issued.chain),
        ("fullchain_path", "chain.pem", &whole),
    ] {
        let path = keep(run.options.path(key), usual, text.as_bytes());
        paths.push(path.map_err(|error| Failure::io(usual, &error))?);
    }
    run.hooks.after(run.talk);
    let own = crate::title();
    run.talk.notice(&format!(
        "\nSuccessfully received certificate.\nCertificate is saved at:            \
         {}\nIntermediate CA chain is saved at:  {}\nFull certificate chain is saved at: {}\nThis \
         certificate expires on {}.\nNEXT STEPS:\n- Certificates created using --csr will not be \
         renewed automatically by {own}. You will need to renew the certificate before it \
         expires, by running the same {own} command again.",
        shown(&paths[0]),
        shown(&paths[1]),
        shown(&paths[2]),
        clock::format(issued.leaf.ends, "%Y-%m-%d"),
    ));
    Ok(())
}
/// Write a file under the first number that is free, such as 0000_cert.pem. A name that
/// the user gave is taken as it is if it is free.
fn keep(wish: Option<PathBuf>, usual: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let given = wish.is_some();
    let path = std::path::absolute(wish.unwrap_or_else(|| usual.into()))?;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if given && std::fs::symlink_metadata(&path).is_err() {
        return files::write_new(&path, bytes, 0o644).map(|_| path);
    }
    let mut number = 0;
    loop {
        let path = path.with_file_name(format!("{number:04}_{name}"));
        match files::write_new(&path, bytes, 0o644) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            done => return done.map(|_| path),
        }
    }
}
