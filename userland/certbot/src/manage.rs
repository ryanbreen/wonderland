//! List, delete, and revoke certificates.
use crate::cert::Certificate;
use crate::keys::Signer;
use crate::lineage::{self, Lineage};
use crate::options::REASONS;
use crate::talk::{shown, wrap};
use crate::{accounts, clock, files, obtain::PLUGINS, Failure, Run};
use bu_cipher::private::Private;
use std::path::Path;

/// The names of all certificates.
pub fn names(run: &Run) -> Result<Vec<String>, Failure> {
    let names: Vec<_> = lineage::all(run.folders)?
        .iter()
        .filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    if names.is_empty() {
        return Err(Failure::Plain("No existing certificates found.".into()));
    }
    Ok(names)
}

/// certbot certificates
pub fn certificates(run: &Run) -> Result<(), Failure> {
    let options = run.options;
    let wish = options.text("certname");
    let (mut found, mut broken) = (Vec::new(), Vec::new());
    for path in &lineage::all(run.folders)? {
        let own = Lineage::open(path);
        let own = own.and_then(|own| own.certificate().map(|certificate| (own, certificate)));
        match own {
            Ok((own, certificate)) => {
                let named = |name| certificate.names.contains(name);
                let named = options.domains.is_empty() || options.domains.iter().any(named);
                if named && wish.is_none_or(|wish| wish == own.name) {
                    found.push(describe(&own, &certificate));
                }
            }
            Err(reason) => {
                let path = shown(path);
                run.talk.warning(&format!(
                    "Renewal configuration file {path} produced an unexpected error: {reason}. Skipping."
                ));
                broken.push(format!("  {path}"));
            }
        }
    }
    let matching = options.given("certname") || !options.domains.is_empty();
    let mut lines = Vec::new();
    if found.is_empty() && broken.is_empty() && !matching {
        lines.push("No certificates found.".to_string());
    } else {
        if !found.is_empty() || matching {
            lines.push(format!(
                "Found the following {}certs:",
                if matching { "matching " } else { "" }
            ));
            lines.push(found.join("\n"));
        }
        if !broken.is_empty() {
            lines.push("\nThe following renewal configurations were invalid:".into());
            lines.push(broken.join("\n"));
        }
    }
    run.talk.framed(&lines.join("\n"));
    Ok(())
}
fn describe(own: &Lineage, certificate: &Certificate) -> String {
    // Part of this second is over already.
    let left = certificate.ends - clock::now() - 1;
    let mut reasons = Vec::new();
    if own
        .option("server")
        .is_some_and(|server| server.contains("staging"))
    {
        reasons.push("TEST_CERT".to_string());
    }
    if left < 0 {
        reasons.push("EXPIRED".into());
    }
    let state = if !reasons.is_empty() {
        format!("INVALID: {}", reasons.join(", "))
    } else if left < 86400 {
        format!("VALID: {} hour(s)", left / 3600)
    } else if left < 2 * 86400 {
        "VALID: 1 day".into()
    } else {
        format!("VALID: {} days", left / 86400)
    };
    format!(
        "  Certificate Name: {}\n    Serial Number: {}\n    Key Type: {}\n    Domains: {}\n    Expiry \
         Date: {} ({state})\n    Certificate Path: {}\n    Private Key Path: {}",
        own.name,
        certificate.serial_text(),
        certificate.key,
        certificate.names.join(" "),
        clock::format(certificate.ends, "%Y-%m-%d %H:%M:%S+00:00"),
        shown(&own.link("fullchain")),
        shown(&own.link("privkey")),
    )
}

/// certbot delete
pub fn delete(run: &Run) -> Result<(), Failure> {
    let chosen = match run.options.text("certname") {
        Some(name) => vec![name.to_string()],
        None => {
            let names = names(run)?;
            let question = "Which certificate(s) would you like to delete?";
            if run.talk.alone() {
                return Err(Failure::Plain(format!(
                    "Missing command line flag or config entry for this setting:\n{question}\n\n(You \
                     can set this with the --cert-name flag)"
                )));
            }
            let chosen = run.talk.list(question, &names)?;
            let chosen = chosen.ok_or_else(|| Failure::Plain("User ended interaction.".into()))?;
            chosen
                .into_iter()
                .map(|index| names[index].clone())
                .collect()
        }
    };
    for name in &chosen {
        if !lineage::conf_path(run.folders, name).exists() {
            lineage::named(run.folders, name)?;
        }
    }
    let list: Vec<_> = chosen.iter().map(|name| format!("  * {name}")).collect();
    let question = format!(
        "The following certificate(s) are selected for deletion:\n\n{}\n\nWARNING: A web server or \
         another program that has one of them in its settings does not start again without it. Take \
         it out of the settings first.\n\nAre you sure you want to delete the above certificate(s)?",
        list.join("\n")
    );
    if !run
        .talk
        .choose(&question, ["(Y)es", "(N)o"], "", Some(true))?
    {
        return Ok(());
    }
    for name in &chosen {
        remove(run, name)?;
    }
    Ok(())
}
fn remove(run: &Run, name: &str) -> Result<(), Failure> {
    let path = lineage::conf_path(run.folders, name);
    // Settings that say nothing good about the rest go too, with the usual folders.
    let done = match Lineage::open(&path) {
        Ok(own) => own.delete(),
        Err(_) => {
            let config = &run.folders.config;
            std::fs::remove_file(&path).and_then(|()| {
                for part in ["live", "archive"] {
                    let folder = config.join(part).join(name);
                    if folder.is_dir() {
                        std::fs::remove_dir_all(folder)?;
                    }
                }
                Ok(())
            })
        }
    };
    done.map_err(|error| Failure::io(&format!("the files of {name}"), &error))?;
    run.talk.notice(&format!(
        "Deleted all files relating to certificate {name}."
    ));
    Ok(())
}

/// certbot revoke
pub fn revoke(run: &Run) -> Result<(), Failure> {
    let options = run.options;
    let one = || {
        Failure::Plain("Error! Exactly one of --cert-path or --cert-name must be specified!".into())
    };
    let named;
    let (path, mut own) = match (options.path("cert_path"), options.text("certname")) {
        (Some(path), None) => (path, None),
        (None, Some(name)) => {
            named = lineage::named(run.folders, name)?;
            (named.link("cert"), Some(named))
        }
        _ => return Err(one()),
    };
    let place = shown(&path);
    let bytes = files::read(&path).map_err(|error| Failure::io(&place, &error))?;
    let certificate = Certificate::first(&bytes)
        .ok_or_else(|| Failure::Plain(format!("{place}: not a certificate")))?;
    if own.is_none() {
        // The path can lead into a certificate of ours.
        let folder = std::path::absolute(&path)
            .ok()
            .and_then(|path| Some(path.parent()?.to_path_buf()));
        for conf in lineage::all(run.folders)? {
            let known = Lineage::open(&conf).ok();
            let same = known.filter(|known| {
                let raw = known.certificate().map(|known| known.raw);
                Some(&known.live) == folder.as_ref() || raw.is_ok_and(|raw| raw == certificate.raw)
            });
            own = own.or(same);
        }
    }
    // Revoke it where it is from.
    let mut server = run.server.clone();
    if !options.given("server") && !options.on("staging") {
        if let Some(saved) = own.as_ref().and_then(|own| own.option("server")) {
            server = saved.into();
        }
    }
    let run = &Run {
        server,
        asked: Default::default(),
        ..*run
    };
    let signer = match options.text("key_path") {
        Some(path) => {
            let text = files::read(Path::new(path)).map_err(|error| Failure::io(path, &error))?;
            let key = Private::read(&text, &mut || None).ok();
            let key = key.ok_or_else(|| Failure::Plain(format!("{path}: not a private key")))?;
            if !crate::keys::matches(&key, &certificate.raw) {
                return Err(Failure::Plain(format!(
                    "The key {path} does not belong to the certificate {place}"
                )));
            }
            let signer = Signer::new(key);
            Some(signer.ok_or_else(|| {
                Failure::Plain(format!("{path}: a key of this kind cannot sign for ACME"))
            })?)
        }
        None => None,
    };
    let mut acme = run.connect("revoke")?;
    if signer.is_none() {
        accounts::enter(run, &mut acme)?;
    }
    // The numbers of RFC 5280 section 5.3.1.
    let reason = options
        .text("reason")
        .and_then(|own| REASONS.iter().position(|word| *word == own));
    let reason = [0, 1, 3, 4, 5][reason.unwrap_or(0)];
    acme.revoke(&certificate.raw, reason, signer.as_ref())?;
    if let Some(own) = &own {
        let question =
            "Would you like to delete the certificate(s) you just revoked, along with all \
                        earlier and later versions of the certificate?";
        let gone = if options.given("delete_after_revoke") {
            options.on("delete_after_revoke")
        } else {
            run.talk
                .choose(question, ["(Y)es (recommended)", "(N)o"], "", Some(true))?
        };
        if gone {
            remove(run, &own.name)?;
        }
    }
    run.talk.notice(&format!(
        "Congratulations! You have successfully revoked the certificate that was located at {place}."
    ));
    Ok(())
}

/// certbot plugins
pub fn plugins(run: &Run) -> Result<(), Failure> {
    let (answers, installs) = (
        run.options.on("authenticators"),
        run.options.on("installers"),
    );
    if installs && !answers {
        run.talk
            .notice("There is no plug-in that installs certificates.");
        return Ok(());
    }
    let all: Vec<_> = PLUGINS
        .iter()
        .map(|(name, about)| {
            format!(
                "* {name}\n{}\nInterfaces: Authenticator",
                wrap(&format!("Description: {about}"))
            )
        })
        .collect();
    run.talk.framed(&all.join("\n\n"));
    Ok(())
}
