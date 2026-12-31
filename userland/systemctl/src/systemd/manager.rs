//! The service manager at the other end of a bus, by org.freedesktop.systemd1(5).
use super::{fail, Did, Options};
use crate::safe;
use bu_dbus::{Bus, Error, Object, Value};
use std::{
    io::{IsTerminal, Read},
    os::unix::net::UnixStream,
    path::Path,
    process::{Child, Command, Stdio},
};

pub const SYSTEMD: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: Object = Object {
    at: SYSTEMD,
    path: PATH,
    interface: "org.freedesktop.systemd1.Manager",
};
pub const UNIT: &str = "org.freedesktop.systemd1.Unit";

pub struct Manager {
    pub bus: Bus,
    user: bool,
    /// The manager alone is at the other end, and no bus with other services.
    alone: bool,
    /// What asks a person for the password, and ends with this.
    agent: Option<Child>,
    /// ssh to another machine.
    far: Option<Child>,
}

impl Drop for Manager {
    fn drop(&mut self) {
        // The agent has to put the terminal back, so it gets a signal that it can catch.
        if let Some(agent) = &mut self.agent {
            let _ = bu_sys::signal::kill(agent.id() as i32, 15);
            let _ = agent.wait();
        }
        if let Some(far) = &mut self.far {
            let _ = far.kill();
            let _ = far.wait();
        }
    }
}

/// What a row of ListUnits says of a unit.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub description: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub following: String,
    pub path: String,
    pub job: u64,
    pub job_type: String,
}

impl Row {
    pub fn kind(&self) -> &str {
        self.name.rsplit('.').next().unwrap_or_default()
    }
}

/// The properties of one object.
#[derive(Debug, Default)]
pub struct Properties(pub Vec<(String, Value)>);

impl Properties {
    pub fn get(&self, name: &str) -> Option<&Value> {
        let mut own = self.0.iter().filter(|(known, _)| known == name);
        own.next().map(|(_, value)| value)
    }
    pub fn text(&self, name: &str) -> &str {
        self.get(name).and_then(Value::text).unwrap_or_default()
    }
    /// A number, if it is set. The largest one stands for none.
    pub fn number(&self, name: &str) -> Option<u64> {
        let number = self.get(name).and_then(Value::number);
        number.filter(|&n| n != u64::MAX)
    }
    /// A time, if it is one.
    pub fn time(&self, name: &str) -> Option<u64> {
        self.number(name).filter(|&time| time > 0)
    }
    pub fn words(&self, name: &str) -> Vec<&str> {
        self.get(name).map(Value::words).unwrap_or_default()
    }
    pub fn items(&self, name: &str) -> &[Value] {
        self.get(name).map(Value::items).unwrap_or_default()
    }
    pub fn is(&self, name: &str) -> bool {
        self.get(name).and_then(Value::truth).unwrap_or(false)
    }
}

/// The scope, as messages call it.
fn scope(user: bool) -> &'static str {
    if user {
        "user"
    } else {
        "system"
    }
}

impl Manager {
    /// The manager that the options mean.
    pub fn open(o: &Options) -> Did<Self> {
        if let Some(host) = &o.host {
            return Self::far(o, host);
        }
        if !o.user && !super::booted() {
            bu_sys::eprintln!(
                "System has not been booted with systemd as init system (PID 1). Can't operate."
            );
            return fail("Failed to connect to system scope bus via local transport: Host is down");
        }
        let (alone, bus) = if o.user {
            Self::own_user()
        } else {
            Self::system()
        };
        match bus {
            Ok(bus) => Ok(Self {
                bus,
                user: o.user,
                alone,
                agent: None,
                far: None,
            }),
            Err(e) => {
                let nowhere = o.user
                    && ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"]
                        .iter()
                        .all(|name| std::env::var_os(name).is_none_or(|v| v.is_empty()));
                let why = if nowhere {
                    "$DBUS_SESSION_BUS_ADDRESS and $XDG_RUNTIME_DIR not defined".into()
                } else {
                    safe(&e.to_string())
                };
                fail(format!(
                    "Failed to connect to {} scope bus via local transport: {why}",
                    scope(o.user)
                ))
            }
        }
    }

    /// Root talks to the manager itself, which answers before and after there is a bus.
    fn system() -> (bool, bu_dbus::Result<Bus>) {
        let forced = std::env::var("SYSTEMCTL_FORCE_BUS").is_ok_and(|v| v == "1");
        if bu_sys::user_ids().1 == 0 && !forced {
            if let Ok(bus) = Bus::alone("/run/systemd/private") {
                return (true, Ok(bus));
            }
        }
        (false, Bus::system())
    }

    fn own_user() -> (bool, bu_dbus::Result<Bus>) {
        let run = std::env::var("XDG_RUNTIME_DIR").ok();
        let own = run.filter(|run| Path::new(run).is_absolute());
        let own = own.map(|run| Bus::alone(&format!("{run}/systemd/private")));
        match own {
            Some(Ok(bus)) => (true, Ok(bus)),
            _ => (false, Bus::session()),
        }
    }

    /// The manager of another machine, over ssh(1).
    fn far(o: &Options, host: &str) -> Did<Self> {
        let wrong = |e: &dyn std::fmt::Display| {
            fail(format!(
                "Failed to connect to {} scope bus via remote transport: {}",
                scope(o.user),
                safe(&e.to_string())
            ))
        };
        let (host, container) = host.split_once('/').unwrap_or((host, ""));
        if !container.is_empty() || host.is_empty() || host.starts_with('-') {
            return wrong(&"Invalid argument");
        }
        // USER@[ADDRESS]:PORT, where the brackets are needed only for a port or for colons.
        let (name, port) = match host.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) && !port.is_empty() => {
                (name, Some(port))
            }
            _ => (host, None),
        };
        let name = name.replace(['[', ']'], "");
        let pair = UnixStream::pair().and_then(|(near, end)| Ok((near, end.try_clone()?, end)));
        let (near, input, output) = match pair {
            Ok(pair) => pair,
            Err(e) => return wrong(&bu_sys::errno::reason(&e)),
        };
        let mut ssh = Command::new(std::env::var_os("SYSTEMD_SSH").unwrap_or("ssh".into()));
        ssh.arg("-xT");
        if let Some(port) = port {
            ssh.args(["-p", port]);
        }
        ssh.args(["--", &name, "systemd-stdio-bridge"]);
        if o.user {
            ssh.arg("--user");
        }
        ssh.stdin(Stdio::from(std::os::fd::OwnedFd::from(input)));
        ssh.stdout(Stdio::from(std::os::fd::OwnedFd::from(output)));
        let far = match ssh.spawn() {
            Ok(child) => child,
            Err(e) => return wrong(&bu_sys::errno::reason(&e)),
        };
        // The command holds the other end, and with it this one would never see that ssh is gone.
        drop(ssh);
        match Bus::over(near) {
            Ok(bus) => Ok(Self {
                bus,
                user: o.user,
                alone: false,
                agent: None,
                far: Some(far),
            }),
            Err(e) => {
                let mut far = far;
                let _ = far.kill();
                let _ = far.wait();
                wrong(&e)
            }
        }
    }

    /// Lets the manager ask a person who may do this, as polkit(8) has it. On a terminal, an agent
    /// asks for the password there.
    pub fn ask(&mut self, o: &Options) {
        if o.no_ask {
            return;
        }
        self.bus.interactive = true;
        let near = o.host.is_none() && !o.user && bu_sys::user_ids().1 != 0;
        let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        if self.agent.is_some() || !near || !terminal {
            return;
        }
        let agent = Command::new("/usr/bin/pkttyagent")
            .args(["--notify-fd", "1", "--fallback", "--process"])
            .arg(std::process::id().to_string())
            .stdout(Stdio::piped())
            .spawn();
        if let Ok(mut agent) = agent {
            // It closes the pipe when it is ready to ask, or when it cannot.
            if let Some(mut pipe) = agent.stdout.take() {
                let _ = pipe.read(&mut [0]);
            }
            self.agent = Some(agent);
        }
    }

    pub fn call(&mut self, member: &str, body: Vec<Value>) -> bu_dbus::Result<Vec<Value>> {
        self.bus.call(MANAGER, member, body)
    }

    /// The one string or path that a method answers.
    pub fn word(&mut self, member: &str, body: Vec<Value>) -> bu_dbus::Result<String> {
        let found = self.call(member, body)?;
        let text = found.first().and_then(Value::text);
        Ok(text.unwrap_or_default().to_owned())
    }

    pub fn property(&mut self, name: &str) -> bu_dbus::Result<Value> {
        self.bus.get(MANAGER, name)
    }
    pub fn set(&mut self, name: &str, value: Value) -> bu_dbus::Result<()> {
        self.bus.set(MANAGER, name, value)
    }
    pub fn properties(&mut self, path: &str) -> bu_dbus::Result<Properties> {
        let object = Object {
            at: SYSTEMD,
            path,
            interface: "",
        };
        self.bus.all(object).map(Properties)
    }
    /// The properties of the manager itself.
    pub fn own(&mut self) -> bu_dbus::Result<Properties> {
        self.bus.all(MANAGER).map(Properties)
    }

    /// The object of a unit. A unit that is not loaded is loaded for this.
    pub fn unit(&mut self, name: &str) -> bu_dbus::Result<String> {
        self.word("LoadUnit", vec![name.into()])
    }
    pub fn unit_properties(&mut self, name: &str) -> bu_dbus::Result<Properties> {
        let path = self.unit(name)?;
        self.properties(&path)
    }
    /// One property that all units have.
    pub fn ask_unit(&mut self, name: &str, property: &str) -> bu_dbus::Result<Value> {
        let path = self.unit(name)?;
        self.get(&path, property)
    }
    pub fn get(&mut self, path: &str, property: &str) -> bu_dbus::Result<Value> {
        let object = Object {
            at: SYSTEMD,
            path,
            interface: UNIT,
        };
        self.bus.get(object, property)
    }
    pub fn active(&mut self, name: &str) -> bu_dbus::Result<String> {
        let state = self.ask_unit(name, "ActiveState")?;
        Ok(state.text().unwrap_or_default().to_owned())
    }

    /// The units that the manager has in one of the states, and under one of the patterns.
    pub fn units(&mut self, states: &[String], patterns: &[String]) -> Did<Vec<Row>> {
        let body = vec![Value::strings(states), Value::strings(patterns)];
        match self.call("ListUnitsByPatterns", body) {
            Ok(found) => Ok(rows(&found)),
            Err(e) => fail(format!("Failed to list units: {}", safe(&e.to_string()))),
        }
    }

    /// The names that words mean: first those of single units, and then those that patterns find
    /// among the loaded ones, each once.
    pub fn names(&mut self, o: &Options, words: &[&str], kind: &str) -> Did<Vec<String>> {
        let (globs, plain): (Vec<&str>, Vec<&str>) =
            words.iter().partition(|word| super::is_glob(word));
        let mut names = Vec::new();
        for word in plain {
            if word.is_empty() {
                bu_sys::eprintln!("Failed to mangle name: Invalid argument");
                return fail("Failed to expand names: Invalid argument");
            }
            let name = super::meant(o, word, kind);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if !globs.is_empty() {
            let globs: Vec<_> = globs.iter().map(|&glob| glob.to_owned()).collect();
            let mut found = self.units(&o.states, &globs)?;
            found.retain(|row| super::lists::shown(o, row));
            found.sort_by(super::lists::order);
            for row in found {
                if !names.contains(&row.name) {
                    names.push(row.name);
                }
            }
        }
        Ok(names)
    }

    /// The names of units with those that they need, or that need them, as --with-dependencies has.
    pub fn with_dependencies(&mut self, o: &Options, names: Vec<String>) -> Did<Vec<String>> {
        if !o.with_dependencies {
            return Ok(names);
        }
        let mut all = Vec::new();
        for name in names {
            let found = super::tree::needed(self, o, &name)?;
            for name in std::iter::once(name).chain(found) {
                if !all.contains(&name) {
                    all.push(name);
                }
            }
        }
        Ok(all)
    }

    /// The unit that a process belongs to, by its object.
    pub fn of_process(&mut self, pid: u32) -> bu_dbus::Result<String> {
        self.word("GetUnitByPID", vec![pid.into()])
    }

    /// Keeps a unit in the manager's memory. Without a bus the manager does not know for whom.
    pub fn hold(&mut self, name: &str, wanted: bool) -> bu_dbus::Result<()> {
        if self.alone {
            return Ok(());
        }
        let member = if wanted { "RefUnit" } else { "UnrefUnit" };
        self.call(member, vec![name.into()]).map(|_| ())
    }

    /// A connection to the bus with the other services of the system.
    pub fn others(&mut self) -> bu_dbus::Result<&mut Bus> {
        if self.alone {
            let interactive = self.bus.interactive;
            self.bus = if self.user {
                Bus::session()?
            } else {
                Bus::system()?
            };
            self.bus.interactive = interactive;
            self.alone = false;
        }
        Ok(&mut self.bus)
    }

    /// Tells a unit's reader that its files are newer than what the manager knows.
    pub fn warn_changed(&mut self, o: &Options, name: &str) {
        if o.no_warn || o.quiet {
            return;
        }
        let changed = self.ask_unit(name, "NeedDaemonReload");
        if changed.is_ok_and(|value| value.truth() == Some(true)) {
            changed_on_disk(o, name);
        }
    }

    /// Tells which running units can start again what was just stopped.
    pub fn warn_triggers(&mut self, o: &Options, name: &str, doing: &str) {
        if o.no_warn || o.quiet {
            return;
        }
        let Ok(triggers) = self.ask_unit(name, "TriggeredBy") else {
            return;
        };
        let triggers = triggers.words().into_iter().map(str::to_owned);
        let mut active = triggers.collect::<Vec<_>>();
        active.retain(|name| {
            self.active(name)
                .is_ok_and(|state| ["active", "reloading"].contains(&&*state))
        });
        if !active.is_empty() {
            bu_sys::eprintln!(
                "{doing} '{}', but its triggering units are still active:\n{}",
                safe(name),
                safe(&active.join(", "))
            );
        }
    }
}

pub fn changed_on_disk(o: &Options, name: &str) {
    let user = if o.user { " --user" } else { "" };
    bu_sys::eprintln!(
        "Warning: The unit file, source configuration file or drop-ins of {} changed on disk. Run 'systemctl{user} daemon-reload' to reload units.",
        safe(name)
    );
}

fn rows(found: &[Value]) -> Vec<Row> {
    let rows = found.first().map(Value::items).unwrap_or_default();
    let row = |row: &Value| {
        let part = |n: usize| row.items().get(n);
        let text = |n: usize| part(n).and_then(Value::text).unwrap_or_default().to_owned();
        Row {
            name: text(0),
            description: text(1),
            load: text(2),
            active: text(3),
            sub: text(4),
            following: text(5),
            path: text(6),
            job: part(7).and_then(Value::number).unwrap_or(0),
            job_type: text(8),
        }
    };
    rows.iter().map(row).collect()
}

/// Prints why the manager did not do a thing.
pub fn refused<T>(what: impl std::fmt::Display, e: &Error) -> Did<T> {
    fail(format!("{what}: {}", safe(&e.to_string())))
}
