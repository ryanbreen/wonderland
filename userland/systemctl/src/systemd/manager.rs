//! The service manager at the other end of a bus, by org.freedesktop.systemd1(5).
use super::{
    fail,
    init::{self, Said},
    Did, Options,
};
use crate::safe;
pub use bu_dbus::Properties;
use bu_dbus::{place, told, Bus, Error, Link, Object, Place, Value, Watch};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};

pub const SYSTEMD: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: Object = Object {
    at: SYSTEMD,
    path: PATH,
    interface: "org.freedesktop.systemd1.Manager",
};
pub const UNIT: &str = "org.freedesktop.systemd1.Unit";
/// How long a manager can take to start anew.
const BACK: Duration = Duration::from_secs(60);

/// Who starts and stops the units.
enum Side {
    Bus(Box<Link>),
    /// Breenix's init, which takes requests on a socket of its own, with what was asked at once for
    /// many units.
    Init(HashMap<String, Said>),
}

pub struct Manager {
    side: Side,
    user: bool,
    /// The manager alone is at the other end, and no bus with other services.
    alone: bool,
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
        if let super::Machine::Far(place) = &o.place.machine {
            return Self::at(place, o.user());
        }
        if o.breenix() {
            return Ok(Self {
                side: Side::Init(HashMap::new()),
                user: false,
                alone: true,
            });
        }
        if !o.user() && !super::booted() {
            bu_sys::eprintln!(
                "System has not been booted with systemd as init system (PID 1). Can't operate."
            );
            return fail("Failed to connect to system scope bus via local transport: Host is down");
        }
        let (alone, bus) = if o.user() {
            Self::own_user()
        } else {
            Self::system()
        };
        match bus {
            Ok(bus) => Ok(Self {
                side: Side::Bus(Box::new(Link::near(bus))),
                user: o.user(),
                alone,
            }),
            Err(e) => {
                let nowhere = o.user()
                    && ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"]
                        .iter()
                        .all(|name| told(name).is_none());
                let why = if nowhere {
                    "$DBUS_SESSION_BUS_ADDRESS and $XDG_RUNTIME_DIR not defined".into()
                } else {
                    safe(&e.to_string())
                };
                fail(format!(
                    "Failed to connect to {} scope bus via local transport: {why}",
                    scope(o.user())
                ))
            }
        }
    }

    /// Root talks to the manager itself, which answers before and after there is a bus.
    fn system() -> (bool, bu_dbus::Result<Bus>) {
        let forced = told("SYSTEMCTL_FORCE_BUS").is_some_and(|v| v == "1");
        if bu_sys::user_ids().1 == 0 && !forced {
            // A socket that somebody else serves says that something is wrong here.
            let own = Bus::alone("/run/systemd/private");
            if let Ok(_) | Err(Error::Stranger(_)) = own {
                return (true, own);
            }
        }
        (false, Bus::system())
    }

    fn own_user() -> (bool, bu_dbus::Result<Bus>) {
        let run = told("XDG_RUNTIME_DIR").and_then(|run| run.into_string().ok());
        let own = run.filter(|run| Path::new(run).is_absolute());
        let own = own.map(|run| Bus::alone(&format!("{run}/systemd/private")));
        match own {
            Some(own @ (Ok(_) | Err(Error::Stranger(_)))) => (true, own),
            _ => (false, Bus::session()),
        }
    }

    /// The manager of another machine, over ssh(1), or that of a container or a capsule.
    fn at(place: &Place, user: bool) -> Did<Self> {
        let way = match place {
            Place::Host(_) => "remote",
            Place::Machine(_) => "machine",
            Place::Capsule(_) => "capsule",
            Place::Here => "local",
        };
        Self::reach(place, user).or_else(|e| {
            fail(format!(
                "Failed to connect to {} scope bus via {way} transport: {}",
                scope(user),
                safe(&e.to_string())
            ))
        })
    }

    fn reach(place: &Place, user: bool) -> bu_dbus::Result<Self> {
        let link = match place {
            Place::Host(host) => Link::far(host, user)?,
            Place::Machine(name) => Link::near(place::inside(name, user)?),
            Place::Capsule(name) => Link::near(place::capsule(name)?),
            Place::Here => Link::near(Bus::system()?),
        };
        Ok(Self {
            side: Side::Bus(Box::new(link)),
            user,
            alone: matches!(place, Place::Capsule(_)),
        })
    }

    /// The containers that systemd-machined(8) knows, each with its manager if that can be asked. Without that service
    /// there are none.
    pub fn containers(o: &Options) -> Vec<(String, bu_dbus::Result<Self>)> {
        let names = o.here() && !o.breenix() && super::booted();
        let names = names.then(|| Bus::system().and_then(|mut bus| place::machines(&mut bus)));
        let names = names.and_then(Result::ok).unwrap_or_default();
        let manager = |name: String| {
            let found = Self::reach(&Place::Machine(name.clone()), o.user());
            (name, found)
        };
        names.into_iter().map(manager).collect()
    }

    /// The manager that the options mean, and with --recursive those of the containers. Each has what comes before the
    /// names of its units.
    pub fn all(o: &Options) -> Did<Vec<(String, Self)>> {
        let mut all = vec![(String::new(), Self::open(o)?)];
        for (name, found) in o.recursive.then(|| Self::containers(o)).unwrap_or_default() {
            match found {
                Ok(manager) => all.push((name + ":", manager)),
                Err(e) => bu_sys::eprintln!("{name} is left out: {}", safe(&e.to_string())),
            }
        }
        Ok(all)
    }

    /// Whether this is Breenix's init.
    pub fn is_init(&self) -> bool {
        matches!(self.side, Side::Init(_))
    }
    pub fn bus(&mut self) -> bu_dbus::Result<&mut Bus> {
        match &mut self.side {
            Side::Bus(link) => Ok(&mut link.bus),
            Side::Init(_) => Err(Error::Says(
                "NotSupported".into(),
                "There is no message bus on this system".into(),
            )),
        }
    }

    /// Asks init for units at once whose properties are wanted next. A command that changes units
    /// has no use for this, for they stay as they are now.
    pub fn look(&mut self, names: &[String]) {
        if let Side::Init(known) = &mut self.side {
            let mut new = names.to_vec();
            new.retain(|name| !known.contains_key(name));
            let found = if new.is_empty() {
                Vec::new()
            } else {
                init::all(&new).unwrap_or_default()
            };
            // What init refuses is asked for again, and has its reason then.
            let pairs = new.into_iter().zip(found);
            known.extend(pairs.filter_map(|(name, said)| Some((name, said.ok()?))));
        }
    }
    /// What init says of a unit or a job.
    pub fn said(&self, path: &str) -> bu_dbus::Result<Said> {
        match &self.side {
            Side::Init(known) if known.contains_key(path) => Ok(known[path].clone()),
            _ => init::of(path),
        }
    }

    /// Has the signals of the manager sent here, and with `units` those about changed units.
    pub fn listen(&mut self, units: bool) -> bu_dbus::Result<()> {
        let of = MANAGER;
        self.bus()?.listen(Watch { of, below: false })?;
        if units {
            let of = Object {
                path: "/org/freedesktop/systemd1/unit",
                interface: bu_dbus::PROPERTIES,
                ..MANAGER
            };
            self.bus()?.listen(Watch { of, below: true })?;
        }
        Ok(())
    }

    /// Lets the manager ask a person who may do this.
    pub fn ask(&mut self, o: &Options) {
        if let Side::Bus(link) = &mut self.side {
            if !o.no_ask {
                link.ask(!o.user());
            }
        }
    }

    pub fn call(&mut self, member: &str, body: Vec<Value>) -> bu_dbus::Result<Vec<Value>> {
        match &mut self.side {
            Side::Bus(link) => link.bus.call(MANAGER, member, body),
            Side::Init(_) => init::call(member, &body),
        }
    }

    /// The one string or path that a method answers.
    pub fn word(&mut self, member: &str, body: Vec<Value>) -> bu_dbus::Result<String> {
        let found = self.call(member, body)?;
        let text = found.first().and_then(Value::text);
        Ok(text.unwrap_or_default().to_owned())
    }

    pub fn property(&mut self, name: &str) -> bu_dbus::Result<Value> {
        if self.is_init() {
            let own = init::own()?.typed();
            return Ok(own.get(name).cloned().unwrap_or_else(|| "".into()));
        }
        self.bus()?.get(MANAGER, name)
    }
    pub fn set(&mut self, name: &str, value: Value) -> bu_dbus::Result<()> {
        self.bus()?.set(MANAGER, name, value)
    }
    pub fn properties(&mut self, path: &str) -> bu_dbus::Result<Properties> {
        if self.is_init() {
            return Ok(self.said(path)?.typed());
        }
        let object = Object {
            at: SYSTEMD,
            path,
            interface: "",
        };
        self.bus()?.all(object).map(Properties)
    }
    /// The properties of the manager itself.
    pub fn own(&mut self) -> bu_dbus::Result<Properties> {
        if self.is_init() {
            return Ok(init::own()?.typed());
        }
        self.bus()?.all(MANAGER).map(Properties)
    }

    /// After the manager was lost, as when it starts anew: waits for the next one, and asks for its
    /// signals. False if there is none after a time.
    pub fn back(&mut self) -> bu_dbus::Result<bool> {
        let deadline = Instant::now() + BACK;
        if !self.bus()?.back(SYSTEMD, deadline)? {
            return Ok(false);
        }
        match self.call("Subscribe", vec![]) {
            // It can know that already.
            Ok(_) | Err(Error::Says(..)) => Ok(true),
            Err(e) => Err(e),
        }
    }
    /// Whether the manager still has a job, by its object.
    pub fn has_job(&mut self, path: &str) -> bu_dbus::Result<bool> {
        let job = Object {
            at: SYSTEMD,
            path,
            interface: "org.freedesktop.systemd1.Job",
        };
        match self.bus()?.get(job, "State") {
            Ok(_) => Ok(true),
            Err(Error::Says(..)) => Ok(false),
            Err(e) => Err(e),
        }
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
        if self.is_init() {
            let own = self.said(path)?.typed();
            return Ok(own.get(property).cloned().unwrap_or_else(|| "".into()));
        }
        let object = Object {
            at: SYSTEMD,
            path,
            interface: UNIT,
        };
        self.bus()?.get(object, property)
    }
    pub fn active(&mut self, name: &str) -> bu_dbus::Result<String> {
        let state = self.ask_unit(name, "ActiveState")?;
        Ok(state.text().unwrap_or_default().to_owned())
    }

    /// The units that the manager has in one of the states, and under one of the patterns.
    pub fn units(&mut self, states: &[String], patterns: &[String]) -> Did<Vec<Row>> {
        let found = if self.is_init() {
            init::units().map(|mut rows| {
                let is =
                    |state: &String, row: &Row| [&row.load, &row.active, &row.sub].contains(&state);
                rows.retain(|row| states.is_empty() || states.iter().any(|state| is(state, row)));
                let fits = |glob: &String, row: &Row| super::matches(glob, &row.name);
                rows.retain(|row| patterns.is_empty() || patterns.iter().any(|p| fits(p, row)));
                rows
            })
        } else {
            let body = vec![Value::strings(states), Value::strings(patterns)];
            self.call("ListUnitsByPatterns", body)
                .map(|found| rows(&found))
        };
        match found {
            Ok(rows) => Ok(rows),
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
            let interactive = self.bus()?.interactive;
            let mut other = if self.user {
                Bus::session()?
            } else {
                Bus::system()?
            };
            other.interactive = interactive;
            *self.bus()? = other;
            self.alone = false;
        }
        self.bus()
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
    let user = if o.user() { " --user" } else { "" };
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
