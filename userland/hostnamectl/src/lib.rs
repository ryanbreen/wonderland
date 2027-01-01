//! hostnamectl(1): the name of the machine, and what runs on it.
#![forbid(unsafe_code)]
mod systemd;
use bu_json::Json;
use bu_opt::{Arg, Spec};
use bu_service::{change_settings, rewrite, safe, settings, Program, Release};
use std::{
    ffi::OsString,
    fs,
    io::{self, ErrorKind, IsTerminal, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
Usage: hostnamectl [OPTION]... [COMMAND]
Show and set the name of the machine, and what it is.

  status               all of it, as without a command
  hostname [NAME]      show the name, or set all three names; also set-hostname NAME
  icon-name [NAME]     the icon that stands for the machine
  chassis [TYPE]       desktop, laptop, convertible, server, tablet, handset, watch,
                       embedded, vm, or container
  deployment [NAME]    what it is for, as production or development
  location [TEXT]      where it is

      --static         only the name of /etc/hostname, which lasts
      --transient      only the name that the kernel has until the next start
      --pretty         only the name for people, which can have any letters
      --json=FORM      JSON: short, pretty, or off
  -j                   --json=pretty on a terminal, else --json=short
      --no-ask-password  nothing here asks for one
  -h, --help
      --version
";

const PROGRAM: Program = Program {
    name: "hostnamectl",
    version: env!("CARGO_PKG_VERSION"),
    help: HELP,
    options: &[
        Spec::new("static", None, Arg::Flag),
        Spec::new("transient", None, Arg::Flag),
        Spec::new("pretty", None, Arg::Flag),
        Spec::new("json", None, Arg::Required),
        Spec::short_only("j", 'j'),
        Spec::new("no-ask-password", None, Arg::Flag),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", None, Arg::Flag),
    ],
    foreign: &[],
    refused: &[],
    verbs: VERBS,
};
const VERBS: &[(&str, usize, usize)] = &[
    ("status", 0, 0),
    ("hostname", 0, 1),
    ("set-hostname", 1, 1),
    ("icon-name", 0, 1),
    ("set-icon-name", 1, 1),
    ("chassis", 0, 1),
    ("set-chassis", 1, 1),
    ("deployment", 0, 1),
    ("set-deployment", 1, 1),
    ("location", 0, 1),
    ("set-location", 1, 1),
];

const FILE: &str = "/etc/hostname";
/// machine-info(5): what else is known of the machine.
const INFO: &str = "/etc/machine-info";
/// The names of the settings of that file, for the last five of `NAMES`.
const KEYS: [&str; 5] = [
    "PRETTY_HOSTNAME",
    "ICON_NAME",
    "CHASSIS",
    "DEPLOYMENT",
    "LOCATION",
];
const CHASSIS: [&str; 10] = [
    "desktop",
    "laptop",
    "convertible",
    "server",
    "tablet",
    "handset",
    "watch",
    "embedded",
    "vm",
    "container",
];

/// What can be set, with its name in messages and the last part of its method.
const NAMES: [(&str, &str); 7] = [
    ("static hostname", "StaticHostname"),
    ("transient hostname", "Hostname"),
    ("pretty hostname", "PrettyHostname"),
    ("icon", "IconName"),
    ("chassis", "Chassis"),
    ("deployment", "Deployment"),
    ("location", "Location"),
];

/// What the firmware says of the hardware, in /sys/class/dmi/id. What it does not say, and what
/// only root may read, is empty.
#[derive(Default)]
struct Hardware {
    vendor: String,
    model: String,
    serial: String,
    firmware: String,
    firmware_vendor: String,
    /// The day the firmware was made, in microseconds since 1970
    made: Option<u64>,
    /// One of `CHASSIS`
    chassis: &'static str,
}

impl Hardware {
    fn read() -> Self {
        let text = |name: &str| {
            let text = fs::read_to_string(Path::new("/sys/class/dmi/id").join(name));
            text.unwrap_or_default().trim().to_owned()
        };
        Self {
            vendor: text("sys_vendor"),
            model: text("product_name"),
            serial: text("product_serial"),
            firmware: text("bios_version"),
            firmware_vendor: text("bios_vendor"),
            made: day(&text("bios_date")),
            chassis: kind(&text("chassis_type")),
        }
    }
}

/// The kind of machine for the firmware's number of a chassis, which Debian's hostnamectl named
/// for each number. For 23, a chassis in a rack, it asks for the use of the power as well, and
/// a server there says so.
fn kind(number: &str) -> &'static str {
    match number.parse() {
        Ok(3 | 4 | 6 | 7 | 13 | 35 | 36) => "desktop",
        Ok(8 | 9 | 10 | 14) => "laptop",
        Ok(11) => "handset",
        Ok(17 | 23 | 28 | 29) => "server",
        Ok(30) => "tablet",
        Ok(31 | 32) => "convertible",
        Ok(33 | 34) => "embedded",
        _ => "",
    }
}

/// The start of a day that the firmware writes as MONTH/DAY/YEAR.
fn day(text: &str) -> Option<u64> {
    let parts: Option<Vec<i64>> = text.split('/').map(|part| part.parse().ok()).collect();
    let [month @ 1..=12, day @ 1..=31, year @ 1970..=9999] = *parts? else {
        return None;
    };
    // Years that begin in March have the odd day at their end.
    let (year, month) = if month < 3 { (year - 1, month + 9) } else { (year, month - 3) };
    let leaps = year / 4 - year / 100 + year / 400;
    let days = year * 365 + leaps + (month * 153 + 2) / 5 + day - 1 - 719_468;
    u64::try_from(days).ok().map(|days| days * 86_400_000_000)
}

#[test]
fn the_day_of_the_firmware() {
    assert_eq!(day("01/01/1970"), Some(0));
    assert_eq!(day("02/29/2024"), Some(1_709_164_800_000_000));
    assert_eq!(day("03/01/2024"), Some(1_709_251_200_000_000));
    assert_eq!(["", "0", "13/01/2024", "2024-01-01", "01/01/24"].map(day), [None; 5]);
}

struct Machine {
    /// The name in the file, which each start gives to the kernel.
    fixed: String,
    now: String,
    info: Release,
    /// The number of this installation, from machine-id(5)
    id: String,
    boot: String,
    hardware: Hardware,
    kernel: [String; 3],
    architecture: String,
    release: Release,
}

impl Machine {
    /// The name in the file, without the comments around it.
    fn fixed() -> String {
        let file = fs::read_to_string(FILE).unwrap_or_default();
        let mut lines = file.lines().map(str::trim);
        let name = lines.find(|line| !line.is_empty() && !line.starts_with('#'));
        name.unwrap_or_default().into()
    }

    fn read() -> io::Result<Self> {
        // A number of 32 hexadecimal digits, which the kernel divides by hyphens.
        let number = |path: &str| {
            let text = fs::read_to_string(path).unwrap_or_default();
            text.trim().replace('-', "")
        };
        let fields = bu_sys::system_fields()?.map(|field| field.to_string_lossy().into_owned());
        let [system, now, version, build, machine, _] = fields;
        Ok(Self {
            fixed: Self::fixed(),
            now,
            info: settings(Path::new(INFO))?,
            id: number("/etc/machine-id"),
            boot: number("/proc/sys/kernel/random/boot_id"),
            hardware: Hardware::read(),
            kernel: [system, version, build],
            architecture: match &*machine {
                "aarch64" => "arm64".into(),
                "x86_64" => "x86-64".into(),
                _ => machine,
            },
            release: Release::read(),
        })
    }

    /// The setting `key`, or what the firmware says of the chassis if nobody set that.
    fn setting(&self, key: &str) -> &str {
        match self.info.get(key) {
            "" if key == "CHASSIS" => self.hardware.chassis,
            value => value,
        }
    }

    fn status(&self) -> String {
        let [system, version, _] = &self.kernel;
        let today = bu_service::now() * 1000;
        let made = self.hardware.made;
        let [people, icon, chassis, deployment, location] =
            KEYS.map(|key| self.setting(key).to_owned());
        let rows = [
            (
                "Static hostname",
                if self.fixed.is_empty() {
                    "(unset)"
                } else {
                    &self.fixed
                }
                .into(),
            ),
            (
                "Pretty hostname",
                if people == self.fixed {
                    String::new()
                } else {
                    people
                },
            ),
            (
                "Transient hostname",
                if self.now == self.fixed {
                    String::new()
                } else {
                    self.now.clone()
                },
            ),
            ("Icon name", icon),
            ("Chassis", format!("{chassis}{}", sign(&chassis))),
            ("Deployment", deployment),
            ("Location", location),
            ("Machine ID", self.id.clone()),
            ("Boot ID", self.boot.clone()),
            ("Operating System", self.release.get("PRETTY_NAME").into()),
            ("Kernel", format!("{system} {version}")),
            ("Architecture", self.architecture.clone()),
            ("Hardware Vendor", self.hardware.vendor.clone()),
            ("Hardware Model", self.hardware.model.clone()),
            ("Hardware Serial", self.hardware.serial.clone()),
            ("Firmware Version", self.hardware.firmware.clone()),
            ("Firmware Date", made.map_or(String::new(), systemd::date)),
            (
                "Firmware Age",
                made.and_then(|made| today.checked_sub(made))
                    .map_or(String::new(), systemd::days),
            ),
        ];
        let rows = rows.iter().filter(|(_, value)| !value.is_empty());
        let width = rows.clone().map(|(label, _)| label.len()).max();
        let width = width.unwrap_or(0);
        rows.map(|(label, value)| format!("{label:>width$}: {}\n", safe(value)))
            .collect()
    }

    fn json(&self, pretty: bool) -> String {
        let [system, version, build] = &self.kernel;
        let text = |text: &str| {
            if text.is_empty() {
                Json::Null
            } else {
                text.into()
            }
        };
        let source = if self.now == self.fixed {
            "static"
        } else {
            "transient"
        };
        let lines = |of: &Release| {
            let lines = of.0.iter();
            Json::Array(
                lines
                    .map(|(name, value)| Json::from(format!("{name}={value}")))
                    .collect(),
            )
        };
        let [people, icon, chassis, deployment, location] =
            KEYS.map(|key| text(self.setting(key)));
        let keys = [
            ("Hostname", text(&self.now)),
            ("StaticHostname", text(&self.fixed)),
            ("PrettyHostname", people),
            ("HostnameSource", text(source)),
            ("IconName", icon),
            ("Chassis", chassis),
            ("Deployment", deployment),
            ("Location", location),
            ("KernelName", text(system)),
            ("KernelRelease", text(version)),
            ("KernelVersion", text(build)),
            (
                "OperatingSystemPrettyName",
                text(self.release.get("PRETTY_NAME")),
            ),
            ("OperatingSystemHomeURL", text(self.release.get("HOME_URL"))),
            ("OperatingSystemReleaseData", lines(&self.release)),
            ("MachineInformationData", lines(&self.info)),
            ("HardwareVendor", text(&self.hardware.vendor)),
            ("HardwareModel", text(&self.hardware.model)),
            ("HardwareSerial", text(&self.hardware.serial)),
            ("FirmwareVersion", text(&self.hardware.firmware)),
            ("FirmwareVendor", text(&self.hardware.firmware_vendor)),
            (
                "FirmwareDate",
                self.hardware.made.map_or(Json::Null, Json::number),
            ),
            ("MachineID", text(&self.id)),
            ("BootID", text(&self.boot)),
        ];
        let keys: Vec<_> = keys
            .iter()
            .map(|(key, value)| format!("\"{key}\":{value}"))
            .collect();
        layout(&format!("{{{}}}", keys.join(",")), pretty) + "\n"
    }
}

/// JSON that is right, in one line or with one for each value. The keys keep their order.
fn layout(json: &str, pretty: bool) -> String {
    let mut out = String::new();
    let (mut depth, mut quoted, mut escaped) = (0, false, false);
    let mut chars = json.chars().peekable();
    let line = |out: &mut String, depth: usize| {
        if pretty {
            out.push('\n');
            out.extend(std::iter::repeat_n('\t', depth));
        }
    };
    while let Some(c) = chars.next() {
        if quoted {
            out.push(c);
            quoted = escaped || c != '"';
            escaped = !escaped && c == '\\';
            continue;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        match c {
            '{' | '[' => {
                out.push(c);
                while chars.next_if(char::is_ascii_whitespace).is_some() {}
                if let Some(end) = chars.next_if(|&c| c == '}' || c == ']') {
                    out.push(end);
                    continue;
                }
                depth += 1;
                line(&mut out, depth);
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                line(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' if pretty => out.push_str(" : "),
            _ => {
                quoted = c == '"';
                out.push(c);
            }
        }
    }
    out
}

/// What --json asks for: many lines, one line, or no JSON.
fn form(value: &str) -> Result<Option<bool>, ExitCode> {
    match value {
        "short" => Ok(Some(false)),
        "pretty" => Ok(Some(true)),
        "off" => Ok(None),
        value => {
            bu_sys::eprintln!("Unknown argument to --json= switch: {}", safe(value));
            Err(ExitCode::FAILURE)
        }
    }
}

/// Whether the kernel and the start of the system take the name.
fn good(name: &str) -> bool {
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    name.len() <= 64 && name.split('.').all(label)
}

/// What is left of a name for people that the kernel takes as the name of a host.
fn simple(name: &str) -> String {
    let mut kept = String::new();
    for c in name.chars() {
        let mark = c == '-' || c == '.';
        let taken = if mark {
            // No label is empty, and none begins with a hyphen.
            !kept.is_empty() && !(kept.ends_with('.') || (c == '.' && kept.ends_with('-')))
        } else {
            c.is_ascii_alphanumeric()
        };
        if taken && kept.len() < 64 {
            kept.push(c);
        }
    }
    kept.truncate(kept.trim_end_matches(['-', '.']).len());
    kept
}

/// The sign of a kind of machine.
fn sign(chassis: &str) -> &'static str {
    match chassis {
        "desktop" => " \u{1f5a5}\u{fe0f}",
        "laptop" => " \u{1f4bb}",
        "server" => " \u{1f5b3}",
        "tablet" => " \u{5177}",
        "handset" => " \u{1f57b}",
        "watch" => " \u{231a}",
        "vm" => " \u{1f5b4}",
        "container" => " \u{2610}",
        _ => "",
    }
}

/// The value of a setting of machine-info, if it can be one.
fn fits(which: usize, value: &str) -> bool {
    let shown = !value.chars().any(char::is_control);
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    match which {
        _ if value.is_empty() => true,
        3 => shown && value.len() < 256 && !value.contains('/') && ![".", ".."].contains(&value),
        4 => CHASSIS.contains(&value),
        5 => value.bytes().all(word),
        _ => shown,
    }
}

/// Set one of `NAMES`. An empty value takes it away.
fn set(which: usize, value: &str) -> Result<(), String> {
    let (what, _) = NAMES[which];
    let fits = match which {
        0 | 1 => value.is_empty() || good(value),
        _ => fits(which, value),
    };
    if !fits {
        let rule = match which {
            0 | 1 => {
                ": a name has letters, digits, hyphens, and periods, and at most 64 bytes".into()
            }
            4 => format!(": it is one of {}", CHASSIS.join(", ")),
            _ => String::new(),
        };
        return Err(format!(
            "Could not set {what}: Invalid {what} '{}'{rule}",
            safe(value)
        ));
    }
    let made = match which {
        0 => rewrite(Path::new(FILE), |old| Ok(named(old, value))),
        1 => {
            // Without one of its own, the kernel has the name of the file again.
            let fixed = Machine::fixed();
            let name = [value, &fixed, "localhost"];
            let name = name.into_iter().find(|name| !name.is_empty());
            bu_sys::set_hostname(name.unwrap_or_default().as_bytes())
        }
        _ => change_settings(Path::new(INFO), &[(KEYS[which - 2], value)]),
    };
    made.map_err(|e| {
        let why = match e.kind() {
            ErrorKind::PermissionDenied => "Access denied: only root can set it".into(),
            _ => safe(&bu_sys::errno::reason(&e).to_string()),
        };
        format!("Could not set {what}: {why}")
    })
}

/// The file of the static name with another one, or with none. Its comments stay.
fn named(old: &[u8], value: &str) -> Vec<u8> {
    let mut new = Vec::new();
    let mut value = Some(value).filter(|value| !value.is_empty());
    let mut name = || {
        value
            .take()
            .map_or(String::new(), |value| format!("{value}\n"))
    };
    for line in old.split_inclusive(|&b| b == b'\n') {
        // The first of the others is the name, and none of them is one after it is gone.
        if line.trim_ascii().is_empty() || line.trim_ascii_start().starts_with(b"#") {
            new.extend(line);
        } else {
            new.extend(name().bytes());
        }
    }
    let name = name();
    if !name.is_empty() && new.last().is_some_and(|&b| b != b'\n') {
        new.push(b'\n');
    }
    new.extend(name.bytes());
    if new.trim_ascii().is_empty() {
        new.clear();
    }
    new
}

#[test]
fn the_comments_of_the_file_stay() {
    let old = b"# rack 3 \xff\n\n old \nother\n# end";
    assert_eq!(named(old, "new"), b"# rack 3 \xff\n\nnew\n# end");
    assert_eq!(named(old, ""), b"# rack 3 \xff\n\n# end");
    assert_eq!(named(b"# a", "new"), b"# a\nnew\n");
    assert_eq!(named(b"", "new"), b"new\n");
    assert_eq!(named(b"old\n\n", ""), b"");
}

/// Set the names that were asked for, or all of them.
fn rename(name: &str, asked: [bool; 3]) -> Result<(), String> {
    let all = !asked.contains(&true);
    let [fixed, now, people] = if all { [true; 3] } else { asked };
    let mut name = name.to_owned();
    if people {
        // A name that says no more than the others is none of its own.
        let plain = simple(&name);
        if plain.is_empty() && !name.is_empty() && (fixed || now) {
            return Err(format!(
                "Could not set hostname: '{}' has no letter or digit that a hostname can have",
                safe(&name)
            ));
        }
        set(2, if all && good(&name) { "" } else { &name })?;
        name = plain;
    }
    if fixed {
        set(0, &name)?;
    }
    if now {
        set(1, &name)?;
    }
    Ok(())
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
    let wrong = |text: String| {
        bu_sys::eprintln!("{text}");
        ExitCode::FAILURE
    };
    let (mut asked, mut json) = ([false; 3], None);
    for (name, value) in &line.options {
        match *name {
            "static" => asked[0] = true,
            "transient" => asked[1] = true,
            "pretty" => asked[2] = true,
            "j" => json = Some(io::stdout().is_terminal()),
            "json" => match form(&value.to_string_lossy()) {
                Ok(form) => json = form,
                Err(status) => return status,
            },
            _ => {}
        }
    }
    if !bu_service::here() {
        return wrong(bu_service::stranger(PROGRAM.name));
    }
    let what = line.verb.trim_start_matches("set-");
    let own = match what {
        "status" | "hostname" => asked.iter().position(|&asked| asked),
        "icon-name" => Some(3),
        "chassis" => Some(4),
        "deployment" => Some(5),
        _ => Some(6),
    };
    if let Some(word) = line.words.first() {
        let made = match own.filter(|&which| which > 2) {
            Some(which) => set(which, word),
            None => rename(word, asked),
        };
        return made.map_or_else(wrong, |()| ExitCode::SUCCESS);
    }
    let one = json.is_some() && what == "status";
    if !one && asked.iter().filter(|&&asked| asked).count() > 1 {
        return wrong("Cannot query more than one name type at a time".into());
    }
    let write = || {
        let machine = Machine::read()?;
        let text = match (own, json) {
            (_, Some(pretty)) if what == "status" => machine.json(pretty),
            (None, _) if what == "status" => machine.status(),
            (Some(0), _) => safe(&machine.fixed) + "\n",
            (None | Some(1), _) => safe(&machine.now) + "\n",
            (Some(which), _) => safe(machine.setting(KEYS[which - 2])) + "\n",
        };
        let mut out = bu_sys::stdout();
        out.write_all(text.as_bytes())?;
        out.flush()
    };
    bu_sys::finish(PROGRAM.name, write())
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
    fn json_has_the_form_of_systemd() {
        let mut machine = Machine {
            fixed: "web".into(),
            now: "web".into(),
            info: Release::parse("CHASSIS=vm\n"),
            id: "0123456789abcdef0123456789abcdef".into(),
            boot: String::new(),
            hardware: Hardware {
                model: "Box".into(),
                made: Some(0),
                chassis: kind("23"),
                ..Hardware::default()
            },
            kernel: ["Breenix".into(), "6.12.0".into(), "#1".into()],
            architecture: "arm64".into(),
            release: Release::parse("PRETTY_NAME=\"A \\\"B\\\"\"\nID=x\n"),
        };
        let short = machine.json(false);
        assert!(
            short.starts_with(
                r#"{"Hostname":"web","StaticHostname":"web","PrettyHostname":null,"HostnameSource":"static","IconName":null,"Chassis":"vm","#
            ),
            "{short}"
        );
        assert!(
            short.ends_with(":[\"PRETTY_NAME=A \\\"B\\\"\",\"ID=x\"],\"MachineInformationData\":[\"CHASSIS=vm\"],\"HardwareVendor\":null,\"HardwareModel\":\"Box\",\"HardwareSerial\":null,\"FirmwareVersion\":null,\"FirmwareVendor\":null,\"FirmwareDate\":0,\"MachineID\":\"0123456789abcdef0123456789abcdef\",\"BootID\":null}\n"),
            "{short}"
        );
        let pretty = machine.json(true);
        assert!(
            pretty.starts_with("{\n\t\"Hostname\" : \"web\",\n"),
            "{pretty}"
        );
        assert!(
            pretty.contains("[\n\t\t\"CHASSIS=vm\"\n\t],\n\t\"HardwareVendor\" : null,\n")
                && pretty.ends_with(",\n\t\"BootID\" : null\n}\n"),
            "{pretty}"
        );
        // Without a setting the firmware's own kind counts.
        machine.info = Release::parse("");
        let status = machine.status();
        assert!(status.contains("Chassis: server \u{1f5b3}\n"), "{status}");
    }

    #[test]
    fn names_are_those_that_the_start_takes() {
        for name in ["web", "web-1.example.org", "0"] {
            assert!(good(name), "{name}");
        }
        for name in [
            "",
            "My Machine",
            "a_b",
            "a..b",
            "a.",
            "-a",
            "a-",
            &"a".repeat(65),
        ] {
            assert!(!good(name), "{name}");
        }
    }

    #[test]
    fn a_name_for_people_becomes_one_for_the_kernel() {
        for (name, kept) in [
            ("My Box", "MyBox"),
            ("Lennart's PC", "LennartsPC"),
            ("bad_name!", "badname"),
            ("a..b", "a.b"),
            ("-lab-", "lab"),
            (".a.", "a"),
            ("\u{e9}t\u{e9}", "t"),
            ("web-1.example.org", "web-1.example.org"),
            ("", ""),
        ] {
            assert_eq!(simple(name), kept, "{name}");
        }
        assert_eq!(simple(&"a".repeat(99)).len(), 64);
        for a in ["-", ".", "a", " "] {
            for b in ["-", ".", "a", "--", "-.", ".-"] {
                for c in ["-", ".", "a", "_"] {
                    let name = simple(&[a, b, c, a, b].concat());
                    assert!(name.is_empty() || good(&name), "{name}");
                }
            }
        }
    }

    #[test]
    fn a_setting_has_only_what_its_readers_take() {
        for (which, good, bad) in [
            (2, "Zo\u{eb}'s 1", "a\nb"),
            (3, "bad name", "../x"),
            (4, "laptop", "spaceship"),
            (5, "a-1", "a_b"),
            (6, "Rack \"3\"", "a\tb"),
        ] {
            assert!(
                fits(which, good) && fits(which, "") && !fits(which, bad),
                "{which}"
            );
        }
    }
}
