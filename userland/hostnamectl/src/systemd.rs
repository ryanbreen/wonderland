//! hostnamectl over D-Bus, by org.freedesktop.hostname1(5), where systemd runs.
use crate::{good, layout};
use bu_dbus::{Error, Link, Object, Properties, Value};
use bu_opt::{Arg, Spec};
use bu_service::{length, safe, Program};
use bu_time::{Timestamp, Zone};
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Write},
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
      --no-ask-password  do not ask for a password
  -H, --host=HOST      do it on another machine, over ssh(1)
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
        Spec::new("host", Some('H'), Arg::Required),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", None, Arg::Flag),
    ],
    foreign: &[(
        Spec::new("machine", Some('M'), Arg::Required),
        "use --host, or run hostnamectl in the container",
    )],
    refused: &[],
    verbs: &[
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
    ],
};

const HOSTNAME: Object = Object {
    at: "org.freedesktop.hostname1",
    path: "/org/freedesktop/hostname1",
    interface: "org.freedesktop.hostname1",
};
const MANAGER: Object = Object {
    at: "org.freedesktop.systemd1",
    path: "/org/freedesktop/systemd1",
    interface: "org.freedesktop.systemd1.Manager",
};
const DAY: u64 = 86_400_000_000;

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

fn wrong<T>(text: impl AsRef<str>) -> Result<T, ExitCode> {
    bu_sys::eprintln!("{}", text.as_ref());
    Err(ExitCode::FAILURE)
}

fn failed<T>(what: &str, e: &Error) -> Result<T, ExitCode> {
    wrong(format!("Could not {what}: {}", safe(&e.to_string())))
}

fn show(text: &str) -> Result<(), ExitCode> {
    let mut out = bu_sys::stdout();
    let wrote = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    wrote.map_err(|e| bu_sys::finish(PROGRAM.name, Err(e)))
}

pub fn main(args: &[OsString]) -> ExitCode {
    run(args).map_or_else(|status| status, |()| ExitCode::SUCCESS)
}

fn run(args: &[OsString]) -> Result<(), ExitCode> {
    let line = PROGRAM.read(args)?;
    let (mut names, mut json, mut ask, mut host) = ([false; 3], None, true, None);
    for (name, value) in &line.options {
        match *name {
            "static" => names[0] = true,
            "transient" => names[1] = true,
            "pretty" => names[2] = true,
            "j" => json = Some(io::stdout().is_terminal()),
            "json" => json = crate::form(&value.to_string_lossy())?,
            "no-ask-password" => ask = false,
            "host" => host = Some(value.to_string_lossy()),
            _ => {}
        }
    }
    let mut link = match Link::system(host.as_deref()) {
        Ok(link) => link,
        Err(why) => {
            why.lines()
                .for_each(|line| bu_sys::eprintln!("{}", safe(line)));
            return Err(ExitCode::FAILURE);
        }
    };
    let what = line.verb.trim_start_matches("set-");
    let own = match what {
        "status" | "hostname" => names.iter().position(|&asked| asked),
        "icon-name" => Some(3),
        "chassis" => Some(4),
        "deployment" => Some(5),
        _ => Some(6),
    };
    if let Some(word) = line.words.first() {
        if ask {
            link.ask(true);
        }
        return match own.filter(|&which| which > 2) {
            Some(which) => set(&mut link, which, word),
            None => rename(&mut link, word, names),
        };
    }
    if (json.is_none() || what != "status") && names.iter().filter(|&&asked| asked).count() > 1 {
        return wrong("Cannot query more than one name type at a time");
    }
    if what == "status" {
        if let Some(pretty) = json {
            return describe(&mut link, pretty);
        }
        if own.is_none() {
            return status(&mut link, host.is_none());
        }
    }
    let (_, property) = NAMES[own.unwrap_or(1)];
    match link.bus.get(HOSTNAME, property) {
        Ok(value) => show(&(safe(value.text().unwrap_or_default()) + "\n")),
        Err(e) => failed("get property", &e),
    }
}

fn set(link: &mut Link, which: usize, value: &str) -> Result<(), ExitCode> {
    let (what, member) = NAMES[which];
    let body = vec![value.into(), Value::Bool(link.bus.interactive)];
    match link.bus.call(HOSTNAME, &format!("Set{member}"), body) {
        Ok(_) => Ok(()),
        Err(e) => failed(&format!("set {what}"), &e),
    }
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

/// Set the names that were asked for, or all of them.
fn rename(link: &mut Link, name: &str, asked: [bool; 3]) -> Result<(), ExitCode> {
    let all = !asked.contains(&true);
    let [fixed, now, people] = if all { [true; 3] } else { asked };
    let mut name = name.to_owned();
    if people {
        // A name that says no more than the others is none of its own.
        let own = if all && good(&name) { "" } else { &name };
        set(link, 2, own)?;
        name = simple(&name);
    }
    if fixed {
        set(link, 0, &name)?;
    }
    if now {
        if !fixed {
            let source = link.bus.get(HOSTNAME, "HostnameSource");
            if source.is_ok_and(|source| source.text() == Some("static")) {
                bu_sys::eprintln!(
                    "Hint: a static hostname is set, and the machine keeps that one."
                );
            }
        }
        set(link, 1, &name)?;
    }
    Ok(())
}

fn describe(link: &mut Link, wide: bool) -> Result<(), ExitCode> {
    let found = match link.bus.call(HOSTNAME, "Describe", vec![]) {
        Ok(found) => found,
        Err(e) => return failed("get description", &e),
    };
    let text = found.first().and_then(Value::text).unwrap_or_default();
    match bu_json::Json::parse(text) {
        Ok(_) => {
            let terminal = io::stdout().is_terminal();
            let odd = |c: char| terminal && c.is_control() && !matches!(c, '\n' | '\t');
            let clean = |c: char| match odd(c) {
                true => safe(c.encode_utf8(&mut [0; 4])),
                false => c.into(),
            };
            show(&(layout(text, wide).chars().map(clean).collect::<String>() + "\n"))
        }
        Err(e) => wrong(format!("Could not parse JSON: {}", safe(&e))),
    }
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

/// A length of time in days, or its largest part if it is shorter than one.
fn days(us: u64) -> String {
    let text = length(us, DAY / 1000 * 1000);
    let mut parts = text.split(' ');
    if us < DAY {
        let first = parts.next().unwrap_or_default();
        let (number, unit) = first.split_at(first.find(char::is_alphabetic).unwrap_or(0));
        return number.split('.').next().unwrap_or_default().to_owned() + unit;
    }
    let long: Vec<_> = parts
        .filter(|part| {
            ["y", "month", "w", "d"]
                .iter()
                .any(|unit| part.ends_with(unit))
        })
        .collect();
    long.join(" ")
}

fn date(us: u64) -> String {
    let time = Timestamp::new((us / 1_000_000) as i64, 0);
    let text = time.and_then(|time| Zone::utc().format(time, "%a %Y-%m-%d"));
    text.unwrap_or_else(|_| "n/a".into())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn bytes(value: Option<&Value>) -> &[u8] {
    match value {
        Some(Value::Bytes(bytes)) if bytes.iter().any(|&b| b != 0) => bytes,
        _ => &[],
    }
}

fn status(link: &mut Link, near: bool) -> Result<(), ExitCode> {
    let mut own = match link.bus.all(HOSTNAME) {
        Ok(own) => Properties(own),
        Err(e) => return failed("query system properties", &e),
    };
    // A service before systemd 256 does not have these.
    for (name, file) in [
        ("MachineID", "/etc/machine-id"),
        ("BootID", "/proc/sys/kernel/random/boot_id"),
    ] {
        if near && own.get(name).is_none() {
            let id = std::fs::read_to_string(file).unwrap_or_default();
            own.0
                .push((name.into(), id.trim().replace('-', "").as_str().into()));
        }
    }
    // Who may not see these gets the rest.
    let uuid = link
        .bus
        .call(HOSTNAME, "GetProductUUID", vec![Value::Bool(false)]);
    let serial = link.bus.call(HOSTNAME, "GetHardwareSerial", vec![]);
    let uuid = uuid.unwrap_or_default();
    let serial = serial.unwrap_or_default();
    let mut manager = |name| {
        let value = link.bus.get(MANAGER, name).ok();
        let text = value.as_ref().and_then(Value::text);
        text.unwrap_or_default().to_owned()
    };
    let around = [manager("Virtualization"), manager("Architecture")];
    show(&table(&own, bytes(uuid.first()), serial.first(), &around))
}

fn table(own: &Properties, uuid: &[u8], serial: Option<&Value>, around: &[String; 2]) -> String {
    let text = |name| own.text(name).to_owned();
    let id = |name| hex(bytes(own.get(name))) + own.text(name);
    let [fixed, now, people] = NAMES[..3]
        .iter()
        .map(|(_, name)| own.text(name))
        .collect::<Vec<_>>()[..]
    else {
        return String::new();
    };
    let mut rows = vec![
        (
            "Static hostname",
            if fixed.is_empty() {
                "(unset)".into()
            } else {
                fixed.into()
            },
        ),
        (
            "Pretty hostname",
            if people == fixed {
                String::new()
            } else {
                people.into()
            },
        ),
        (
            "Transient hostname",
            if now == fixed {
                String::new()
            } else {
                now.into()
            },
        ),
        ("Icon name", text("IconName")),
    ];
    let chassis = own.text("Chassis");
    rows.push(("Chassis", format!("{chassis}{}", sign(chassis))));
    rows.extend([
        ("Deployment", text("Deployment")),
        ("Location", text("Location")),
    ]);
    rows.push(("Machine ID", id("MachineID")));
    rows.push(("Boot ID", id("BootID")));
    if uuid.len() == 16 {
        let parts = [
            &uuid[..4],
            &uuid[4..6],
            &uuid[6..8],
            &uuid[8..10],
            &uuid[10..],
        ];
        rows.push(("Product UUID", parts.map(hex).join("-")));
    }
    let socket = own
        .number("VSockCID")
        .filter(|&id| id != u64::from(u32::MAX));
    rows.push((
        "AF_VSOCK CID",
        socket.map(|id| id.to_string()).unwrap_or_default(),
    ));
    let [around, architecture] = around;
    rows.push(("Virtualization", around.clone()));
    rows.push(("Operating System", text("OperatingSystemPrettyName")));
    rows.push(("CPE OS Name", text("OperatingSystemCPEName")));
    let today = bu_service::now() * 1000;
    if let Some(end) = own.time("OperatingSystemSupportEnd") {
        rows.push(("OS Support End", date(end)));
        rows.push(if end > today {
            ("OS Support Remaining", days(end - today))
        } else {
            ("OS Support Expired", days(today - end))
        });
    }
    let kernel = [own.text("KernelName"), own.text("KernelRelease")].join(" ");
    rows.push(("Kernel", kernel.trim().to_owned()));
    rows.push(("Architecture", architecture.clone()));
    rows.push(("Hardware Vendor", text("HardwareVendor")));
    rows.push(("Hardware Model", text("HardwareModel")));
    let serial = serial.and_then(Value::text).unwrap_or_default();
    rows.push(("Hardware Serial", serial.into()));
    rows.push(("Firmware Version", text("FirmwareVersion")));
    if let Some(made) = own.time("FirmwareDate") {
        rows.push(("Firmware Date", date(made)));
        if made < today {
            rows.push(("Firmware Age", days(today - made)));
        }
    }
    rows.retain(|(_, value)| !value.is_empty());
    let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    rows.iter()
        .map(|(label, value)| format!("{label:>width$}: {}\n", safe(value)))
        .collect()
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
    fn lengths_of_time_are_in_days() {
        // From Debian 13's hostnamectl.
        for (seconds, text) in [
            (400 * 86_400, "1y 1month 4d"),
            (800 * 86_400, "2y 2month 1w 1d"),
            (20 * 86_400, "2w 6d"),
            (5_000, "1h"),
            (86_400, "1d"),
        ] {
            assert_eq!(days(seconds * 1_000_000 + 7), text);
        }
        assert_eq!(days(1_500_000), "1s");
    }

    #[test]
    fn json_is_in_one_line_or_in_many() {
        let json = "{\"B\":\"a: [\\\"{,\",\"A\" : [1, 2],\"E\":[ ],\"O\":{\"x\":null}}";
        assert_eq!(
            layout(json, false),
            "{\"B\":\"a: [\\\"{,\",\"A\":[1,2],\"E\":[],\"O\":{\"x\":null}}"
        );
        assert_eq!(
            layout(json, true),
            "{\n\t\"B\" : \"a: [\\\"{,\",\n\t\"A\" : [\n\t\t1,\n\t\t2\n\t],\n\t\"E\" : [],\n\t\"O\" \
             : {\n\t\t\"x\" : null\n\t}\n}"
        );
    }

    #[test]
    fn only_what_is_known_has_a_row() {
        let own = Properties(vec![("Hostname".into(), "web".into())]);
        let around = [String::new(), "arm64".into()];
        assert_eq!(
            table(&own, &[], None, &around),
            "   Static hostname: (unset)\nTransient hostname: web\n      Architecture: arm64\n"
        );
        let id = Value::Bytes((1..17).collect());
        let own = Properties(vec![
            ("StaticHostname".into(), "web".into()),
            ("Hostname".into(), "web".into()),
            ("MachineID".into(), id),
            ("Chassis".into(), "vm".into()),
        ]);
        let text = table(&own, &[7; 16], Some(&"S1".into()), &around);
        assert_eq!(
            text,
            "Static hostname: web\n        Chassis: vm \u{1f5b4}\n     Machine ID: \
             0102030405060708090a0b0c0d0e0f10\n   Product UUID: \
             07070707-0707-0707-0707-070707070707\n   Architecture: arm64\nHardware Serial: S1\n"
        );
    }
}
