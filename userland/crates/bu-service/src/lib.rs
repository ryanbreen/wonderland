//! The services of Breenix: the table that init reads, the state that it publishes, and the requests
//! that it takes. services(5) of Breenix describes the first, and its svc(8) shows the others.
#![forbid(unsafe_code)]
use std::{
    collections::BTreeSet,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    time::Duration,
};

mod release;
mod times;
pub mod when;
mod words;
pub use release::Release;
pub use times::{ago, left, now, span, stamp};
pub use words::{safe, Program, Words};

pub const TABLE: &str = "/etc/breenix/services";
/// More tables, whose services last until the next boot.
pub const RUNTIME: &str = "/run/breenix/services.d";
/// The services that do not start on their own.
pub const DISABLED: &str = "/etc/breenix/disabled";
pub const STATE: &str = "/run/breenix/services";
pub const SOCKET: &str = "/run/breenix/svc.sock";

/// Names that other systems have for the same service. One that the table has goes before them.
const SAME: &[&[&str]] = &[
    &["sshd", "ssh"],
    &["cron", "crond"],
    &["syslogd", "syslog", "rsyslog", "inetutils-syslogd"],
    &[
        "ntp",
        "ntpd",
        "ntpsec",
        "chrony",
        "chronyd",
        "systemd-timesyncd",
    ],
    &["bdm", "display-manager"],
    &["teapot", "nginx"],
];

/// A service as a table has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Definition {
    /// The table, and the lines of the service in it.
    pub file: String,
    pub text: String,
    pub command: String,
    pub user: String,
    pub restart: String,
    pub needs: Vec<String>,
    /// Seconds between SIGTERM and SIGKILL.
    pub stop_timeout: String,
}

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
    /// The program did not start.
    Refused,
}

/// What init says of a service. Times are milliseconds of the monotonic clock.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub state: String,
    pub user: String,
    pub restart: String,
    pub needs: Vec<String>,
    pub pid: u32,
    pub starts: u64,
    pub since: u64,
    pub next: u64,
    pub exit: Option<Exit>,
    pub quick_failures: u64,
    /// An init of an older Breenix does not say these.
    pub reload: Option<bool>,
    pub main: Option<u32>,
    pub started: Option<u64>,
    pub ended: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Service {
    pub name: String,
    pub definition: Option<Definition>,
    /// Init has it.
    pub run: Option<Run>,
    pub enabled: bool,
}

/// systemd's words for the state of a service.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Active {
    pub active: &'static str,
    pub sub: &'static str,
}

impl Service {
    pub fn unit(&self) -> String {
        format!("{}.service", self.name)
    }
    pub fn active(&self) -> Active {
        let state = self.run.as_ref().map_or("stopped", |run| &run.state);
        let (active, sub) = match state {
            "running" => ("active", "running"),
            "done" => ("active", "exited"),
            "backoff" | "crash-loop" => ("activating", "auto-restart"),
            "waiting" => ("activating", "waiting"),
            "stopping" => ("deactivating", "stop-sigterm"),
            "failed" => ("failed", "failed"),
            _ => ("inactive", "dead"),
        };
        Active { active, sub }
    }
    /// systemd's word for whether init starts it with the system.
    pub fn enablement(&self) -> &'static str {
        match &self.definition {
            None => "",
            Some(_) if !self.enabled => "disabled",
            // Its table is gone with the next start of the system.
            Some(d) if d.file.starts_with(RUNTIME) => "enabled-runtime",
            Some(_) => "enabled",
        }
    }
    pub fn command(&self) -> &str {
        self.definition.as_ref().map_or("", |d| &d.command)
    }
    /// The name of the program, which its messages in the system log begin with.
    pub fn program(&self) -> &str {
        let path = self.command().split_whitespace().next().unwrap_or("");
        path.rsplit('/').next().unwrap_or("")
    }
    /// systemd's word for how the last run ended.
    pub fn result(&self) -> &'static str {
        let failing = ["failed", "backoff", "crash-loop"];
        let run = self.run.as_ref();
        let run = run.filter(|run| failing.contains(&run.state.as_str()));
        match run.and_then(|run| run.exit) {
            None | Some(Exit::Code(0)) => "success",
            Some(Exit::Code(_)) => "exit-code",
            Some(Exit::Signal(_)) => "signal",
            Some(Exit::Refused) => "resources",
        }
    }
    /// The other names that lead to this service.
    pub fn aliases(&self, system: &System) -> Vec<&'static str> {
        let group = SAME.iter().find(|group| group.contains(&&*self.name));
        let mut names = group.map_or(Vec::new(), |group| group.to_vec());
        names.retain(|name| system.exact(name).is_none());
        names
    }
}

/// What the files below a folder say, which is / but for --root.
#[derive(Debug, Default)]
pub struct System {
    root: PathBuf,
    pub services: Vec<Service>,
    /// Init publishes no state: it is another one, or this is a folder of files.
    pub running: bool,
    /// The random numbers and the network that services wait for.
    pub ready: Vec<&'static str>,
}

/// What tells of the services on this system.
pub fn here() -> bool {
    Path::new(SOCKET).exists() || Path::new(STATE).exists()
}

/// Write a file of the system that all may read. It holds the old text or the new one, and never a
/// part.
pub fn publish(path: &Path, text: &[u8]) -> io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let staged = path.with_file_name(format!(".{name}.new"));
    let mut file = fs::File::create(&staged)?;
    file.set_permissions(fs::Permissions::from_mode(0o644))?;
    file.write_all(text)?;
    file.sync_all()?;
    fs::rename(staged, path)
}

/// The path of a file of the system below the root.
pub fn below(root: &Path, path: &str) -> PathBuf {
    root.join(path.trim_start_matches('/'))
}

fn optional(path: &Path) -> io::Result<String> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(io::Error::new(
            e.kind(),
            format!("{}: {}", path.display(), bu_sys::errno::reason(&e)),
        )),
    }
}

/// The services of a table. Init checks each line. This takes what is there, and leaves one with a
/// wrong name out.
fn stanzas(text: &str, file: &str) -> Vec<(String, Definition)> {
    let mut found: Vec<(String, Definition)> = Vec::new();
    // Comments and blank lines belong to a service if more of its lines follow.
    let mut between = String::new();
    for line in text.lines() {
        let bare = line.trim();
        if let Some(name) = bare.strip_prefix('[') {
            let name = name.strip_suffix(']').unwrap_or("");
            let definition = Definition {
                file: file.into(),
                text: format!("{line}\n"),
                user: "root".into(),
                restart: "always".into(),
                stop_timeout: "5".into(),
                ..Definition::default()
            };
            found.push((name.into(), definition));
            between.clear();
            continue;
        }
        let Some((_, last)) = found.last_mut() else {
            continue;
        };
        between += line;
        between.push('\n');
        if bare.is_empty() || bare.starts_with('#') {
            continue;
        }
        last.text += &std::mem::take(&mut between);
        let Some((key, value)) = bare.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "command" => last.command = value.into(),
            "user" => last.user = value.into(),
            "restart" => last.restart = value.into(),
            "stop-timeout" => last.stop_timeout = value.into(),
            "needs" => last.needs = words(value),
            _ => {}
        }
    }
    found.retain(|(name, _)| valid(name));
    found
}

fn words(list: &str) -> Vec<String> {
    let end = |c: char| c == ',' || c.is_ascii_whitespace();
    let words = list.split(end).filter(|w| !w.is_empty() && *w != "-");
    words.map(str::to_owned).collect()
}

/// Whether init takes this for the name of a service.
pub fn valid(name: &str) -> bool {
    let good = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    (1..=32).contains(&name.len())
        && good(name.as_bytes()[0])
        && name.bytes().all(|b| good(b) || b == b'-')
}

impl System {
    pub fn read(root: &Path) -> io::Result<Self> {
        let mut system = Self {
            root: root.into(),
            ..Self::default()
        };
        let mut tables = vec![TABLE.to_owned()];
        if let Ok(more) = fs::read_dir(below(root, RUNTIME)) {
            let names = more.flatten().map(|entry| entry.file_name());
            let mut names: Vec<_> = names.map(|n| n.to_string_lossy().into_owned()).collect();
            names.sort();
            tables.extend(names.iter().map(|name| format!("{RUNTIME}/{name}")));
        }
        for file in tables {
            for (name, definition) in stanzas(&optional(&below(root, &file))?, &file) {
                if system.exact(&name).is_none() {
                    let definition = Some(definition);
                    system.services.push(Service {
                        name,
                        definition,
                        ..Service::default()
                    });
                }
            }
        }
        system.state(&optional(&below(root, STATE))?);
        let disabled = system.disabled()?;
        for service in &mut system.services {
            service.enabled = !disabled.contains(&service.name);
        }
        Ok(system)
    }

    fn disabled(&self) -> io::Result<BTreeSet<String>> {
        let text = optional(&below(&self.root, DISABLED))?;
        let names = text.lines().map(str::trim).filter(|name| !name.is_empty());
        Ok(names.map(str::to_owned).collect())
    }

    /// Take what init publishes, a line for each service with fields like pid=12.
    fn state(&mut self, text: &str) {
        for line in text.lines() {
            let mut fields = line.split(' ');
            let kind = fields.next().unwrap_or("");
            let name = if kind == "service" {
                fields.next().unwrap_or("")
            } else {
                ""
            };
            let fields: Vec<_> = fields.filter_map(|field| field.split_once('=')).collect();
            let get = |key: &str| {
                fields
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, value)| *value)
            };
            let number = |key: &str| get(key).and_then(|value| value.parse::<u64>().ok());
            if kind == "supervisor" {
                self.running = true;
                let known = ["entropy", "network-up"].into_iter();
                self.ready = known.filter(|key| number(key).unwrap_or(0) > 0).collect();
            }
            if !valid(name) {
                continue;
            }
            let text = |key: &str| {
                get(key)
                    .filter(|value| *value != "-")
                    .unwrap_or("")
                    .to_owned()
            };
            let exit = get("exit").and_then(|value| match value.split_once(':') {
                Some(("code", n)) => n.parse().ok().map(Exit::Code),
                Some(("signal", n)) => n.parse().ok().map(Exit::Signal),
                _ => (value == "start-failed").then_some(Exit::Refused),
            });
            let run = Run {
                state: text("state"),
                user: text("user"),
                restart: text("restart"),
                needs: words(&text("needs")),
                pid: number("pid").unwrap_or(0) as u32,
                starts: number("starts").unwrap_or(0),
                since: number("since").unwrap_or(0),
                next: number("next").unwrap_or(0),
                exit,
                quick_failures: number("quick-failures").unwrap_or(0),
                reload: get("reload").map(|value| value == "yes"),
                main: number("main").filter(|&pid| pid > 0).map(|pid| pid as u32),
                started: number("started").filter(|&at| at > 0),
                ended: number("ended").filter(|&at| at > 0),
            };
            match self.services.iter_mut().find(|s| s.name == name) {
                Some(service) => service.run = Some(run),
                // It left the table, and goes with the next reload.
                None => self.services.push(Service {
                    name: name.into(),
                    run: Some(run),
                    ..Service::default()
                }),
            }
        }
    }

    pub fn exact(&self, name: &str) -> Option<&Service> {
        self.services.iter().find(|service| service.name == name)
    }

    /// The service that a word names, by Breenix's name or by that of another system. Names are
    /// names: one with a slash is no path.
    pub fn find(&self, word: &str) -> Option<&Service> {
        let name = word.strip_suffix(".service").unwrap_or(word);
        let terminal = |name: &str| self.exact(&format!("getty-{}", name.strip_prefix("getty@")?));
        let group = || SAME.iter().find(|group| group.contains(&name));
        self.exact(name)
            .or_else(|| terminal(name))
            .or_else(|| group()?.iter().find_map(|other| self.exact(other)))
    }

    /// The names that messages of the services carry, each with its service.
    pub fn programs(&self) -> Vec<(String, String)> {
        let names = self
            .services
            .iter()
            .map(|s| (s.name.clone(), s.name.clone()));
        // A shell that runs a service's command has no messages of its own.
        let shells = ["sh", "bash", "psh", ""];
        let programs = self
            .services
            .iter()
            .filter(|s| !shells.contains(&s.program()));
        let programs = programs.map(|s| (s.program().to_owned(), s.name.clone()));
        names.chain(programs).collect()
    }

    /// Whether the service that is needed runs or is done, or the condition holds.
    pub fn holds(&self, need: &str) -> bool {
        let up = |s: &Service| s.active().active == "active";
        self.ready.contains(&need) || self.exact(need).is_some_and(up)
    }

    /// Write which services of a folder of files do not start on their own. Init does it for a
    /// system that runs.
    pub fn enable(&self, name: &str, enabled: bool) -> io::Result<()> {
        let mut names = self.disabled()?;
        if enabled != names.contains(name) {
            return Ok(());
        }
        if enabled {
            names.remove(name);
        } else {
            names.insert(name.into());
        }
        let path = below(&self.root, DISABLED);
        let text: String = names.iter().map(|name| format!("{name}\n")).collect();
        publish(&path, text.as_bytes())
    }
}

/// Ask init, and give its answer. Only for so long, if there is a limit: `None` is no answer yet.
pub fn ask(line: &str, limit: Option<Duration>) -> io::Result<Option<String>> {
    let mut stream = UnixStream::connect(SOCKET).map_err(|e| {
        let why = bu_sys::errno::reason(&e);
        io::Error::other(format!("cannot reach init at {SOCKET}: {why}"))
    })?;
    stream.write_all(format!("{line}\n").as_bytes())?;
    stream.set_read_timeout(limit)?;
    let mut reply = String::new();
    match BufReader::new(stream.take(4096)).read_line(&mut reply) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            return Ok(None)
        }
        read => read?,
    };
    match reply.trim_end().split_once(' ') {
        Some(("ok", text)) => Ok(Some(text.into())),
        Some(("error", text)) => Err(io::Error::other(text.to_owned())),
        _ => Err(io::Error::other(
            "init closed the request without an answer",
        )),
    }
}

/// What a program of systemd's words says on a system whose services are not Breenix's.
pub fn stranger(name: &str) -> String {
    format!("{name}: this one speaks for svc(8), and the services here are not Breenix's")
}

#[cfg(test)]
mod tests;
