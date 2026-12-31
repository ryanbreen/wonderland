//! timedatectl(1) over the clock, the time zone, and the time client of Breenix.
#![forbid(unsafe_code)]
mod client;
mod systemd;
use bu_opt::{Arg, Spec};
use bu_service::{below, publish, safe, Program, System};
use bu_sys::klog::{adjtimex, Timex};
use bu_time::{Timestamp, Zone};
use client::Client;
use std::{
    ffi::OsString,
    fs,
    io::{self, ErrorKind, IsTerminal, Read, Write},
    os::fd::AsFd,
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
Usage: timedatectl [OPTION]... [COMMAND]
Show and set the clock, the time zone, and network time.

  status                the clock and its settings, as without a command
  show                  the same as properties for scripts
  set-time TIME         set the clock, as to \"2026-12-30 18:17:16\"
  set-timezone ZONE     set the time zone of the system
  list-timezones        the time zones that are installed
  set-ntp BOOL          turn network time on or off

  timesync-status       what the client of network time does
  show-timesync         the same as properties for scripts
  ntp-servers INTERFACE SERVER...  set the time servers
  revert INTERFACE      take the time servers that DHCP tells of

  -p, --property=NAME   show only these properties, and -P NAME only the value
      --value           no names before the values
  -a, --all             also empty properties
      --monitor         timesync-status goes on, and shows each change
      --no-pager        no pager
      --no-ask-password  nothing here asks for one
  -h, --help
      --version
";

const PROGRAM: Program = Program {
    name: "timedatectl",
    version: env!("CARGO_PKG_VERSION"),
    help: HELP,
    options: &[
        Spec::new("property", Some('p'), Arg::Required),
        Spec::short_value("P", 'P'),
        Spec::new("value", None, Arg::Flag),
        Spec::new("all", Some('a'), Arg::Flag),
        Spec::new("monitor", None, Arg::Flag),
        Spec::new("no-pager", None, Arg::Flag),
        Spec::new("no-ask-password", None, Arg::Flag),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", None, Arg::Flag),
    ],
    foreign: &[(Spec::new("adjust-system-clock", None, Arg::Flag), HARDWARE)],
    refused: &[],
    verbs: &[
        ("status", 0, 0),
        ("show", 0, 0),
        ("set-time", 1, 1),
        ("set-timezone", 1, 1),
        ("list-timezones", 0, 0),
        ("set-local-rtc", 1, 1),
        ("set-ntp", 1, 1),
        ("timesync-status", 0, 0),
        ("show-timesync", 0, 0),
        ("ntp-servers", 2, usize::MAX),
        ("revert", 1, 1),
    ],
};
const HARDWARE: &str = "Breenix keeps the hardware clock in UTC";

const ZONES: &str = "/usr/share/zoneinfo";
const LOCALTIME: &str = "/etc/localtime";
/// The value of TZ that sessions get where there is no zone file.
const RULE: &str = "/etc/desktop-zone";
/// Whether the time client works: `off`, or anything else and no file for on.
const NETWORK: &str = "/etc/breenix/network-time";
const NTP: &str = "ntp";
const SECOND: i64 = 1_000_000;
const LOCAL: &str = "
Warning: The hardware clock has local time and not UTC. Nothing sets it when the
         time zone or daylight saving time changes, so the time can be wrong
         after the next start. 'timedatectl set-local-rtc 0' puts UTC into it.
";

/// The time zone of the system, whatever TZ says, with its name if it has one.
fn zone() -> (Option<String>, Zone) {
    if let Some(zone) = fs::read(LOCALTIME)
        .ok()
        .and_then(|bytes| Zone::tzif(&bytes).ok())
    {
        let target = fs::read_link(LOCALTIME).unwrap_or_default();
        let target = target.to_string_lossy();
        return (
            target
                .split_once("/zoneinfo/")
                .map(|(_, name)| name.to_owned()),
            zone,
        );
    }
    let rule = fs::read_to_string(RULE).unwrap_or_default();
    let rule = match rule.trim() {
        "" => "UTC",
        rule => rule,
    };
    (
        Some(rule.into()),
        Zone::load(Some(rule)).unwrap_or_else(|_| Zone::utc()),
    )
}

/// The state of the clock and of what sets it.
struct State {
    zone: Zone,
    name: Option<String>,
    now: u64,
    hardware: Option<u64>,
    synchronized: bool,
    /// Whether network time is on, if the system has the time client.
    network: Option<bool>,
    /// The hardware clock has local time and not UTC.
    local: bool,
}

/// The setting for network time. Whether the client runs at the moment is another question: with network time off it
/// ends by itself, and with it on it is between two runs now and then.
fn network(system: &System) -> Option<bool> {
    let client = system.exact(NTP)?;
    Some(client.enabled && is_on(Path::new(NETWORK)))
}

/// Whether the setting is on, which it is if there is none.
fn is_on(setting: &Path) -> bool {
    let text = fs::read_to_string(setting).unwrap_or_default();
    let mut lines = text.lines().map(str::trim);
    lines.find(|line| !line.is_empty() && !line.starts_with('#')) != Some("off")
}

impl State {
    fn read(system: &System) -> Self {
        let (name, zone) = zone();
        let mut clock = Timex::default();
        let told = adjtimex(&mut clock).is_ok();
        let hardware = fs::read_to_string("/sys/class/rtc/rtc0/since_epoch").ok();
        Self {
            zone,
            name,
            now: bu_service::now(),
            hardware: hardware
                .and_then(|text| text.trim().parse::<u64>().ok())
                .map(|seconds| seconds * 1000),
            synchronized: told && clock.status & Timex::UNSYNCHRONIZED == 0,
            network: network(system),
            local: false,
        }
    }

    fn format(&self, zone: &Zone, ms: u64, format: &str) -> String {
        let at = Timestamp::new((ms / 1000) as i64, 0);
        at.and_then(|at| zone.format(at, format))
            .unwrap_or_default()
    }

    fn status(&self) -> String {
        let day = "%a %Y-%m-%d %H:%M:%S";
        let utc = Zone::utc();
        let named = self.name.as_deref().unwrap_or("n/a");
        let service = match self.network {
            Some(true) => "active",
            Some(false) => "inactive",
            None => "n/a",
        };
        let rows = [
            (
                "Local time",
                self.format(&self.zone, self.now, &format!("{day} %Z")),
            ),
            (
                "Universal time",
                self.format(&utc, self.now, &format!("{day} UTC")),
            ),
            (
                "RTC time",
                self.hardware
                    .map_or("n/a".into(), |ms| self.format(&utc, ms, day)),
            ),
            (
                "Time zone",
                format!(
                    "{} ({})",
                    safe(named),
                    self.format(&self.zone, self.now, "%Z, %z")
                ),
            ),
            ("System clock synchronized", yes(self.synchronized).into()),
            ("NTP service", service.into()),
            ("RTC in local TZ", yes(self.local).into()),
        ];
        let mut text: String = rows
            .iter()
            .map(|(label, value)| format!("{label:>25}: {value}\n"))
            .collect();
        if self.local {
            text += LOCAL;
        }
        text
    }

    /// The properties, with their times in a zone.
    fn properties(&self, zone: &Zone) -> Vec<(&'static str, String)> {
        let time = |ms| bu_service::stamp(ms, zone);
        vec![
            (
                "Timezone",
                self.name.as_deref().map(safe).unwrap_or_default(),
            ),
            ("LocalRTC", yes(self.local).into()),
            ("CanNTP", yes(self.network.is_some()).into()),
            ("NTP", yes(self.network == Some(true)).into()),
            ("NTPSynchronized", yes(self.synchronized).into()),
            ("TimeUSec", time(self.now)),
            ("RTCTimeUSec", self.hardware.map(time).unwrap_or_default()),
        ]
    }
}

fn yes(is: bool) -> &'static str {
    if is {
        "yes"
    } else {
        "no"
    }
}

/// The names of the zones below a folder, in their order.
fn zones(folder: &Path, before: &str, found: &mut Vec<String>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = format!("{before}{}", entry.file_name().to_string_lossy());
        let path = entry.path();
        // Copies of all the others, two that are no place's time, and hidden files.
        let other = ["posix", "right", "localtime", "posixrules", "Factory"].contains(&&*name);
        if other || !named(&name) {
            continue;
        }
        if path.is_dir() {
            zones(&path, &format!("{name}/"), found);
        } else if compiled(&path) {
            found.push(name);
        }
    }
    if before.is_empty() {
        found.sort();
    }
}

fn compiled(path: &Path) -> bool {
    let mut magic = [0; 4];
    path.is_file()
        && fs::File::open(path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok()
        && &magic == b"TZif"
}

/// Whether it can be the name of a zone, which stays inside the folder of zones.
fn named(name: &str) -> bool {
    let good = |b: u8| b.is_ascii_alphanumeric() || b"_-+/.".contains(&b);
    name.len() <= 128
        && !name.starts_with('-')
        && name.bytes().all(good)
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.'))
}

/// Point the system at a zone. The link takes the place of the old one at once.
fn set_zone(root: &Path, name: &str) -> io::Result<()> {
    let bad = || {
        io::Error::other(format!(
            "Invalid or not installed time zone '{}'",
            safe(name)
        ))
    };
    if !named(name) || !compiled(&below(root, ZONES).join(name)) {
        return Err(bad());
    }
    let link = below(root, LOCALTIME);
    let staged = link.with_file_name(format!(".localtime.{}", std::process::id()));
    match fs::remove_file(&staged) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::os::unix::fs::symlink(Path::new(ZONES).join(name), &staged)?;
    fs::rename(&staged, link).inspect_err(|_| {
        let _ = fs::remove_file(&staged);
    })
}

fn truth(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "1" | "yes" | "y" | "true" | "t" | "on" => Some(true),
        "0" | "no" | "n" | "false" | "f" | "off" => Some(false),
        _ => None,
    }
}

/// Turn the time client on or off, now and for later starts. What init refuses leaves the setting as it was. Where a
/// later request came instead, the setting is what that one made of it.
fn set_network(
    setting: &Path,
    enabled: bool,
    on: bool,
    ask: &dyn Fn(&str) -> io::Result<Option<String>>,
) -> io::Result<()> {
    let old = match fs::read(setting) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    publish(setting, if on { b"on\n" } else { b"off\n" })?;
    let words: &[&str] = match (on, enabled) {
        (true, true) => &["restart ntp"],
        (true, false) => &["enable ntp", "restart ntp"],
        (false, _) => &["stop ntp"],
    };
    let Err(e) = words.iter().try_for_each(|line| ask(line).map(drop)) else {
        return Ok(());
    };
    if e.to_string().ends_with(bu_service::OVERTAKEN) {
        let now = if is_on(setting) { "on" } else { "off" };
        return Err(io::Error::other(format!(
            "a later request for the service ntp came instead, and network time is set to {now}"
        )));
    }
    let _ = match &old {
        Some(text) => publish(setting, text),
        None => fs::remove_file(setting),
    };
    Err(e)
}

fn set_time(at: i64) -> io::Result<()> {
    let time = bu_sys::Timespec {
        tv_sec: at.div_euclid(SECOND),
        tv_nsec: at.rem_euclid(SECOND) * 1000,
    };
    bu_sys::set_clock_time(0, &time)?;
    // The next start of the system takes its time from the hardware clock.
    match (
        fs::File::open("/dev/rtc0"),
        hwclock::moment::fields(&Zone::utc(), time.tv_sec),
    ) {
        (Err(e), _) if e.kind() == ErrorKind::NotFound => {}
        (Ok(device), Some(fields)) => bu_sys::klog::rtc_set(device.as_fd(), &fields)
            .map_err(|e| io::Error::other(format!("the hardware clock keeps its time: {e}")))?,
        (Err(e), _) => return Err(e),
        (_, None) => return Err(ErrorKind::InvalidInput.into()),
    }
    Ok(())
}

/// Show what the time client does, and each change of it.
fn monitor() -> io::Result<()> {
    let mut client = Client::read();
    loop {
        // Each state takes the place of the one before.
        let clear = if io::stdout().is_terminal() {
            "\x1b[H\x1b[2J"
        } else {
            ""
        };
        let mut out = bu_sys::stdout();
        write!(out, "{clear}{}", client.status())?;
        out.flush()?;
        drop(out);
        client.change();
    }
}

/// The message of a command that could not do its work.
fn failed(what: &str, e: &io::Error) -> ExitCode {
    let why = match e.kind() {
        ErrorKind::PermissionDenied => "Access denied: only root can set it".into(),
        _ => safe(&bu_sys::errno::reason(e).to_string()),
    };
    bu_sys::eprintln!("Failed to set {what}: {why}");
    ExitCode::FAILURE
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    if cfg!(target_os = "linux") && !bu_service::here() {
        return systemd::main(&args);
    }
    let line = match PROGRAM.read(&args) {
        Ok(line) => line,
        Err(status) => return status,
    };
    let word = line.words.first().map_or("", String::as_str);
    let wrong = |text: String| {
        bu_sys::eprintln!("{text}");
        ExitCode::FAILURE
    };
    let bad = |what: &str| {
        wrong(format!(
            "Failed to parse {what} '{}': Invalid argument",
            safe(word)
        ))
    };
    // What is wrong with a value is so on every system.
    let time = bu_service::when::parse(word, &zone().1, bu_service::now() as i64 * 1000);
    let on = truth(word);
    match line.verb {
        "set-time" if time.is_none() => return bad("time specification"),
        "set-ntp" if on.is_none() => return bad("NTP setting"),
        "set-local-rtc" if on.is_none() => return bad("local RTC setting"),
        _ => {}
    }
    if !bu_service::here() {
        return wrong(bu_service::stranger(PROGRAM.name));
    }
    let system = match System::read(Path::new("/")) {
        Ok(system) => system,
        Err(e) => return bu_sys::finish(PROGRAM.name, Err(e)),
    };
    let set = |what: &str, result: io::Result<()>| match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => failed(what, &e),
    };
    let has = |name| line.options.iter().any(|(option, _)| *option == name);
    let text = match line.verb {
        "status" => State::read(&system).status(),
        "show" | "show-timesync" => {
            let all = match line.verb {
                "show" => {
                    let state = State::read(&system);
                    state.properties(&state.zone)
                }
                _ => Client::read().properties(),
            };
            let asked = line
                .options
                .iter()
                .filter(|(option, _)| ["property", "P"].contains(option));
            let asked: Vec<_> = asked
                .map(|(_, value)| value.to_string_lossy().into_owned())
                .collect();
            let asked: Vec<&str> = asked.iter().flat_map(|names| names.split(',')).collect();
            let shown = all.into_iter().filter(|(name, value)| match &asked[..] {
                [] => has("all") || !value.is_empty(),
                names => names.contains(name),
            });
            let bare = has("value") || has("P");
            shown
                .map(|(name, value)| {
                    if bare {
                        value + "\n"
                    } else {
                        format!("{name}={value}\n")
                    }
                })
                .collect()
        }
        "timesync-status" if has("monitor") => return bu_sys::finish(PROGRAM.name, monitor()),
        "timesync-status" => Client::read().status(),
        "ntp-servers" | "revert" => {
            let made =
                client::set_servers(word, &line.words[1..]).and_then(|()| match network(&system) {
                    Some(true) => bu_service::ask("restart ntp", None).map(drop),
                    _ => Ok(()),
                });
            return set("NTP servers", made);
        }
        "list-timezones" => {
            let mut found = Vec::new();
            zones(Path::new(ZONES), "", &mut found);
            found.iter().map(|name| format!("{name}\n")).collect()
        }
        "set-timezone" => return set("time zone", set_zone(Path::new("/"), word)),
        "set-ntp" => {
            let client = system.exact(NTP);
            let client = client.ok_or_else(|| io::Error::other("NTP not supported"));
            let ask = |line: &str| bu_service::ask(line, None);
            let made = client.and_then(|client| {
                set_network(Path::new(NETWORK), client.enabled, on == Some(true), &ask)
            });
            return set("ntp", made);
        }
        "set-local-rtc" if on == Some(false) => return ExitCode::SUCCESS,
        "set-local-rtc" => return wrong(format!("Failed to set local RTC: {HARDWARE}")),
        _ => {
            if network(&system) == Some(true) {
                return wrong(
                    "Failed to set time: Automatic time synchronization is enabled".into(),
                );
            }
            return set("time", set_time(time.unwrap_or_default()));
        }
    };
    let pager = !has("no-pager");
    bu_sys::finish(
        PROGRAM.name,
        bu_page::show(pager, |out| out.write_all(text.as_bytes())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_option() {
        assert_eq!(
            bu_opt::unlisted(PROGRAM.options, HELP),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_overtaken_request_for_network_time_is_no_success_and_changes_nothing_back() {
        let setting = std::env::temp_dir().join(format!("network-time-{}", std::process::id()));
        fs::write(&setting, "on\n").unwrap();
        let error = |text: &str| Err(io::Error::other(text.to_owned()));
        let now = || fs::read_to_string(&setting).unwrap();
        // What init refuses leaves the setting as it was.
        let made = set_network(&setting, true, false, &|_| error("busy"));
        assert_eq!(
            (made.unwrap_err().to_string(), now()),
            ("busy".into(), "on\n".into())
        );
        // Somebody turns it on while this one turns it off.
        let later = |line: &str| {
            assert_eq!(line, "stop ntp");
            fs::write(&setting, "on\n").unwrap();
            error(&format!("ntp did not stop: {}", bu_service::OVERTAKEN))
        };
        let made = set_network(&setting, true, false, &later).unwrap_err();
        assert!(
            made.to_string().ends_with("network time is set to on"),
            "{made}"
        );
        assert_eq!(now(), "on\n");
        // A restart by somebody else leaves the setting to this one.
        let later = |_: &str| error(bu_service::OVERTAKEN);
        let made = set_network(&setting, true, false, &later).unwrap_err();
        assert!(
            made.to_string().ends_with("network time is set to off"),
            "{made}"
        );
        assert_eq!(now(), "off\n");
        set_network(&setting, false, true, &|_| Ok(None)).unwrap();
        assert_eq!(now(), "on\n");
        fs::remove_file(setting).unwrap();
    }

    #[test]
    fn a_zone_is_a_file_of_the_folder_of_zones() {
        let root = std::env::temp_dir().join(format!("timedatectl-{}", std::process::id()));
        let folder = below(&root, ZONES);
        for path in ["Europe", "posix"] {
            fs::create_dir_all(folder.join(path)).unwrap();
        }
        fs::create_dir_all(root.join("etc")).unwrap();
        for zone in ["UTC", "Europe/Paris", "posix/UTC", "Factory", "../outside"] {
            fs::write(folder.join(zone), "TZif2").unwrap();
        }
        fs::write(folder.join("zone.tab"), "FR").unwrap();
        let mut found = Vec::new();
        zones(&folder, "", &mut found);
        assert_eq!(found, ["Europe/Paris", "UTC"]);
        for bad in [
            "zone.tab",
            "../outside",
            "Europe",
            "Mars/Base",
            "",
            "/etc/passwd",
            "Europe//Paris",
        ] {
            assert!(set_zone(&root, bad).is_err(), "{bad}");
        }
        for good in ["UTC", "Europe/Paris"] {
            set_zone(&root, good).unwrap();
            let link = fs::read_link(root.join("etc/localtime")).unwrap();
            assert_eq!(link, Path::new(ZONES).join(good));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
