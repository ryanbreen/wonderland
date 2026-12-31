//! hostnamectl(1): the name of the machine, and what runs on it.
#![forbid(unsafe_code)]
mod systemd;
use bu_json::Json;
use bu_opt::{Arg, Spec};
use bu_service::{publish, safe, Program, Release};
use std::{
    ffi::OsString,
    fs,
    io::{self, ErrorKind, IsTerminal, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
Usage: hostnamectl [OPTION]... [COMMAND]
Show and set the name of the machine.

  status            the name, the system, and the kernel, as without a command
  hostname [NAME]   show the name, or set it; also set-hostname NAME

      --static      only the name of /etc/hostname, which lasts
      --transient   only the name that the kernel has until the next start
      --json=FORM   JSON: short, pretty, or off
  -j                --json=pretty on a terminal, else --json=short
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
        Spec::new("json", None, Arg::Required),
        Spec::short_only("j", 'j'),
        Spec::new("no-ask-password", None, Arg::Flag),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", None, Arg::Flag),
    ],
    foreign: &[(Spec::new("pretty", None, Arg::Flag), KEPT)],
    refused: &[
        ("icon-name", KEPT),
        ("chassis", KEPT),
        ("deployment", KEPT),
        ("location", KEPT),
        ("set-icon-name", KEPT),
        ("set-chassis", KEPT),
        ("set-deployment", KEPT),
        ("set-location", KEPT),
    ],
    verbs: &[("status", 0, 0), ("hostname", 0, 1), ("set-hostname", 1, 1)],
};
const KEPT: &str = "Breenix keeps only the name in /etc/hostname";

const FILE: &str = "/etc/hostname";

struct Machine {
    /// The name in the file, which each start gives to the kernel.
    fixed: String,
    now: String,
    boot: String,
    kernel: [String; 3],
    architecture: String,
    release: Release,
}

impl Machine {
    fn read() -> io::Result<Self> {
        let fields = bu_sys::system_fields()?.map(|field| field.to_string_lossy().into_owned());
        let [system, now, version, build, machine, _] = fields;
        let file = fs::read_to_string(FILE).unwrap_or_default();
        let name = file
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with('#'));
        Ok(Self {
            fixed: name.unwrap_or_default().into(),
            now,
            boot: fs::read_to_string("/run/breenix/boot-id")
                .unwrap_or_default()
                .trim()
                .into(),
            kernel: [system, version, build],
            architecture: match &*machine {
                "aarch64" => "arm64".into(),
                "x86_64" => "x86-64".into(),
                _ => machine,
            },
            release: Release::read(),
        })
    }

    fn status(&self) -> String {
        let [system, version, _] = &self.kernel;
        let differs = self.now != self.fixed;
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
                "Transient hostname",
                if differs {
                    self.now.clone()
                } else {
                    String::new()
                },
            ),
            ("Boot ID", self.boot.clone()),
            ("Operating System", self.release.get("PRETTY_NAME").into()),
            ("Kernel", format!("{system} {version}")),
            ("Architecture", self.architecture.clone()),
        ];
        let rows = rows.iter().filter(|(_, value)| !value.is_empty());
        let width = if differs { 18 } else { 16 };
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
        let lines = self
            .release
            .0
            .iter()
            .map(|(name, value)| Json::from(format!("{name}={value}")));
        let keys = [
            ("Hostname", text(&self.now)),
            ("StaticHostname", text(&self.fixed)),
            ("HostnameSource", text(source)),
            ("KernelName", text(system)),
            ("KernelRelease", text(version)),
            ("KernelVersion", text(build)),
            (
                "OperatingSystemPrettyName",
                text(self.release.get("PRETTY_NAME")),
            ),
            ("OperatingSystemHomeURL", text(self.release.get("HOME_URL"))),
            ("OperatingSystemReleaseData", Json::Array(lines.collect())),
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

/// Set the name of the file, of the kernel, or of both.
fn set(name: &str, fixed: bool, now: bool) -> ExitCode {
    let denied = |which: &str, e: io::Error| {
        let why = match e.kind() {
            ErrorKind::PermissionDenied => "Access denied: only root can set it".into(),
            _ => safe(&bu_sys::errno::reason(&e).to_string()),
        };
        bu_sys::eprintln!("Could not set {which} hostname: {why}");
        ExitCode::FAILURE
    };
    if fixed {
        if let Err(e) = publish(Path::new(FILE), format!("{name}\n").as_bytes()) {
            return denied("static", e);
        }
    }
    if now {
        if let Err(e) = bu_sys::set_hostname(name.as_bytes()) {
            return denied("transient", e);
        }
    }
    ExitCode::SUCCESS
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
    let (mut fixed, mut now, mut json) = (false, false, None);
    for (name, value) in &line.options {
        match (*name, &*value.to_string_lossy()) {
            ("static", _) => fixed = true,
            ("transient", _) => now = true,
            ("j", _) => json = Some(io::stdout().is_terminal()),
            ("json", value) => match form(value) {
                Ok(form) => json = form,
                Err(status) => return status,
            },
            _ => {}
        }
    }
    if let Some(name) = line.words.first().filter(|name| !good(name)) {
        let rule = "a name has letters, digits, hyphens, and periods, and at most 64 bytes";
        return wrong(format!(
            "Could not set hostname: Invalid hostname '{}': {rule}",
            safe(name)
        ));
    }
    if !bu_service::here() {
        return wrong(bu_service::stranger(PROGRAM.name));
    }
    if let Some(name) = line.words.first() {
        let both = fixed == now;
        return set(name, both || fixed, both || now);
    }
    let write = || {
        let machine = Machine::read()?;
        let text = match (line.verb, json) {
            ("hostname", _) if fixed && !now => safe(&machine.fixed) + "\n",
            ("hostname", _) => safe(&machine.now) + "\n",
            (_, Some(pretty)) => machine.json(pretty),
            _ => machine.status(),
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
        let machine = Machine {
            fixed: "web".into(),
            now: "web".into(),
            boot: String::new(),
            kernel: ["Breenix".into(), "6.12.0".into(), "#1".into()],
            architecture: "arm64".into(),
            release: Release::parse("PRETTY_NAME=\"A \\\"B\\\"\"\nID=x\n"),
        };
        let short = machine.json(false);
        assert!(
            short.starts_with(
                r#"{"Hostname":"web","StaticHostname":"web","HostnameSource":"static","#
            ),
            "{short}"
        );
        assert!(
            short.ends_with(":[\"PRETTY_NAME=A \\\"B\\\"\",\"ID=x\"],\"BootID\":null}\n"),
            "{short}"
        );
        let pretty = machine.json(true);
        assert!(
            pretty.starts_with("{\n\t\"Hostname\" : \"web\",\n"),
            "{pretty}"
        );
        assert!(
            pretty.ends_with(
                "[\n\t\t\"PRETTY_NAME=A \\\"B\\\"\",\n\t\t\"ID=x\"\n\t],\n\t\"BootID\" : null\n}\n"
            ),
            "{pretty}"
        );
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
}
