//! `show`: the properties of units, jobs, and the manager, one to a line for programs.
use super::{
    init, lists,
    manager::{refused, Manager, Properties},
    page, status, times, Did, Options,
};
use bu_dbus::Value;

pub fn show(o: &Options, words: &[&str]) -> Did<u8> {
    let mut manager = Manager::open(o)?;
    let mut text = String::new();
    let mut status = 0;
    if words.is_empty() && o.types.is_empty() && o.states.is_empty() {
        let done = match manager.is_init() {
            true => init::own().map(|own| said(o, &own, &mut text)),
            false => manager.own().map(|own| print(o, &own, &mut text)),
        };
        if let Err(e) = done {
            return refused("Failed to get properties", &e);
        }
        page(o, &text)?;
        return Ok(0);
    }
    // A number is a job. What it names is shown before the units.
    let mut paths = Vec::new();
    let mut others = Vec::new();
    for word in words {
        match word.parse::<u32>() {
            Ok(id) => paths.push(format!("/org/freedesktop/systemd1/job/{id}")),
            Err(_) => others.push(*word),
        }
    }
    if words.is_empty() {
        let mut found = manager.units(&o.states, &[])?;
        found.retain(|row| lists::shown(o, row));
        found.sort_by(lists::order);
        paths.extend(found.into_iter().map(|row| row.path));
    } else {
        let names = manager.names(o, &others, "service")?;
        for name in manager.with_dependencies(o, names)? {
            match manager.unit(&name) {
                Ok(path) => paths.push(path),
                Err(e) => {
                    status = 1;
                    let _ = refused::<()>("Failed to get properties", &e);
                }
            }
        }
    }
    manager.look(&paths);
    for (n, path) in paths.iter().enumerate() {
        let mut part = String::new();
        let done = match manager.is_init() {
            true => manager.said(path).map(|own| said(o, &own, &mut part)),
            false => manager
                .properties(path)
                .map(|own| print(o, &own, &mut part)),
        };
        if let Err(e) = done {
            page(o, &text)?;
            return refused("Failed to get properties", &e);
        }
        if n > 0 {
            text.push('\n');
        }
        text += &part;
    }
    page(o, &text)?;
    Ok(status)
}

/// What Breenix's init says, which has the form of lines already.
fn said(o: &Options, own: &init::Said, out: &mut String) {
    for (name, text) in own.lines(&o.properties, o.stamp, o.all) {
        match o.value {
            true => *out += &format!("{text}\n"),
            false => *out += &format!("{name}={text}\n"),
        }
    }
}

fn print(o: &Options, own: &Properties, out: &mut String) {
    let asked = |name: &String| o.properties.iter().any(|p| p == name);
    let wanted = |(name, _): &&(String, Value)| o.properties.is_empty() || asked(name);
    let shown = own.0.iter().filter(wanted).map(|(n, v)| (n, v));
    let every = o.all || !o.properties.is_empty();
    for (name, value) in shown {
        for text in lines(o, name, value) {
            if !every && says_nothing(name, &text) {
                continue;
            }
            if o.value {
                *out += &format!("{text}\n");
            } else {
                *out += &format!("{name}={text}\n");
            }
        }
    }
}

fn text(value: Option<&Value>) -> &str {
    value.and_then(Value::text).unwrap_or_default()
}

/// Whether a value is one that is shown only if it is asked for.
fn says_nothing(name: &str, text: &str) -> bool {
    ["", "~", "[unprintable]"].contains(&text)
        || name.ends_with("ExitStatus") && text == "[not set]"
}

/// The options of an image, each for its partition.
fn images(parts: &[Value]) -> String {
    let one = |part: &Value| {
        let words = part.items();
        format!("{}:{}", text(words.first()), text(words.get(1)))
    };
    parts.iter().map(one).collect::<Vec<_>>().join(":")
}

/// The values of a property as lines. Most have one, and some lists one for each part.
fn lines(o: &Options, name: &str, value: &Value) -> Vec<String> {
    let each = |line: &dyn Fn(&[Value]) -> String| {
        let lines = value.items().iter().map(|part| line(part.items()));
        lines.collect()
    };
    let words = |line: &dyn Fn(&[Value]) -> String| {
        let words = value.items().iter().map(|part| line(part.items()));
        vec![words.collect::<Vec<_>>().join(" ")]
    };
    let parts = value.items();
    let signature = value.signature();
    match (name, &*signature) {
        ("Listen" | "Paths", "a(ss)") => {
            each(&|part| format!("{} ({})", text(part.get(1)), text(part.first())))
        }
        ("DeviceAllow", "a(ss)") => {
            each(&|part| format!("{} {}", text(part.first()), text(part.get(1))))
        }
        ("TemporaryFileSystem", "a(ss)") => words(&|part| {
            let options = text(part.get(1));
            let gap = if options.is_empty() { "" } else { ":" };
            format!("{}{gap}{options}", text(part.first()))
        }),
        ("Job", "(uo)") => {
            let id = parts.first().and_then(Value::number).unwrap_or(0);
            vec![if id > 0 {
                id.to_string()
            } else {
                String::new()
            }]
        }
        ("Unit", "(so)") => vec![text(parts.first()).into()],
        ("LoadError", "(ss)") => {
            let (kind, why) = (text(parts.first()), text(parts.get(1)));
            vec![match (kind, why) {
                ("", "") => String::new(),
                _ => format!("{kind} \"{why}\""),
            }]
        }
        ("EnvironmentFiles", "a(sb)") => each(&|part| {
            let ignored = part.get(1).and_then(Value::truth) == Some(true);
            format!("{} (ignore_errors={})", text(part.first()), yes(ignored))
        }),
        ("TimersMonotonic", "a(stt)") => each(&|part| {
            let time = |n: usize| part.get(n).and_then(Value::number).unwrap_or(0);
            format!(
                "{{ {}={} ; next_elapse={} }}",
                text(part.first()),
                times::span(time(1), 1),
                times::span(time(2), 1)
            )
        }),
        ("TimersCalendar", "a(sst)") => each(&|part| {
            let at = part.get(2).and_then(Value::number).unwrap_or(0);
            let at = match o.stamp.show(at) {
                none if none.is_empty() => "(null)".into(),
                at => at,
            };
            format!(
                "{{ {}={} ; next_elapse={at} }}",
                text(part.first()),
                text(part.get(1))
            )
        }),
        (_, "a(sasbttttuii)") => each(&|part| command(o, part, "ignore_errors")),
        (_, "a(sasasttttuii)") => each(&|part| command(o, part, "flags")),
        (
            "SystemCallFilter"
            | "SystemCallLog"
            | "RestrictAddressFamilies"
            | "RestrictFileSystems"
            | "RestrictNetworkInterfaces",
            "(bas)",
        ) => {
            let allowed = parts.first().and_then(Value::truth) == Some(true);
            let list = parts.get(1).map(Value::words).unwrap_or_default();
            let not = if allowed { "" } else { "~" };
            vec![format!("{not}{}", list.join(" "))]
        }
        ("SELinuxContext" | "AppArmorProfile" | "SmackProcessLabel", "(bs)") => {
            let ignored = parts.first().and_then(Value::truth) == Some(true);
            let label = text(parts.get(1));
            vec![format!(
                "{}{label}",
                if ignored && !label.is_empty() {
                    "-"
                } else {
                    ""
                }
            )]
        }
        ("IPAddressAllow" | "IPAddressDeny", "a(iayu)") => words(&|part| address(part)),
        ("BindPaths" | "BindReadOnlyPaths", "a(ssbt)") => words(&|part| {
            let ignored = part.get(2).and_then(Value::truth) == Some(true);
            let rbind = part.get(3).and_then(Value::number).unwrap_or(0) & 16384 != 0;
            format!(
                "{}{}:{}{}",
                if ignored { "-" } else { "" },
                text(part.first()),
                text(part.get(1)),
                if rbind { ":rbind" } else { "" }
            )
        }),
        ("RootImageOptions" | "BPFProgram", "a(ss)") => {
            each(&|part| format!("{}:{}", text(part.first()), text(part.get(1))))
        }
        ("ExtensionImages", "a(sba(ss))") => words(&|part| {
            let ignored = part.get(1).and_then(Value::truth) == Some(true);
            let options = images(part.get(2).map(Value::items).unwrap_or_default());
            let gap = if options.is_empty() { "" } else { ":" };
            let edge = if ignored { "-" } else { "" };
            format!("{edge}{}{gap}{options}", text(part.first()))
        }),
        ("MountImages", "a(ssba(ss))") => words(&|part| {
            let ignored = part.get(2).and_then(Value::truth) == Some(true);
            let options = images(part.get(3).map(Value::items).unwrap_or_default());
            let gap = if options.is_empty() { "" } else { ":" };
            let edge = if ignored { "-" } else { "" };
            let (from, to) = (text(part.first()), text(part.get(1)));
            format!("{edge}{from}:{to}{gap}{options}")
        }),
        ("SocketBindAllow" | "SocketBindDeny", "a(iiqq)") => each(&|part| {
            let number = |n: usize| {
                let value = part.get(n);
                value.and_then(|v| v.signed().or(v.number().map(|n| n as i64)))
            };
            let family = match number(0) {
                Some(2) => "ipv4:",
                Some(10) => "ipv6:",
                _ => "",
            };
            // What comes after the protocol stands right behind it, as programs know it.
            let protocol = match number(1) {
                Some(6) => "tcp",
                Some(17) => "udp",
                _ => "",
            };
            let (count, first) = (number(2).unwrap_or(0), number(3).unwrap_or(0));
            let ports = match count {
                0 => "any".into(),
                1 => first.to_string(),
                _ => format!("{first}-{}", first + count - 1),
            };
            format!("{family}{protocol}{ports}")
        }),
        ("LogExtraFields", "aay") => {
            let field = |field: &Value| match field.plain() {
                Value::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                _ => String::new(),
            };
            vec![parts.iter().map(field).collect::<Vec<_>>().join(" ")]
        }
        (_, "a(st)") => each(&|part| {
            let number = part.get(1).and_then(Value::number).unwrap_or(0);
            let shown = if name.ends_with("USec") {
                times::span(number, 1)
            } else {
                number.to_string()
            };
            format!("{} {shown}", text(part.first()))
        }),
        ("LogFilterPatterns", "a(bs)") => each(&|part| {
            let allowed = part.first().and_then(Value::truth) == Some(true);
            format!("{}{}", if allowed { "" } else { "~" }, text(part.get(1)))
        }),
        (
            "RuntimeDirectorySymlink"
            | "StateDirectorySymlink"
            | "CacheDirectorySymlink"
            | "LogsDirectorySymlink",
            "a(sst)",
        ) => each(&|part| format!("{}:{}", text(part.first()), text(part.get(1)))),
        ("OpenFile", "a(sst)") => each(&|part| {
            let path = text(part.first());
            let name = text(part.get(1));
            let flags = part.get(2).and_then(Value::number).unwrap_or(0);
            let flags: Vec<_> = [
                (1, "read-only"),
                (2, "append"),
                (4, "truncate"),
                (8, "graceful"),
            ]
            .iter()
            .filter(|(bit, _)| flags & bit != 0)
            .map(|(_, word)| *word)
            .collect();
            if flags.is_empty() && path.rsplit('/').next() == Some(name) {
                return path.into();
            }
            format!("{path}:{name}:{}", flags.join(","))
        }),
        (_, "(aiai)") => {
            let numbers = |n: usize| {
                let list = parts.get(n).map(Value::items).unwrap_or_default();
                list.iter().filter_map(Value::signed).collect::<Vec<_>>()
            };
            let codes = numbers(0).into_iter().map(|n| n.to_string());
            let signals = numbers(1).into_iter().map(status::signal_word);
            vec![codes.chain(signals).collect::<Vec<_>>().join(" ")]
        }
        (_, "as" | "ao") => {
            let words = value.words().into_iter().map(quoted);
            vec![words.collect::<Vec<_>>().join(" ")]
        }
        (_, "ay") => vec![bytes(name, value)],
        _ => vec![plain(o, name, value)],
    }
}

fn yes(on: bool) -> &'static str {
    if on {
        "yes"
    } else {
        "no"
    }
}

/// A word in quotes where a shell would split or change it.
fn quoted(word: &str) -> String {
    let odd = |c: char| c.is_whitespace() || c.is_control() || "\"\\`$'!&*()[|;<>?".contains(c);
    if !word.contains(odd) && !word.is_empty() {
        return word.into();
    }
    let mut out = String::from("\"");
    for c in word.chars() {
        match c {
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            '\r' => out += "\\r",
            '"' | '\\' | '`' | '$' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii_control() => out += &format!("\\{:03o}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

fn bytes(name: &str, value: &Value) -> String {
    let Value::Bytes(bytes) = value.plain() else {
        return String::new();
    };
    let hex = || bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let set = name.contains("CPUs")
        || name.contains("Affinity")
        || name.contains("Nodes")
        || name == "NUMAMask";
    if !set {
        return hex();
    }
    // A bit for each processor or memory node, as ranges.
    let on = |n: usize| bytes.get(n / 8).is_some_and(|b| b >> (n % 8) & 1 == 1);
    let mut ranges = Vec::new();
    let mut n = 0;
    while n < bytes.len() * 8 {
        if on(n) {
            let first = n;
            while on(n + 1) {
                n += 1;
            }
            ranges.push(if first == n {
                n.to_string()
            } else {
                format!("{first}-{n}")
            });
        }
        n += 1;
    }
    ranges.join(" ")
}

fn address(part: &[Value]) -> String {
    let family = part.first().and_then(Value::signed);
    let bytes = match part.get(1) {
        Some(Value::Bytes(bytes)) => &bytes[..],
        _ => &[],
    };
    let length = part.get(2).and_then(Value::number).unwrap_or(0);
    let v4 = <[u8; 4]>::try_from(bytes).map(std::net::Ipv4Addr::from);
    let v6 = <[u8; 16]>::try_from(bytes).map(std::net::Ipv6Addr::from);
    match (family, v4, v6) {
        (Some(2), Ok(ip), _) => format!("{ip}/{length}"),
        (_, _, Ok(ip)) => format!("{ip}/{length}"),
        _ => String::new(),
    }
}

/// `{ path=… ; argv[]=… }` of a command that a unit runs.
fn command(o: &Options, part: &[Value], third: &str) -> String {
    let time = |n: usize| {
        let at = part.get(n).and_then(Value::number).unwrap_or(0);
        match o.stamp.show(at) {
            none if none.is_empty() => "n/a".into(),
            at => at,
        }
    };
    let number = |n: usize| part.get(n).and_then(Value::signed).unwrap_or(0);
    let words = part.get(1).map(Value::words).unwrap_or_default();
    let how = match part.get(2) {
        Some(value) if third == "flags" => value.words().join(" "),
        value => yes(value.and_then(Value::truth) == Some(true)).into(),
    };
    let (code, status) = (number(8), number(9));
    let word = usize::try_from(code)
        .ok()
        .and_then(|code| status::ENDS.get(code));
    let ended = match code {
        0 => "0/0".into(),
        2 | 3 => format!("{status}/{}", status::signal_word(status)),
        _ => status.to_string(),
    };
    format!(
        "{{ path={} ; argv[]={} ; {third}={how} ; start_time=[{}] ; stop_time=[{}] ; pid={} ; code={} ; status={ended} }}",
        text(part.first()),
        words.join(" "),
        time(3),
        time(5),
        part.get(7).and_then(Value::number).unwrap_or(0),
        word.unwrap_or(&"(null)"),
    )
}

/// Numbers whose largest value means that there is no limit.
fn endless(name: &str) -> bool {
    let limits = ["Limit", "DefaultLimit"];
    limits
        .iter()
        .any(|start| name.starts_with(start) && !name.ends_with("USec"))
        || name.contains("Limit") && name.starts_with("Memory")
        || (name.contains("Memory") || name.contains("Tasks"))
            && ["Max", "High", "Low", "Min"]
                .iter()
                .any(|end| name.ends_with(end))
}

/// The capabilities of capabilities(7), by their numbers.
const CAPABILITIES: [&str; 41] = [
    "chown",
    "dac_override",
    "dac_read_search",
    "fowner",
    "fsetid",
    "kill",
    "setgid",
    "setuid",
    "setpcap",
    "linux_immutable",
    "net_bind_service",
    "net_broadcast",
    "net_admin",
    "net_raw",
    "ipc_lock",
    "ipc_owner",
    "sys_module",
    "sys_rawio",
    "sys_chroot",
    "sys_ptrace",
    "sys_pacct",
    "sys_admin",
    "sys_boot",
    "sys_nice",
    "sys_resource",
    "sys_time",
    "sys_tty_config",
    "mknod",
    "lease",
    "audit_write",
    "audit_control",
    "setfcap",
    "mac_override",
    "mac_admin",
    "syslog",
    "wake_alarm",
    "block_suspend",
    "audit_read",
    "perfmon",
    "bpf",
    "checkpoint_restore",
];
/// The flags of clone(2) for namespaces, in the order of their names here.
const NAMESPACES: [(u64, &str); 7] = [
    (0x0200_0000, "cgroup"),
    (0x0800_0000, "ipc"),
    (0x4000_0000, "net"),
    (0x0002_0000, "mnt"),
    (0x2000_0000, "pid"),
    (0x1000_0000, "user"),
    (0x0400_0000, "uts"),
];

fn plain(o: &Options, name: &str, value: &Value) -> String {
    match value.plain() {
        Value::Bool(on) => yes(*on).into(),
        Value::Str(text) | Value::Path(text) | Value::Signature(text) => text.clone(),
        Value::F64(number) => number.to_string(),
        Value::I32(number) if name == "NUMAPolicy" => {
            let names = ["default", "preferred", "bind", "interleave", "local"];
            let known = usize::try_from(*number).ok().and_then(|n| names.get(n));
            known.map_or("n/a", |name| name).into()
        }
        Value::I32(-1) if name.ends_with("ExitStatus") => "[not set]".into(),
        Value::I16(_) | Value::I32(_) | Value::I64(_) => {
            value.signed().map_or(String::new(), |n| n.to_string())
        }
        Value::U32(number) => match name {
            "UID" | "GID" if *number == u32::MAX => "[not set]".into(),
            "UMask" => format!("{number:04o}"),
            _ if name.ends_with("Mode") => format!("{number:04o}"),
            _ => number.to_string(),
        },
        Value::U64(number) => long(o, name, *number),
        _ => "[unprintable]".into(),
    }
}

fn long(o: &Options, name: &str, number: u64) -> String {
    let none = number == u64::MAX;
    if name.ends_with("Timestamp") || ["NextElapseUSecRealtime", "LastTriggerUSec"].contains(&name)
    {
        return o.stamp.show(number);
    }
    match name {
        "CapabilityBoundingSet" | "AmbientCapabilities" => {
            let on = CAPABILITIES
                .iter()
                .enumerate()
                .filter(|(n, _)| number >> n & 1 == 1);
            let names: Vec<_> = on.map(|(_, name)| format!("cap_{name}")).collect();
            return names.join(" ");
        }
        "RestrictNamespaces" => {
            let on = NAMESPACES.iter().filter(|(bit, _)| number & bit != 0);
            let names: Vec<_> = on.map(|(_, name)| *name).collect();
            return match names.len() {
                0 => "yes".into(),
                all if all == NAMESPACES.len() => "no".into(),
                _ => names.join(" "),
            };
        }
        "CoredumpFilter" => return format!("0x{number:x}"),
        "MountFlags" => {
            return match number {
                0x4_0000 => "private",
                0x8_0000 => "slave",
                0x10_0000 => "shared",
                _ => "",
            }
            .into()
        }
        _ => {}
    }
    if name.starts_with("IPIngress") || name.starts_with("IPEgress") {
        return if none {
            "[no data]".into()
        } else {
            number.to_string()
        };
    }
    if name.contains("USec") && !(none && name == "ManagedOOMMemoryPressureDurationUSec") {
        return times::span(number, 1);
    }
    match none {
        true if name.ends_with("Monotonic") => number.to_string(),
        true if endless(name) => "infinity".into(),
        true => "[not set]".into(),
        false => number.to_string(),
    }
}

#[test]
fn values_are_written_as_programs_read_them() {
    let o = Options::default();
    let one = |name: &str, value: Value| lines(&o, name, &value).join("|");
    assert_eq!(
        one("Environment", Value::strings(["A=b c", "D=e"])),
        "\"A=b c\" D=e"
    );
    assert_eq!(one("CPUQuotaPeriodUSec", u64::MAX.into()), "infinity");
    assert_eq!(one("CPUWeight", u64::MAX.into()), "[not set]");
    assert_eq!(one("LimitCPU", u64::MAX.into()), "infinity");
    assert_eq!(one("UMask", 18u32.into()), "0022");
    assert_eq!(one("AllowedCPUs", Value::Bytes(vec![0b1011])), "0-1 3");
    assert_eq!(one("RestrictNamespaces", 0u64.into()), "yes");
    assert_eq!(
        one("Nonsense", Value::Struct(vec![1u32.into()])),
        "[unprintable]"
    );
}
