//! The web servers whose settings waxseal can change. A plug-in reads the settings, answers
//! challenges through the server, and installs certificates in it. All that it changes goes
//! through `saved`, so that it can go back.
use crate::answer::Wanted;
use crate::conf::{Conf, OPTIONS};
use crate::options::Value;
use crate::saved::{self, Changes, New, Open};
use crate::{files, steps, stop, talk::shown, Failure, Run};
use bu_bytes::Charset;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// What marks a line of ours. The original has the same, so that each knows the lines of the
/// other.
pub const MARK: &str = " # managed by Certbot";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Apache,
    Nginx,
}
pub const ALL: [Kind; 2] = [Kind::Apache, Kind::Nginx];

/// The changes of a web server that an option asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extra {
    Redirect,
    Hsts,
    Upgrade,
    Staple,
    /// The time of the second one, longer step by step.
    Steps,
}
impl Extra {
    fn name(self) -> &'static str {
        match self {
            Self::Redirect => "redirect",
            Self::Hsts | Self::Steps => "Strict-Transport-Security",
            Self::Upgrade => "Upgrade-Insecure-Requests",
            Self::Staple => "OCSP Stapling",
        }
    }
    /// Those that this run is for. A redirect is there unless the user says no.
    fn wanted(run: &Run) -> Vec<Self> {
        let options = run.options;
        let usual = options.verb != "enhance" && !options.off("redirect");
        let all = [
            (Self::Redirect, usual || options.on("redirect")),
            (Self::Hsts, options.on("hsts")),
            (Self::Upgrade, options.on("uir")),
            (Self::Staple, options.on("staple")),
            (Self::Steps, options.on("auto_hsts")),
        ];
        all.into_iter()
            .filter(|(_, on)| *on)
            .map(|(own, _)| own)
            .collect()
    }
}

/// The files of a certificate.
pub struct Files {
    pub key: PathBuf,
    pub chain: PathBuf,
    /// The certificate with its chain.
    pub whole: PathBuf,
}
impl Files {
    pub fn of(lineage: &crate::lineage::Lineage) -> Self {
        Self {
            key: lineage.link("privkey"),
            chain: lineage.link("chain"),
            whole: lineage.link("fullchain"),
        }
    }
}

/// The settings of one web server.
pub trait Site {
    /// The names that its sites have, each once.
    fn names(&self) -> Result<Vec<String>, String>;
    /// Have the server answer these challenges.
    fn answer(&mut self, wanted: &[Wanted]) -> Result<(), String>;
    /// Give the sites of a name this certificate. The files that have them come back.
    fn deploy(&mut self, name: &str, files: &Files) -> Result<Vec<PathBuf>, String>;
    fn enhance(&mut self, names: &[String], extra: Extra, files: &Files) -> Result<(), String>;
    fn texts(&self) -> &Texts;
    /// Give the sites of these names Strict-Transport-Security with this time, and a mark each.
    fn begin_steps(&mut self, _names: &[String], _time: u32) -> Result<Vec<String>, String> {
        Err(steps::unknown())
    }
    /// The marks of the sites of these names.
    fn marks(&self, _names: &[String]) -> Vec<String> {
        Vec::new()
    }
    /// Change the time in the site with this mark.
    fn set_step(&mut self, _mark: &str, _time: u32) -> Result<(), String> {
        Err(steps::unknown())
    }
}

/// One change of a text: the bytes from here to there give way to others.
#[derive(Debug)]
pub struct Edit {
    pub from: usize,
    pub to: usize,
    pub new: Vec<u8>,
}
impl Edit {
    pub fn add(at: usize, new: impl Into<Vec<u8>>) -> Self {
        Self {
            from: at,
            to: at,
            new: new.into(),
        }
    }
    /// Make these changes, no two of which overlap.
    pub fn all(text: &[u8], mut edits: Vec<Self>) -> Vec<u8> {
        edits.sort_by_key(|edit| edit.from);
        let mut out = Vec::with_capacity(text.len());
        let mut at = 0;
        for edit in edits {
            out.extend_from_slice(&text[at..edit.from.max(at)]);
            out.extend_from_slice(&edit.new);
            at = edit.to.max(at);
        }
        out.extend_from_slice(&text[at..]);
        out
    }
    /// Take a directive out, with its line if nothing else but a comment is on it.
    pub fn cut(text: &[u8], from: usize, to: usize) -> Self {
        let blank = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\r');
        let start = text[..from].iter().rposition(|byte| !blank(byte));
        let start = start.map_or(0, |at| at + 1);
        let begins = start == 0 || text[start - 1] == b'\n';
        let end = text[to..].iter().position(|byte| !blank(byte));
        let end = end.map_or(text.len(), |at| to + at);
        let line = text[end..].iter().position(|byte| *byte == b'\n');
        let ends = matches!(text.get(end), None | Some(b'\n' | b'#'));
        let (from, to) = if begins && ends {
            (start, line.map_or(text.len(), |at| end + at + 1))
        } else {
            (from, to)
        };
        Self {
            from,
            to,
            new: Vec::new(),
        }
    }
}

/// The settings files of a web server, as they are to be. Each has its real path here, so that
/// a file with two names is one.
#[derive(Default)]
pub struct Texts {
    now: BTreeMap<PathBuf, Vec<u8>>,
    changed: BTreeSet<PathBuf>,
    /// The files that others have text of.
    made: BTreeMap<PathBuf, Vec<PathBuf>>,
    links: BTreeMap<PathBuf, PathBuf>,
}
impl Texts {
    /// Read a file, and say where it is.
    pub fn open(&mut self, path: &Path) -> Result<PathBuf, String> {
        if self.now.contains_key(path) {
            return Ok(path.into());
        }
        let wrong = |error| format!("{}: {}", shown(path), bu_sys::errno::reason(&error));
        let real = std::fs::canonicalize(path).map_err(wrong)?;
        if !self.now.contains_key(&real) {
            let text = files::read(&real).map_err(wrong)?;
            self.now.insert(real.clone(), text);
        }
        Ok(real)
    }
    pub fn text(&self, path: &Path) -> &[u8] {
        self.now.get(path).map_or(&[], Vec::as_slice)
    }
    pub fn edit(&mut self, path: &Path, edits: Vec<Edit>) {
        let new = Edit::all(self.text(path), edits);
        if new != self.text(path) {
            self.write(path, new);
        }
    }
    pub fn write(&mut self, path: &Path, text: Vec<u8>) {
        self.now.insert(path.into(), text);
        self.changed.insert(path.into());
    }
    /// Say that a file gets text of another. Whoever may not read that one may not read this one
    /// either.
    pub fn takes(&mut self, path: &Path, from: &Path) {
        if path != from {
            self.made.entry(path.into()).or_default().push(from.into());
        }
    }
    pub fn link(&mut self, path: &Path, to: &Path) {
        self.links.insert(path.into(), to.into());
    }
    /// Whether a file is there, or will be.
    pub fn has(&self, path: &Path) -> bool {
        self.now.contains_key(path) || self.links.contains_key(path) || path.exists()
    }
    /// The links that will be there.
    pub fn links(&self) -> &BTreeMap<PathBuf, PathBuf> {
        &self.links
    }
    /// All that is to change on the disk.
    pub fn changes(&self) -> Changes {
        let texts = self.changed.iter();
        let texts = texts.map(|path| {
            let text = self.text(path).to_vec();
            let new = match self.made.get(path) {
                Some(from) => New::Made(text, from.clone()),
                None => New::Text(text),
            };
            (path.clone(), new)
        });
        let links = self.links.iter();
        let links = links.map(|(path, to)| (path.clone(), New::Link(to.clone())));
        texts.chain(links).collect()
    }
}

/// The paths that a pattern with *, ?, and [] matches, in the order of their names.
pub fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.components() {
        let part = part.as_os_str();
        if !part.as_bytes().iter().any(|byte| b"*?[".contains(byte)) {
            found.iter_mut().for_each(|path| path.push(part));
            continue;
        }
        let own = bu_glob::Pattern::plain(part.as_bytes(), Charset::default());
        let dots = part.as_bytes().starts_with(b".");
        let mut next = Vec::new();
        for folder in &found {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let hidden = name.as_bytes().starts_with(b".") && !dots;
                if !hidden && own.matches(name.as_bytes()) {
                    next.push(folder.join(name));
                }
            }
        }
        found = next;
    }
    found.retain(|path| path.symlink_metadata().is_ok());
    found.sort();
    found
}

/// Where the programs of administrators are, beside the PATH.
const MORE: [&str; 3] = ["/usr/sbin", "/usr/local/sbin", "/usr/local/bin"];
/// Find a program by its name, or by its path.
fn program(name: &str) -> Option<PathBuf> {
    let runs = |path: &PathBuf| {
        let own = std::fs::metadata(path);
        own.is_ok_and(|own| own.is_file() && own.permissions().mode() & 0o111 != 0)
    };
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(runs);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::env::split_paths(&path).chain(MORE.map(PathBuf::from));
    folders.map(|folder| folder.join(name)).find(runs)
}

/// The settings of a plug-in that a certificate keeps.
const SAVED: [&str; 11] = [
    "nginx_ctl",
    "nginx_server_root",
    "nginx_sleep_seconds",
    "apache_ctl",
    "apache_server_root",
    "apache_vhost_root",
    "apache_challenge_location",
    "apache_le_vhost_ext",
    "apache_handle_modules",
    "apache_handle_sites",
    "https_port",
];
/// Whether a setting of a certificate is one of a web server.
pub fn owns(key: &str) -> bool {
    SAVED.contains(&key)
}
/// Put what the user said about the web server into the settings of a certificate.
pub fn remember(conf: &mut Conf, run: &Run) {
    if let Some(kind) = run.installer.get() {
        conf.set(OPTIONS, "installer", kind.name().into());
    }
    for key in SAVED {
        match run.typed.value(key) {
            Some(Value::Text(text)) => conf.set(OPTIONS, key, text.as_str().into()),
            Some(Value::Number(number)) => {
                conf.set(OPTIONS, key, number.to_string().as_str().into());
            }
            _ => {}
        }
    }
}

impl Kind {
    pub fn named(name: &str) -> Option<Self> {
        ALL.into_iter().find(|own| own.name() == name)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Apache => "apache",
            Self::Nginx => "nginx",
        }
    }
    /// Its name in a sentence.
    pub fn title(self) -> &'static str {
        match self {
            Self::Apache => "Apache",
            Self::Nginx => "nginx",
        }
    }
    /// The name of its program in the options, or else the first of the usual ones that is
    /// there.
    fn control(self, run: &Run) -> Option<String> {
        let (key, usual): (_, &[&str]) = match self {
            Self::Apache => ("apache_ctl", &["apache2ctl", "apachectl"]),
            Self::Nginx => ("nginx_ctl", &["nginx", "teapot"]),
        };
        match run.options.text(key) {
            Some(own) => program(own).map(|_| own.into()),
            None => {
                let found = usual.iter().find(|name| program(name).is_some());
                found.map(|name| name.to_string())
            }
        }
    }
    /// Whether its program is there.
    pub fn usable(self, run: &Run) -> bool {
        self.control(run).is_some()
    }
    /// The folder with its settings.
    fn root(self, run: &Run) -> PathBuf {
        let (key, usual) = match self {
            Self::Apache => (
                "apache_server_root",
                &["/etc/apache2", "/etc/httpd", "/usr/local/etc/apache24"][..],
            ),
            Self::Nginx => (
                "nginx_server_root",
                &["/etc/nginx", "/usr/local/etc/nginx"][..],
            ),
        };
        run.options.path(key).unwrap_or_else(|| {
            let there = usual.iter().find(|path| Path::new(path).is_dir());
            there.unwrap_or(&usual[0]).into()
        })
    }
    /// What its control program gets for these words.
    fn words(self, run: &Run, words: &[&str]) -> Vec<String> {
        let mut all = Vec::new();
        if self == Self::Nginx {
            all.extend(["-c".into(), shown(&self.root(run).join("nginx.conf"))]);
        }
        all.extend(words.iter().map(|word| word.to_string()));
        all
    }
    /// Run its control program. What it says comes back, also from a failure.
    pub fn ask(self, run: &Run, words: &[&str]) -> Result<String, String> {
        let name = self.control(run).ok_or_else(|| self.missing())?;
        let path = program(&name).ok_or_else(|| self.missing())?;
        let words = self.words(run, words);
        run.talk
            .debug(&format!("Running {name} {}", words.join(" ")));
        // A server that this starts lives on. It would keep a pipe open, but not a file.
        let place = run.folders.work.join(".output");
        let _ = std::fs::remove_file(&place);
        let reason = |error: std::io::Error| format!("{name}: {}", bu_sys::errno::reason(&error));
        let output = files::write_new(&place, b"", 0o600).map_err(reason)?;
        let mut command = Command::new(path);
        command
            .args(&words)
            .stdin(Stdio::null())
            .stdout(output.try_clone().map_err(reason)?)
            .stderr(output);
        let done = bu_sys::preserve_sigpipe(&mut command).status();
        let text = files::read(&place).unwrap_or_default();
        let _ = std::fs::remove_file(&place);
        let text = String::from_utf8_lossy(&text).trim_end().to_string();
        run.talk.debug(&text);
        match done.map_err(reason)?.success() {
            true => Ok(text),
            false => Err(text),
        }
    }
    fn missing(self) -> String {
        match self {
            Self::Apache => "Could not find a usable 'apache2ctl' or 'apachectl' program.".into(),
            Self::Nginx => "Could not find a usable 'nginx' binary. Ensure nginx exists, the \
                            binary is executable, and your PATH is set correctly."
                .into(),
        }
    }
    /// Whether the server takes its settings as they are on the disk.
    fn test(self, run: &Run) -> Result<(), String> {
        let word = match self {
            Self::Apache => "configtest",
            Self::Nginx => "-t",
        };
        self.ask(run, &[word]).map(drop).map_err(|output| {
            let Some(name) = self.control(run) else {
                return output;
            };
            let words = self.words(run, &[word]).join(" ");
            format!("Error while running {name} {words}.\n\n{output}\n")
        })
    }
    /// Have the server read its settings, or start it if it does not run.
    pub fn reload(self, run: &Run) -> Result<(), String> {
        match self {
            // It starts one that does not run.
            Self::Apache => self.ask(run, &["graceful"]).map_err(|output| {
                format!("Unable to restart apache using 'apache2ctl graceful':\n{output}")
            })?,
            Self::Nginx => match self.ask(run, &["-s", "reload"]) {
                Ok(output) => output,
                Err(_) => self
                    .ask(run, &[])
                    .map_err(|output| format!("nginx restart failed:\n{output}"))?,
            },
        };
        // It says nothing once its processes have the new settings.
        let time = run.options.number("nginx_sleep_seconds").unwrap_or(1);
        std::thread::sleep(Duration::from_secs(time.clamp(0, 3600) as u64));
        Ok(())
    }
    /// Read its settings.
    pub fn open(self, run: &Run) -> Result<Box<dyn Site>, Failure> {
        saved::mend(run)?;
        let root = self.root(run);
        if run.locks.borrow().iter().all(|lock| !lock.is_in(&root)) {
            let lock = files::lock_one(&root)?;
            run.locks.borrow_mut().push(lock);
        }
        let name = self.name();
        let broken = |reason: String| {
            Failure::Plain(format!(
                "{reason}\nThe {name} plugin is not working; there may be problems with your \
                 existing configuration."
            ))
        };
        self.test(run).map_err(broken)?;
        Ok(match self {
            Self::Nginx => {
                Box::new(crate::nginx::Nginx::open(run, &root.join("nginx.conf")).map_err(broken)?)
            }
            Self::Apache => Box::new(crate::apache::Apache::open(run, &root).map_err(broken)?),
        })
    }
    /// Write changes, and have the server take them. If it does not, they are gone again.
    pub fn change<'r>(self, run: &'r Run<'r>, changes: &Changes) -> Result<Open<'r>, Failure> {
        let open = saved::change(run, self, changes)?;
        self.test(run).map_err(Failure::Plain)?;
        stop::check()?;
        if let Err(reason) = self.reload(run) {
            drop(open);
            let _ = self.reload(run);
            return Err(Failure::Plain(reason));
        }
        Ok(open)
    }
}

/// Answers to challenges in the settings of a web server. They go when this does.
pub struct Held<'r> {
    run: &'r Run<'r>,
    kind: Kind,
    open: Option<Open<'r>>,
}
impl Drop for Held<'_> {
    fn drop(&mut self) {
        drop(self.open.take());
        let _calm = stop::later();
        if let Err(reason) = self.kind.reload(self.run) {
            self.run.talk.error(&reason);
        }
    }
}
pub fn put<'r>(run: &'r Run<'r>, kind: Kind, wanted: &[Wanted]) -> Result<Held<'r>, Failure> {
    let mut site = kind.open(run)?;
    site.answer(wanted).map_err(Failure::Plain)?;
    let open = Some(kind.change(run, &site.texts().changes())?);
    Ok(Held { run, kind, open })
}

/// Which web server a run is for, by its options or by what is there.
pub fn installer(run: &Run) -> Result<Kind, Failure> {
    let kind = pick(run)?;
    if run.options.on("auto_hsts") && kind != Kind::Apache {
        return Err(Failure::Plain(steps::unknown()));
    }
    Ok(kind)
}
fn pick(run: &Run) -> Result<Kind, Failure> {
    if let Some(kind) = run.options.text("installer").and_then(Kind::named) {
        return Ok(kind);
    }
    if let Some(plugin) = run.options.text("authenticator") {
        crate::obtain::known(plugin)?;
        return Err(Failure::Plain(format!(
            "The plugin {plugin} gets certificates, and installs them in no web server. To get one \
             without that, run \"{0} certonly\", as in\n\n    {0} certonly -a {plugin}\n\nTo install \
             it as well, name the web server with --installer.",
            crate::called()
        )));
    }
    let usable: Vec<Kind> = ALL.into_iter().filter(|kind| kind.usable(run)).collect();
    match usable[..] {
        [] => Err(Failure::Plain(format!(
            "{} doesn't know how to automatically configure the web server on this system. \
             However, it can still get a certificate for you. Please run \"{} certonly\" to do \
             so. You'll need to manually configure your web server to use the resulting \
             certificate.",
            crate::title(),
            crate::called()
        ))),
        [one] => Ok(one),
        _ if run.talk.alone() => Err(crate::obtain::no_plugin()),
        _ => {
            let about = |kind: &Kind| {
                let mut all = crate::obtain::plugins();
                let about = all.find(|(name, _)| *name == kind.name());
                about.map_or(String::new(), |(name, about)| format!("{about} ({name})"))
            };
            let question = match &*run.options.verb {
                "run" => "How would you like to authenticate and install certificates?",
                "rollback" => "Which installer should be used for rollback?",
                _ => "How would you like to install certificates?",
            };
            let choices: Vec<_> = usable.iter().map(about).collect();
            let chosen = run.talk.menu(question, &choices)?;
            chosen
                .map(|index| usable[index])
                .ok_or_else(|| Failure::Plain("No installer was chosen.".into()))
        }
    }
}

/// Ask for which of its names the certificate is to be. None if it has no names.
pub fn names(run: &Run, kind: Kind) -> Result<Option<Vec<String>>, Failure> {
    let names = kind.open(run)?.names().map_err(Failure::Plain)?;
    if names.is_empty() || !run.talk.asks() {
        return Ok(None);
    }
    let chosen = run.talk.list(
        "Which names would you like to activate HTTPS for?\nWe recommend selecting either all \
         domains, or all domains in a VirtualHost/server block.",
        &names,
    )?;
    let chosen = chosen.ok_or_else(crate::obtain::no_names)?;
    Ok(Some(
        chosen
            .into_iter()
            .map(|index| names[index].clone())
            .collect(),
    ))
}

/// Give the sites of these names the certificate, with all that the options ask for.
pub fn install(
    run: &Run,
    kind: Kind,
    files: &Files,
    names: &[String],
    lineage: Option<&str>,
) -> Result<(), Failure> {
    run.talk.notice("Deploying certificate");
    let failed = |what: &str, failure: Failure| {
        if matches!(failure, Failure::Stopped) {
            return failure;
        }
        run.talk.error(what);
        if let Some(name) = lineage {
            run.talk.notice(&format!(
                "\nNEXT STEPS:\n- The certificate was saved, but could not be installed \
                 (installer: {}). After fixing the error shown below, try installing it again by \
                 running:\n  {} install --cert-name {name}\n",
                kind.name(),
                crate::called()
            ));
        }
        failure
    };
    let deploy = || {
        let mut site = kind.open(run)?;
        let mut placed = Vec::new();
        for name in names {
            for path in site.deploy(name, files).map_err(Failure::Plain)? {
                placed.push((name, path));
            }
        }
        if site.texts().changes().is_empty() {
            // The files of the certificate can be new behind the same names.
            kind.reload(run).map_err(Failure::Plain)?;
        } else {
            kind.change(run, &site.texts().changes())?.keep()?;
        }
        Ok(placed)
    };
    let placed = deploy().map_err(|failure| failed("Could not install certificate", failure))?;
    for (name, path) in placed {
        run.talk.notice(&format!(
            "Successfully deployed certificate for {name} to {}",
            shown(&path)
        ));
    }
    for extra in Extra::wanted(run) {
        enhance(run, kind, extra, files, names).map_err(|failure| {
            let what = format!(
                "Unable to set the {} enhancement for {}.",
                extra.name(),
                names.join(", ")
            );
            failed(&what, failure)
        })?;
    }
    Ok(())
}
fn enhance(
    run: &Run,
    kind: Kind,
    extra: Extra,
    files: &Files,
    names: &[String],
) -> Result<(), Failure> {
    stop::check()?;
    if extra == Extra::Steps {
        return steps::begin(run, kind, names);
    }
    let mut site = kind.open(run)?;
    site.enhance(names, extra, files).map_err(Failure::Plain)?;
    if site.texts().changes().is_empty() {
        run.talk.info(&format!(
            "The {} enhancement is there already.",
            extra.name()
        ));
        return Ok(());
    }
    kind.change(run, &site.texts().changes())?.keep()
}

/// The certificate that --cert-name names, or that the user picks.
fn chosen(run: &Run, question: &str) -> Result<crate::lineage::Lineage, Failure> {
    let name = match run.options.text("certname") {
        Some(name) => name.to_string(),
        None => {
            let names = crate::manage::names(run)?;
            if run.talk.alone() {
                return Err(run.talk.unnamed(question, &names, true));
            }
            let index = run.talk.menu(question, &names)?;
            let index = index.ok_or_else(|| Failure::Plain("User ended interaction.".into()))?;
            names[index].clone()
        }
    };
    crate::lineage::named(run.folders, &name)
}

/// waxseal install
pub fn install_only(run: &Run) -> Result<(), Failure> {
    let options = run.options;
    let kind = installer(run)?;
    run.installer.set(Some(kind));
    let own = ["cert_path", "key_path", "fullchain_path"];
    if own.iter().any(|key| options.given(key)) && !options.given("certname") {
        let need = |key: &str| {
            let option = format!("--{}", key.replace('_', "-"));
            options.path(key).ok_or_else(|| {
                Failure::Plain(format!(
                    "The {} plugin currently requires {option} to install a certificate.",
                    kind.name()
                ))
            })
        };
        let whole = need("fullchain_path")?;
        let files = Files {
            key: need("key_path")?,
            chain: options.path("chain_path").unwrap_or_else(|| whole.clone()),
            whole,
        };
        let names = match &options.domains[..] {
            [] => names(run, kind)?.ok_or_else(crate::obtain::no_names)?,
            names => names.to_vec(),
        };
        return install(run, kind, &files, &names, None);
    }
    let mut lineage = chosen(run, "Which certificate would you like to install?")?;
    let mut names = lineage.certificate().map_err(Failure::Plain)?.names;
    if !options.domains.is_empty() {
        let other = options.domains.iter().find(|name| !names.contains(name));
        if let Some(other) = other {
            return Err(Failure::Plain(format!(
                "The certificate {} is not for the name {other}.",
                lineage.name
            )));
        }
        names.clone_from(&options.domains);
    }
    install(run, kind, &Files::of(&lineage), &names, Some(&lineage.name))?;
    // So that a renewal tells the server.
    remember(&mut lineage.conf, run);
    let saved = lineage.save_conf();
    saved.map_err(|error| Failure::io(&shown(&lineage.conf_path), &error))
}

/// waxseal enhance
pub fn enhance_only(run: &Run) -> Result<(), Failure> {
    let extras = Extra::wanted(run);
    if extras.is_empty() {
        run.talk.error(&format!(
            "Please specify one or more enhancement types to configure. To list the available \
             enhancement types, run:\n\n{} --help enhance\n",
            crate::called()
        ));
        return Err(Failure::Plain("No enhancements requested, exiting.".into()));
    }
    let kind = installer(run)?;
    let question = "Which certificate would you like to use to enhance your configuration?";
    let mut lineage = chosen(run, question)?;
    let mut names = lineage.certificate().map_err(Failure::Plain)?.names;
    if !run.options.domains.is_empty() {
        names.clone_from(&run.options.domains);
    } else if run.talk.asks() {
        let question = "Which domain names would you like to enable the selected enhancements for?";
        let chosen = run.talk.list(question, &names)?;
        let chosen = chosen.ok_or_else(|| Failure::Plain("User ended interaction.".into()))?;
        names = chosen.into_iter().map(|at| names[at].clone()).collect();
    }
    let files = Files::of(&lineage);
    for extra in extras {
        enhance(run, kind, extra, &files, &names).inspect_err(|_| {
            run.talk.error(&format!(
                "Unable to set the {} enhancement for {}.",
                extra.name(),
                names.join(", ")
            ));
        })?;
    }
    if run.options.on("auto_hsts") && lineage.option("installer").is_none_or(|own| own == "None") {
        // The renewals of this certificate take the next steps.
        run.installer.set(Some(kind));
        remember(&mut lineage.conf, run);
        let saved = lineage.save_conf();
        saved.map_err(|error| Failure::io(&shown(&lineage.conf_path), &error))?;
    }
    Ok(())
}

/// waxseal rollback
pub fn rollback(run: &Run) -> Result<(), Failure> {
    saved::mend(run)?;
    let count = run.options.number("checkpoints").unwrap_or(1);
    for (kind, undo) in saved::rollback(run, count.try_into().unwrap_or(usize::MAX))? {
        // The copies are there until the server has taken the old settings. If it does not, the
        // new ones come back.
        let open = kind.change(run, &undo.changes).inspect_err(|_| {
            run.talk.error(&format!(
                "{} did not take its old settings, so they stay as they were before this rollback.",
                kind.title()
            ));
        })?;
        open.settle()?;
        undo.finish(run)?;
    }
    Ok(())
}

/// Whether a name of a certificate, which can begin with `*.`, is for a name of a site.
pub fn covers(own: &str, name: &str) -> bool {
    let below = || {
        let above = own.strip_prefix("*.")?;
        let (first, rest) = name.split_once('.')?;
        Some(rest == above && !first.is_empty() && !first.contains('*'))
    };
    own == name || below().unwrap_or(false)
}

/// A path as the words of a setting. One with odd bytes would need quotes.
pub fn word(path: &Path) -> Result<String, String> {
    let odd = |c: char| c.is_whitespace() || c.is_control() || "\"'\\;{}$#%".contains(c);
    match path.to_str() {
        Some(text) if !text.contains(odd) => Ok(text.into()),
        _ => Err(format!(
            "{}: the settings of a web server cannot have this path without quotes",
            shown(path)
        )),
    }
}

/// The last part of a path.
pub fn last(path: &Path) -> &OsStr {
    path.file_name().unwrap_or_default()
}

#[test]
fn edits() {
    let text = b"a;\n  b; # note\nc; d;\n";
    let cut = |word: &[u8]| {
        let from = text
            .windows(word.len())
            .position(|own| own == word)
            .unwrap();
        Edit::cut(text, from, from + word.len())
    };
    let done = Edit::all(text, vec![cut(b"d;"), Edit::add(3, "x\n"), cut(b"b;")]);
    assert_eq!(done, b"a;\nx\nc; \n");
    assert_eq!(Edit::all(b"a;", vec![Edit::cut(b"a;", 0, 2)]), b"");
    assert!(covers("*.a.test", "b.a.test") && covers("a.test", "a.test"));
    assert!(!covers("*.a.test", "a.test") && !covers("*.a.test", "c.b.a.test"));
}
