//! Renew what is due, each certificate with the settings that it has, and change those.
use crate::acme::Acme;
use crate::cert::Certificate;
use crate::conf::OPTIONS;
use crate::lineage::{self, Lineage};
use crate::options::{Options, Take, Value};
use crate::{clock, obtain, site, steps, stop, talk::shown, Failure, Run};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

/// The longest wait of a renewal that nobody watches.
const SPREAD: u64 = 8 * 60;

/// What the settings of a certificate add to the options of the user.
fn merge(typed: &Options, lineage: &Lineage) -> Options {
    let mut options = typed.clone();
    for (key, item) in lineage.conf.all(OPTIONS) {
        let spec = crate::options::SPECS.iter().find(|spec| spec.key == key);
        // Of the two kinds of profile, only one counts.
        let other = match key {
            "preferred_profile" => "required_profile",
            "required_profile" => "preferred_profile",
            key => key,
        };
        let Some(spec) = spec.filter(|_| !typed.given(key) && !typed.given(other)) else {
            continue;
        };
        let text = item.list().join(",");
        let value = match key {
            "reuse_key" | "must_staple" | "allow_subset_of_names" | "autorenew" => {
                Value::On(text.eq_ignore_ascii_case("true"))
            }
            _ if matches!(spec.take, Take::Number)
                && (crate::dns::owns(key) || site::owns(key))
                || matches!(key, "http01_port" | "rsa_key_size") =>
            {
                match text.parse() {
                    Ok(number) => Value::Number(number),
                    Err(_) => continue,
                }
            }
            _ if (crate::dns::owns(key) || site::owns(key)) && text != "None" => {
                Value::Text(item.text().map_or(text, String::from))
            }
            "account"
            | "pre_hook"
            | "post_hook"
            | "renew_hook"
            | "http01_address"
            | "server"
            | "authenticator"
            | "installer"
            | "user_agent"
            | "preferred_chain"
            | "preferred_profile"
            | "required_profile"
            | "pref_challs"
            | "key_type"
            | "elliptic_curve"
            | "manual_auth_hook"
            | "manual_cleanup_hook"
                if text != "None" =>
            {
                // A text with commas has them whether it is in quotes or not.
                Value::Text(item.text().map_or(text, String::from))
            }
            _ => continue,
        };
        options.set(spec.key, value);
    }
    if typed.webroots.is_empty() {
        // A map that was given now has the last word on the names that it has.
        let saved = lineage.folders().into_iter();
        let saved = saved.filter(|(name, _)| typed.folder(name).is_none());
        options.folders.extend(saved);
        let paths = lineage.conf.get(OPTIONS, "webroot_path");
        options.webroots = paths.map(|paths| paths.list()).unwrap_or_default();
    }
    options
}

/// A certificate that is to be renewed, with all that belongs to it.
struct Turn<'a> {
    run: Run<'a>,
    lineage: Lineage,
}
fn turn<'a>(run: &Run<'a>, options: &'a mut Options, lineage: Lineage, server: String) -> Turn<'a> {
    if !run.typed.given("account") && lineage.option("server") != Some(&server) {
        // The account is one with another server.
        options.unset("account");
    }
    let installer = options.text("installer").filter(|own| *own != "None");
    let kind = installer.and_then(site::Kind::named);
    if let (None, Some(installer)) = (kind, installer) {
        run.talk.warning(&format!(
            "The settings of {} name the installer {installer}, which waxseal does not have. \
             Give the certificate a --deploy-hook that tells the web server to read its files again.",
            lineage.name
        ));
    }
    Turn {
        run: Run {
            options,
            typed: run.typed,
            talk: run.talk,
            folders: run.folders,
            hooks: run.hooks,
            server,
            asked: RefCell::default(),
            credentials: RefCell::default(),
            installer: Cell::new(kind),
            locks: RefCell::default(),
        },
        lineage,
    }
}

/// The servers that were asked in this run.
#[derive(Default)]
struct Servers<'a>(BTreeMap<String, Option<Acme<'a>>>);
impl<'a> Servers<'a> {
    /// A connection for a certificate that has to be renewed.
    fn get(&mut self, run: &Run<'a>) -> Result<&mut Acme<'a>, Failure> {
        let known = self.0.entry(run.server.clone()).or_default();
        if known.is_none() {
            *known = Some(run.connect("renew")?);
        }
        known.as_mut().ok_or(Failure::Told)
    }
    /// Whether the server would like a certificate to be renewed that is not due yet (RFC
    /// 9773). Trouble with that is no reason to stop, and one try for each server is enough.
    fn wishes(&mut self, run: &Run<'a>, certificate: &Certificate) -> Result<bool, Failure> {
        if !self.0.contains_key(&run.server) {
            let connected = run.connect("renew");
            stop::check()?;
            if let Err(failure) = &connected {
                run.talk.info(&format!(
                    "Not asking {} when to renew: {}",
                    run.server,
                    failure.text()
                ));
            }
            self.0.insert(run.server.clone(), connected.ok());
        }
        let Some(Some(acme)) = self.0.get_mut(&run.server) else {
            return Ok(false);
        };
        let patience = std::mem::replace(&mut acme.web.patience, Duration::from_secs(10));
        let window = acme.window(certificate);
        acme.web.patience = patience;
        stop::check()?;
        let (start, end) = match window {
            Ok(Some(window)) => window,
            Ok(None) => return Ok(false),
            Err(failure) => {
                run.talk.info(&format!(
                    "The server does not say when to renew: {}",
                    failure.text()
                ));
                return Ok(false);
            }
        };
        // Some time in the window, so that not all come at once (section 4.2).
        let random = bu_cipher::random::<8>().map_or(0, u64::from_le_bytes);
        let time = start + (random % (end - start) as u64) as i64;
        let form = "%Y-%m-%d %H:%M UTC";
        run.talk.info(&format!(
            "The server suggests to renew between {} and {}",
            clock::format(start, form),
            clock::format(end, form)
        ));
        Ok(time <= clock::now())
    }
}

/// What came of all certificates.
#[derive(Default)]
struct Tally {
    done: Vec<String>,
    failed: Vec<String>,
    skipped: Vec<String>,
    broken: Vec<String>,
    /// How many could not take the next step of --auto-hsts.
    stuck: usize,
}

/// waxseal renew
pub fn renew(run: &Run) -> Result<(), Failure> {
    if run.typed.named || run.typed.given("csr") {
        return Err(Failure::Plain(
            "Currently, the renew verb is capable of either renewing all installed certificates that \
             are due to be renewed or renewing a single certificate specified by its name. If you \
             would like to renew specific certificates by their domains, use the certonly command \
             instead. The renew verb may provide other options for selecting certificates to renew \
             in the future."
                .into(),
        ));
    }
    let paths: Vec<PathBuf> = match run.typed.text("certname") {
        Some(name) => {
            let path = lineage::conf_path(run.folders, name);
            if !path.exists() {
                return Err(Failure::Plain(format!(
                    "No certificate found with name {name} (expected {}).",
                    shown(&path)
                )));
            }
            vec![path]
        }
        None => lineage::all(run.folders)?,
    };
    // Each has to be there until the last connection that could name it ends.
    let mut all: Vec<Options> = Vec::new();
    let mut opened = Vec::new();
    for path in &paths {
        let lineage = Lineage::open(path);
        all.push(match &lineage {
            Ok(lineage) => merge(run.typed, lineage),
            Err(_) => Options::default(),
        });
        opened.push(lineage);
    }
    let mut servers = Servers::default();
    let mut tally = Tally::default();
    let hurries = run.typed.on("no_random_sleep_on_renew") || run.typed.on("dry_run");
    let mut waits = !run.talk.terminal() && !hurries;
    for ((path, lineage), options) in paths.iter().zip(opened).zip(&mut all) {
        stop::check()?;
        let path = shown(path);
        run.talk.framed(&format!("Processing {path}"));
        let certificate = lineage.and_then(|own| {
            // Before a look at the certificate, whose key can be another one after a run that
            // was cut off.
            if !run.typed.on("dry_run") {
                own.heal(run.talk).map_err(|failure| failure.text())?;
            }
            own.certificate().map(|read| (own, read))
        });
        let (lineage, certificate) = match certificate {
            Ok(own) => own,
            Err(reason) => {
                run.talk.error(&format!(
                    "Renewal configuration file {path} is broken.\nThe error was: {reason}\nSkipping."
                ));
                tally.broken.push(path);
                continue;
            }
        };
        let server = Run::server(options, run.typed);
        let mut turn = turn(run, options, lineage, server);
        match one(&mut turn, &certificate, &mut servers, &mut waits) {
            Ok(renewed) => {
                let names = renewed.as_ref().unwrap_or(&certificate.names);
                // Browsers shall not count on HTTPS for longer than the certificate does.
                let lineage = &turn.lineage;
                let holds = renewed.is_some() || !lineage.due(&certificate);
                let went = match holds && lineage.renews_itself() {
                    true => steps::go_on(&turn.run, names, renewed.is_some()),
                    false => Ok(()),
                };
                let whole = shown(&turn.lineage.link("fullchain"));
                if let Some(names) = renewed {
                    run.hooks.count(true, &names);
                    tally.done.push(whole);
                } else {
                    let end = clock::format(certificate.ends, "%Y-%m-%d");
                    tally.skipped.push(format!("{whole} expires on {end}"));
                }
                if let Err(failure) = went {
                    stop::check()?;
                    run.talk.error(&format!(
                        "The next step of --auto-hsts failed for {}: {}",
                        turn.lineage.name,
                        failure.text()
                    ));
                    tally.stuck += 1;
                }
            }
            Err(Failure::Stopped) => return Err(Failure::Stopped),
            Err(failure) => {
                stop::check()?;
                run.hooks.count(false, &certificate.names);
                run.talk.error(&format!(
                    "Failed to renew certificate {} with error: {}",
                    turn.lineage.name,
                    failure.text()
                ));
                tally.failed.push(shown(&turn.lineage.link("fullchain")));
            }
        }
    }
    tell(run, &tally)
}
/// The names of the new certificate, if there is one.
fn one<'a>(
    turn: &mut Turn<'a>,
    certificate: &Certificate,
    servers: &mut Servers<'a>,
    waits: &mut bool,
) -> Result<Option<Vec<String>>, Failure> {
    let Turn { run, lineage } = turn;
    let options = run.options;
    // Many machines run this at the same minute.
    let mut spread = || {
        if !std::mem::take(waits) {
            return Ok(());
        }
        let random = bu_cipher::random::<8>().map_or(0, u64::from_le_bytes);
        let time = Duration::from_secs(random % SPREAD);
        run.talk.notice(&format!(
            "Non-interactive renewal: random delay of {}",
            clock::length(time)
        ));
        stop::sleep(time)
    };
    let mut replaces = None;
    if !options.on("force_renewal") && !options.on("dry_run") {
        let own = lineage.renews_itself();
        let mut due = own && lineage.due(certificate);
        if own && !due {
            spread()?;
            due = servers.wishes(run, certificate)?;
        }
        if !due {
            run.talk.notice("Certificate not yet due for renewal");
            return Ok(None);
        }
    }
    obtain::keep_real(run, lineage, certificate)?;
    spread()?;
    if !options.on("dry_run") {
        if lineage.option("server") == Some(&run.server) {
            replaces = certificate.identifier();
        }
    }
    let acme = servers.get(run)?;
    let replaces = replaces.filter(|_| acme.directory.renews());
    obtain::again(run, acme, lineage, replaces.as_deref()).map(Some)
}

fn tell(run: &Run, tally: &Tally) -> Result<(), Failure> {
    let dry = run.typed.on("dry_run");
    let renewals = if dry {
        "simulated renewals"
    } else {
        "renewals"
    };
    let list = |paths: &[String], word: &str| {
        let lines: Vec<_> = paths
            .iter()
            .map(|path| format!("  {path} ({word})"))
            .collect();
        lines.join("\n")
    };
    let mut lines = Vec::new();
    if !tally.skipped.is_empty() {
        lines.push("The following certificates are not due for renewal yet:".to_string());
        lines.push(list(&tally.skipped, "skipped"));
    }
    if tally.done.is_empty() && tally.failed.is_empty() {
        lines.push(format!("No {renewals} were attempted."));
    } else if tally.failed.is_empty() {
        lines.push(format!("Congratulations, all {renewals} succeeded: "));
        lines.push(list(&tally.done, "success"));
    } else if !tally.done.is_empty() {
        lines.push(format!("The following {renewals} succeeded:"));
        lines.push(list(&tally.done, "success"));
    }
    if !tally.broken.is_empty() {
        lines.push(
            "\nAdditionally, the following renewal configurations were invalid: ".to_string(),
        );
        lines.push(list(&tally.broken, "parsefail"));
    }
    if !lines.is_empty() {
        run.talk.framed(&lines.join("\n"));
    }
    if !tally.failed.is_empty() {
        let text = if tally.done.is_empty() {
            format!("All {renewals} failed. The following certificates could not be renewed:")
        } else {
            format!("The following {renewals} failed:")
        };
        run.talk
            .error(&format!("{text}\n{}", list(&tally.failed, "failure")));
    }
    let (failed, broken) = (tally.failed.len(), tally.broken.len());
    if failed + broken > 0 {
        return Err(Failure::Plain(format!(
            "{failed} renew failure(s), {broken} parse failure(s)"
        )));
    }
    if tally.stuck > 0 {
        return Err(Failure::Plain(format!(
            "{} failure(s) with --auto-hsts",
            tally.stuck
        )));
    }
    Ok(())
}

/// waxseal reconfigure
pub fn reconfigure(run: &Run) -> Result<(), Failure> {
    // The names of --webroot-map count too, as they do in the original.
    if !run.typed.domains.is_empty() {
        return Err(Failure::Plain(
            "You have specified domains, but this function cannot be used to modify the domains in a \
             certificate. If you would like to do so, follow the instructions at \
             https://certbot.org/change-cert-domain. Otherwise, remove the domains from the command \
             to continue reconfiguring. You can specify which certificate you want on the command \
             line with flag --cert-name instead."
                .into(),
        ));
    }
    let name = match run.typed.text("certname") {
        Some(name) => name.to_string(),
        None => {
            let names = crate::manage::names(run)?;
            let question = "Which certificate would you like to reconfigure?";
            if run.talk.alone() {
                return Err(run.talk.unnamed(question, &names, true));
            }
            let chosen = run.talk.menu(question, &names)?;
            let chosen = chosen.ok_or_else(|| Failure::Plain("User ended interaction.".into()))?;
            names[chosen].clone()
        }
    };
    if !lineage::conf_path(run.folders, &name).exists() {
        return Err(Failure::Plain(format!(
            "An existing certificate with name {name} could not be found. Run `{} certificates` \
             to list available certificates.",
            crate::called()
        )));
    }
    let lineage = lineage::named(run.folders, &name)?;
    let saved = lineage.option("server").map(String::from);
    let account = lineage.option("account").map(String::from);
    let typed = run.typed;
    let other =
        |key, saved: &Option<String>| typed.given(key) && typed.text(key) != saved.as_deref();
    // Settings that name no server are not for a guess at who may know the names.
    let unknown = saved.is_none();
    if unknown || other("server", &saved) || other("account", &account) || typed.on("staging") {
        return Err(Failure::Plain(
            "Using reconfigure to change the ACME account or server is not supported. If you would \
             like to do so, use renew with the --force-renewal flag instead of reconfigure. Note \
             that doing so will count against any rate limits. For more information on this method, \
             see https://certbot.org/renew-reconfiguration"
                .into(),
        ));
    }
    let mut options = merge(run.typed, &lineage);
    options.set("dry_run", Value::On(true));
    // The authority of the certificate makes the test, as no other may know its names. Only
    // Let's Encrypt has a server for tests.
    let saved = saved.unwrap_or_default();
    let own = Some(saved.clone()).filter(|own| own != crate::SERVER);
    let server = own.unwrap_or_else(|| crate::TEST_SERVER.into());
    let mut turn = turn(run, &mut options, lineage, server);
    let plugin = obtain::plugin(&turn.run)?;
    let mut acme = turn.run.connect("reconfigure")?;
    obtain::again(&turn.run, &mut acme, &mut turn.lineage, None)?;
    turn.run.hooks.after(run.talk);
    // The test can have gone to another server, and the settings keep theirs.
    turn.run.server = saved;
    let account = account.unwrap_or_default();
    let names = turn.lineage.certificate().map_err(Failure::Plain)?.names;
    let before = turn.lineage.conf.text();
    obtain::note_kind(&mut turn.lineage);
    let conf = &mut turn.lineage.conf;
    let new = typed.given("authenticator") || !typed.webroots.is_empty();
    let answers = new.then_some((plugin, &names[..]));
    obtain::remember(conf, &turn.run, &account, answers);
    if conf.text() == before {
        run.talk
            .notice("\nNo changes were made to the renewal configuration.");
        return Ok(());
    }
    turn.lineage
        .save_conf()
        .map_err(|error| Failure::io(&shown(&turn.lineage.conf_path), &error))?;
    run.talk.notice(
        "\nSuccessfully updated configuration.\nChanges will apply when the certificate renews.",
    );
    Ok(())
}
