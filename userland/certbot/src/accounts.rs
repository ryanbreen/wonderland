//! The accounts with ACME servers, each in its own folder under `accounts`.
use crate::acme::{self, Acme, Problem};
use crate::{clock, files, keys, options::Options, talk::shown, talk::Talk, Failure, Run};
use bu_json::Json;
use std::io;
use std::path::{Path, PathBuf};

pub struct Account {
    pub id: String,
    folder: PathBuf,
    key: Json,
    pub url: String,
}

/// The folder of the accounts with a server, which has the parts of its address.
fn folder(run: &Run) -> PathBuf {
    let place = run
        .server
        .split_once("://")
        .map_or(run.server.as_str(), |(_, rest)| rest);
    let mut path = run.folders.config.join("accounts");
    // No part of an address leads out of the folder.
    path.extend(
        place
            .split('/')
            .filter(|part| !matches!(*part, "" | "." | "..")),
    );
    path
}
fn json(path: &Path) -> Result<Json, Failure> {
    let bytes = files::read(path).map_err(|error| Failure::io(&shown(path), &error))?;
    Json::parse(&String::from_utf8_lossy(&bytes))
        .map_err(|error| Failure::Plain(format!("{}: {error}", shown(path))))
}
fn load(folder: &Path, id: &str) -> Result<Account, Failure> {
    let folder = folder.join(id);
    let place = folder.join("regr.json");
    let url = acme::text(&json(&place)?, "uri");
    Ok(Account {
        id: id.into(),
        url: url.ok_or_else(|| Failure::Plain(format!("{}: no \"uri\"", shown(&place))))?,
        key: json(&folder.join("private_key.json"))?,
        folder,
    })
}
/// The accounts that are there. One that cannot be read is not.
pub fn all(run: &Run) -> Result<Vec<Account>, Failure> {
    let folder = folder(run);
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Failure::io(&shown(&folder), &error)),
    };
    let mut names: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.path().join("private_key.json").exists())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    let mut found = Vec::new();
    for name in names {
        match load(&folder, &name) {
            Ok(account) => found.push(account),
            Err(failure) => run
                .talk
                .warning(&format!("Leaving out an account: {}", failure.text())),
        }
    }
    Ok(found)
}
/// The account to use, if there is one.
pub fn find(run: &Run) -> Result<Option<Account>, Failure> {
    if let Some(id) = run.options.text("account") {
        if id.contains('/') || !folder(run).join(id).join("private_key.json").exists() {
            return Err(Failure::Plain(format!(
                "Account at {} does not exist",
                shown(&folder(run).join(id))
            )));
        }
        return load(&folder(run), id).map(Some);
    }
    let mut all = all(run)?;
    if all.len() < 2 {
        return Ok(all.pop());
    }
    if run.talk.alone() {
        return Err(Failure::Plain(format!(
            "There are several accounts with this server. Choose one with --account: {}",
            all.iter()
                .map(|own| own.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let choices: Vec<_> = all
        .iter()
        .map(|own| format!("{} ({})", own.id, own.url))
        .collect();
    match run.talk.menu("Which account should be used?", &choices)? {
        Some(chosen) => Ok(Some(all.swap_remove(chosen))),
        None => Err(Failure::Plain("No account has been chosen.".into())),
    }
}

/// Whether this can be an address for mail.
fn mail(text: &str) -> bool {
    let Some((user, host)) = text.split_once('@') else {
        return false;
    };
    let user_fits = user
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-/=?^_`{|}~.".contains(c));
    let label = |label: &str| {
        !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    !user.is_empty() && user_fits && host.contains('.') && host.split('.').all(label)
}
fn addresses(text: &str) -> Vec<String> {
    let parts = text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty());
    parts.map(String::from).collect()
}
/// The addresses of the options, or those that the user gives now. None for no address.
fn contacts(talk: &Talk, options: &Options) -> Result<Vec<String>, Failure> {
    if let Some(text) = options.text("email") {
        return Ok(addresses(text));
    }
    if options.on("no_email") || talk.alone() {
        return Ok(Vec::new());
    }
    let mut question = "Enter email address or hit Enter to skip.\n";
    loop {
        let canceled = || Failure::Plain("Error getting email address.".into());
        let answer = talk.input(question, "--email")?.ok_or_else(canceled)?;
        let all = addresses(&answer);
        if all.iter().all(|own| mail(own)) {
            return Ok(all);
        }
        talk.error(&format!("Invalid email address: {answer}."));
        question = "There is a problem with your email address. Enter email address or hit Enter \
                    to skip.\n";
    }
}

impl Account {
    /// Sign with this account from now on.
    pub fn enter(&self, acme: &mut Acme) -> Result<(), Failure> {
        let signer = keys::read(&self.key);
        acme.signer = Some(signer.ok_or_else(|| {
            let place = shown(&self.folder.join("private_key.json"));
            Failure::Plain(format!("{place}: not a key that certbot can use"))
        })?);
        acme.account = Some(self.url.clone());
        Ok(())
    }
}

/// What a server says about an account that it does not make.
fn refused(failure: Failure, contacts: &[String]) -> Failure {
    let Failure::Server(problem) = failure else {
        return failure;
    };
    let said = match problem.kind.as_str() {
        "invalidContact" | "invalidEmail" | "unsupportedContact" => format!(
            "The ACME server believes {} is an invalid email address. Please ensure it is a valid \
             email and attempt registration again.",
            contacts.join(",")
        ),
        _ => format!("Error returned by the ACME server: {}", problem.text()),
    };
    Failure::Plain(format!(
        "Unable to register an account with ACME server. {said}"
    ))
}

/// Make an account with the server and keep it.
pub fn register(run: &Run, acme: &mut Acme) -> Result<Account, Failure> {
    let (talk, options) = (run.talk, run.options);
    let test = options.on("dry_run");
    let contacts = if test && !options.given("email") {
        Vec::new()
    } else {
        contacts(talk, options)?
    };
    let mut agreed = options.on("tos") || test;
    if let Some(terms) = acme.directory.terms.clone().filter(|_| !agreed) {
        let question = format!(
            "Please read the Terms of Service at: {terms}\nYou must agree in order to register \
             with the ACME server. Do you agree?"
        );
        agreed = talk.choose(&question, ["(Y)es", "(N)o"], "--agree-tos", None)?;
        if !agreed {
            return Err(Failure::Plain(
                "Unable to register an account with ACME server. Registration cannot proceed \
                 without accepting Terms of Service."
                    .into(),
            ));
        }
    }
    let external = match (options.text("eab_kid"), options.text("eab_hmac_key")) {
        (Some(kid), Some(key)) => {
            let key = bu_cipher::pem::decode_url(key.trim());
            let key = key.ok_or_else(|| {
                Failure::Plain("--eab-hmac-key: the key has to be base64url".into())
            })?;
            Some((kid, key))
        }
        _ if acme.directory.external => {
            let problem = Problem {
                kind: "externalAccountRequired".into(),
                detail: "The server requires external account binding.".into(),
                ..Problem::default()
            };
            return Err(Failure::Plain(problem.text()));
        }
        _ => None,
    };
    let bits = options.number("rsa_key_size").unwrap_or(2048) as usize;
    let key = keys::account(bits).map_err(|error| Failure::io("new key", &error))?;
    acme.signer = keys::read(&key);
    acme.account = None;
    let external = external.as_ref().map(|(kid, key)| (*kid, &key[..]));
    // Whatever the server's terms, the word that we agree goes along: they are those of its
    // directory, or none.
    let url = acme
        .register(
            &contacts,
            agreed || acme.directory.terms.is_none(),
            external,
        )
        .map_err(|failure| refused(failure, &contacts))?;
    let signer = acme.signer.as_ref().ok_or(Failure::Told)?;
    let id = signer.id();
    let account = Account {
        folder: folder(run).join(&id),
        id,
        key,
        url,
    };
    account
        .save(&run.folders.config)
        .map_err(|error| Failure::io(&shown(&account.folder), &error))?;
    talk.notice("Account registered.");
    Ok(account)
}
/// The name of this machine, as uname(1) gives it.
fn host() -> String {
    let names = bu_sys::system_fields();
    names.map_or_else(
        |_| "localhost".into(),
        |names| names[1].to_string_lossy().into_owned(),
    )
}
impl Account {
    fn save(&self, config: &Path) -> io::Result<()> {
        // Nobody else sees any of these folders.
        let mut path = config.to_path_buf();
        for part in self
            .folder
            .strip_prefix(config)
            .unwrap_or(&self.folder)
            .components()
        {
            path.push(part);
            files::make(&path, 0o700)?;
        }
        let meta = Json::object([
            (
                "creation_dt",
                clock::format(clock::now(), "%Y-%m-%dT%H:%M:%SZ").into(),
            ),
            ("creation_host", host().into()),
        ]);
        let place = Json::object([
            ("body", Json::object([])),
            ("uri", self.url.as_str().into()),
        ]);
        // The key comes last, as a folder without it is no account.
        for (name, json, mode) in [
            ("meta.json", &meta, 0o644),
            ("regr.json", &place, 0o644),
            ("private_key.json", &self.key, 0o400),
        ] {
            files::write_new(&self.folder.join(name), json.to_string().as_bytes(), mode)?;
        }
        files::sync(&self.folder)
    }
    pub fn delete(&self) -> Result<(), Failure> {
        std::fs::remove_dir_all(&self.folder)
            .map_err(|error| Failure::io(&shown(&self.folder), &error))?;
        // The folders of the server too, if no other account is in them.
        let mut above = self.folder.parent();
        while let Some(path) = above.filter(|path| !path.ends_with("accounts")) {
            if std::fs::remove_dir(path).is_err() {
                break;
            }
            above = path.parent();
        }
        Ok(())
    }
}

/// The account for an order, which is made if there is none.
pub fn enter(run: &Run, acme: &mut Acme) -> Result<Account, Failure> {
    match find(run)? {
        Some(account) => {
            account.enter(acme)?;
            Ok(account)
        }
        None => register(run, acme),
    }
}

/// `certbot register`
pub fn make(run: &Run) -> Result<(), Failure> {
    if !all(run)?.is_empty() {
        return Err(Failure::Plain(
            "There is an existing account; registration of a duplicate account with this command \
             is currently unsupported."
                .into(),
        ));
    }
    let mut acme = run.connect("register")?;
    register(run, &mut acme).map(|_| ())
}
fn existing(run: &Run, article: &str) -> Result<Account, Failure> {
    if all(run)?.is_empty() {
        return Err(Failure::Plain(format!(
            "Could not find {article}existing account for server {}.",
            run.server
        )));
    }
    find(run)?.ok_or(Failure::Told)
}
/// `certbot update_account`
pub fn update(run: &Run) -> Result<(), Failure> {
    let account = existing(run, "an ")?;
    let contacts = contacts(run.talk, run.options)?;
    let mut acme = run.connect("update_account")?;
    account.enter(&mut acme)?;
    acme.set_contacts(&contacts)
        .map_err(|failure| refused(failure, &contacts))?;
    if contacts.is_empty() {
        run.talk
            .notice("Any contact information associated with this account has been removed.");
    } else {
        run.talk.notice(&format!(
            "Your e-mail address was updated to {}.",
            contacts.join(",")
        ));
    }
    Ok(())
}
/// `certbot show_account`
pub fn show(run: &Run) -> Result<(), Failure> {
    let account = existing(run, "an ")?;
    let mut acme = run.connect("show_account")?;
    account.enter(&mut acme)?;
    let contacts = acme.contacts()?;
    let thumbprint = acme.signer.as_ref().map(|signer| signer.thumbprint());
    run.talk.notice(&format!(
        "Account details for server {}:\n  Account URL: {}\n  Account Thumbprint: {}\n  Email \
         contact{}: {}",
        run.server,
        account.url,
        thumbprint.unwrap_or_default(),
        if contacts.len() > 1 { "s" } else { "" },
        if contacts.is_empty() {
            "none".into()
        } else {
            contacts.join(", ")
        },
    ));
    Ok(())
}
/// `certbot unregister`
pub fn end(run: &Run) -> Result<(), Failure> {
    let account = existing(run, "")?;
    let question = "Are you sure you would like to irrevocably deactivate your account?";
    if !run
        .talk
        .choose(question, ["(D)eactivate", "(A)bort"], "", Some(true))?
    {
        return Err(Failure::Plain("Deactivation aborted.".into()));
    }
    let mut acme = run.connect("unregister")?;
    account.enter(&mut acme)?;
    acme.deactivate(&account.url)?;
    account.delete()?;
    run.talk.notice("Account deactivated.");
    Ok(())
}

#[test]
fn addresses_for_mail() {
    for good in ["me@example.org", "a.b+c@x-y.example"] {
        assert!(mail(good), "{good}");
    }
    for bad in [
        "bad",
        "a@b",
        "@example.org",
        "a b@example.org",
        "a@b..org",
        "a@b@c.org",
    ] {
        assert!(!mail(bad), "{bad}");
    }
}
