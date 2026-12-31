//! The options of the command line and of gpg-agent.conf. The file is read again whenever the agent
//! is told to, and what the command line said stays above it.
use bu_assuan::place::Home;
use bu_pgp::{
    options::{command, file, flag, number, parse, value, Given, Known},
    say::shown,
};
use std::{
    ffi::{OsStr, OsString},
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub const TABLE: &[Known] = &[
    command("daemon"),
    command("server"),
    command("supervised"),
    command("gpgconf-list"),
    command("gpgconf-test"),
    command("use-standard-socket-p"),
    command("help").or('h'),
    command("version"),
    command("warranty"),
    command("dump-options"),
    flag("allow-emacs-pinentry"),
    flag("allow-loopback-pinentry"),
    flag("no-allow-loopback-pinentry"),
    flag("allow-mark-trusted"),
    flag("no-allow-mark-trusted"),
    flag("allow-preset-passphrase"),
    value("auto-expand-secmem"),
    flag("batch"),
    value("browser-socket"),
    value("check-passphrase-pattern"),
    value("check-sym-passphrase-pattern"),
    flag("csh").or('c'),
    value("debug"),
    flag("debug-all"),
    value("debug-level"),
    flag("debug-pinentry"),
    flag("debug-quick-random"),
    value("debug-wait"),
    value("default-cache-ttl"),
    value("default-cache-ttl-ssh"),
    flag("disable-check-own-socket"),
    flag("disable-extended-key-format"),
    flag("disable-scdaemon"),
    value("display"),
    flag("enable-extended-key-format"),
    flag("enable-passphrase-history"),
    flag("enable-putty-support"),
    flag("enable-ssh-support"),
    flag("enable-win32-openssh-support"),
    flag("enforce-passphrase-constraints"),
    value("extra-socket"),
    value("faked-system-time"),
    flag("grab"),
    flag("no-grab"),
    value("homedir"),
    flag("ignore-cache-for-signing"),
    value("inactivity-timeout"),
    flag("keep-display"),
    flag("keep-tty"),
    value("lc-ctype"),
    value("lc-messages"),
    value("listen-backlog"),
    value("log-file"),
    value("max-cache-ttl"),
    value("max-cache-ttl-ssh"),
    value("max-passphrase-days"),
    value("min-passphrase-len"),
    value("min-passphrase-nonalpha"),
    flag("no-allow-external-cache"),
    flag("no-detach"),
    flag("no-options"),
    flag("no-user-trustlist"),
    value("options"),
    flag("pinentry-formatted-passphrase"),
    value("pinentry-invisible-char"),
    value("pinentry-program"),
    value("pinentry-timeout"),
    value("pinentry-touch-file"),
    flag("quiet").or('q'),
    value("s2k-calibration"),
    value("s2k-count"),
    value("scdaemon-program"),
    flag("sh").or('s'),
    value("ssh-fingerprint-digest"),
    flag("steal-socket"),
    value("sys-trustlist-name"),
    value("tpm2daemon-program"),
    value("ttyname"),
    value("ttytype"),
    flag("use-standard-socket"),
    flag("no-use-standard-socket"),
    flag("verbose").or('v'),
    value("write-env-file"),
    value("xauthority"),
];

/// The options of scdaemon.conf, the file for smart cards.
const CARD_TABLE: &[Known] = &[
    value("application-priority"),
    flag("allow-admin"),
    value("card-timeout"),
    value("ctapi-driver"),
    value("debug"),
    flag("debug-all"),
    flag("debug-assuan-log-cats"),
    flag("debug-ccid-driver"),
    value("debug-level"),
    flag("debug-log-tid"),
    value("debug-wait"),
    flag("deny-admin"),
    value("disable-application"),
    flag("disable-ccid"),
    flag("disable-pinpad"),
    flag("enable-pinpad-varlen"),
    value("log-file"),
    value("pcsc-driver"),
    flag("pcsc-shared"),
    flag("quiet"),
    value("reader-port"),
    flag("verbose"),
];
/// What the file for smart cards in the user's folder sets.
pub fn card_options(home: &Path) -> Result<Settings, String> {
    let path = home.join("scdaemon.conf");
    let name = shown(path.as_os_str().as_encoded_bytes());
    match std::fs::read(&path) {
        Ok(raw) => file(CARD_TABLE, &raw)
            .map(Settings)
            .map_err(|(line, why)| format!("{name}:{line}: {why}")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("option file '{name}': {}", bu_diag::file_error(&e))),
    }
}
/// The options that a program for settings changes, with their usual values.
pub fn listed() -> String {
    let all = [
        ("debug-level", "\"none:"),
        ("default-cache-ttl", "600:"),
        ("default-cache-ttl-ssh", "1800:"),
        ("max-cache-ttl", "7200:"),
        ("max-cache-ttl-ssh", "7200:"),
        ("min-passphrase-len", "8:"),
        ("min-passphrase-nonalpha", "1:"),
        ("check-passphrase-pattern", ""),
        ("check-sym-passphrase-pattern", ""),
        ("max-passphrase-days", "0:"),
        ("ssh-fingerprint-digest", "\"sha256:"),
    ];
    // 16 says that there is a usual value.
    let one = |(name, value): (&str, &str)| format!("{name}:16:{value}\n");
    all.map(one).concat()
}
/// All that was set, of which the last word counts.
#[derive(Clone, Default)]
pub struct Settings(Vec<Given>);
impl Settings {
    pub fn text(&self, name: &str) -> Option<&OsStr> {
        let mut all = self.0.iter().rev();
        all.find(|own| own.name == name).map(|own| &*own.value)
    }
    pub fn has(&self, name: &str) -> bool {
        self.text(name).is_some()
    }
    pub fn count(&self, name: &str) -> usize {
        self.0.iter().filter(|own| own.name == name).count()
    }
    /// A number that is not below zero.
    pub fn number(&self, name: &str, usual: u32) -> u32 {
        let own = self.text(name).map(number);
        own.map_or(usual, |own| own.clamp(0, u32::MAX.into()) as u32)
    }
    /// Which one of two options came last.
    pub fn switch(&self, on: &str, off: &str, usual: bool) -> bool {
        let mut all = self.0.iter().rev();
        let last = all.find(|own| own.name == on || own.name == off);
        last.map_or(usual, |own| own.name == on)
    }
}
/// The command line, and what has to be known before the file is read.
pub struct Start {
    given: Vec<Given>,
    pub command: Option<&'static str>,
    pub operands: Vec<OsString>,
    pub home: Home,
}
impl Start {
    pub fn read(args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let (given, operands) = parse(TABLE, args)?;
        let is_command = |own: &&Given| {
            TABLE
                .iter()
                .any(|one| one.name == own.name && one.is_command)
        };
        let commands: Vec<_> = given
            .iter()
            .filter(is_command)
            .map(|own| own.name)
            .collect();
        // Whoever asks for help gets it, whatever else is there.
        let about = commands
            .iter()
            .find(|own| ["help", "version"].contains(own));
        let command = about.or(commands.last()).copied();
        let home = given.iter().rev().find(|own| own.name == "homedir");
        let home = Home::find(home.map(|own| &*own.value));
        Ok(Self {
            given,
            command,
            operands,
            home,
        })
    }
    /// The file with options, and whether it has to be there.
    pub fn file(&self) -> Option<(PathBuf, bool)> {
        let of = |name: &str| self.given.iter().rev().find(|own| own.name == name);
        match (of("options"), of("no-options")) {
            (Some(own), _) => Some((PathBuf::from(&own.value), true)),
            (None, Some(_)) => None,
            (None, None) => Some((self.home.path.join("gpg-agent.conf"), false)),
        }
    }
    /// What the file and the command line set together.
    pub fn settings(&self) -> Result<Settings, String> {
        let mut all = Vec::new();
        if let Some((path, needed)) = self.file() {
            let name = shown(path.as_os_str().as_encoded_bytes());
            match std::fs::read(&path) {
                Ok(raw) => {
                    let own = file(TABLE, &raw);
                    all = own.map_err(|(line, why)| format!("{name}:{line}: {why}"))?;
                }
                Err(e) if e.kind() == ErrorKind::NotFound && !needed => {}
                Err(e) => {
                    let why = bu_diag::file_error(&e);
                    return Err(format!("option file '{name}': {why}"));
                }
            }
        }
        all.extend(self.given.iter().cloned());
        Ok(Settings(all))
    }
}
