//! The text in front of a login prompt: issue(5) files with the escapes
//! agetty(8) defines, and the prompt itself.
use super::root;
use bu_sys::NetworkInterface;
use bu_utmp::{date, zone};
use std::{
    fs::{self, File},
    io::Read,
    net::IpAddr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// What an untrusted or runaway file can add to the screen.
const LIMIT: u64 = 64 * 1024;

/// A file's bytes, or those of the files in a directory whose names end in
/// `suffix`, in version order. Missing and unreadable files are empty.
pub fn files(path: &Path, suffix: &str) -> Vec<u8> {
    if !path.is_dir() {
        let mut data = Vec::new();
        // Opening a FIFO or a device would wait.
        if path.is_file() {
            let _ = File::open(path).and_then(|f| f.take(LIMIT).read_to_end(&mut data));
        }
        return data;
    }
    let mut names: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().as_bytes().to_vec())
        .filter(|name| name.ends_with(suffix.as_bytes()) && !name.starts_with(b"."))
        .collect();
    names.sort_by_key(|name| version(name));
    names
        .iter()
        .map(|name| path.join(std::ffi::OsStr::from_bytes(name)))
        .filter(|file| !file.is_dir())
        .flat_map(|file| files(&file, suffix))
        .take(LIMIT as usize)
        .collect()
}
/// Runs of digits compare by value, other bytes by themselves.
fn version(name: &[u8]) -> Vec<(u64, u8)> {
    name.chunk_by(|a, b| a.is_ascii_digit() && b.is_ascii_digit())
        .map(|run| match std::str::from_utf8(run).map(str::parse) {
            Ok(Ok(number)) => (number, 0),
            _ => (0, run[0]),
        })
        .collect()
}

/// The default sources. A directory adds to /etc/issue, so without that file
/// it is ignored.
pub fn sources() -> Vec<PathBuf> {
    let mut all = Vec::new();
    for dir in ["etc", "run", "usr/lib"] {
        let file = root().join(dir).join("issue");
        if dir != "etc" || file.exists() {
            all.extend([file, root().join(dir).join("issue.d")]);
        }
    }
    all
}

fn node() -> Vec<u8> {
    let fields = bu_sys::system_fields();
    fields.map(|f| f[1].as_bytes().to_vec()).unwrap_or_default()
}

/// `HOST login: `.
pub fn prompt(host: bool, long: bool) -> Vec<u8> {
    let node = node();
    if !host {
        return b"login: ".to_vec();
    }
    // A Breenix system without a name of its own shows the system's.
    if cfg!(target_os = "breenix") && (node.is_empty() || node == b"breenix") {
        return b"Breenix login: ".to_vec();
    }
    let short = node.split(|&b| b == b'.').next().unwrap_or_default();
    [if long { &node } else { short }, b" login: "].concat()
}

/// What the escapes say about this line.
pub struct Line<'a> {
    pub tty: &'a [u8],
    pub baud: Option<u32>,
}

pub fn expand(text: &[u8], line: &Line<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let Some((&code, after)) = rest.split_first() else {
            out.push(byte);
            break;
        };
        rest = after;
        let mut argument = None;
        if matches!(code, b'4' | b'6' | b'e' | b'S') && rest.first() == Some(&b'{') {
            // Without its closing brace a name takes the rest of the text and
            // counts as none.
            let end = rest.iter().position(|&b| b == b'}');
            argument = end.map(|end| &rest[1..end]);
            rest = end.map_or(&[], |end| &rest[end + 1..]);
        }
        escape(&mut out, code, argument, line);
    }
    out
}

fn escape(out: &mut Vec<u8>, code: u8, argument: Option<&[u8]>, line: &Line<'_>) {
    let system = |index: usize| {
        let fields = bu_sys::system_fields();
        fields
            .map(|f| f[index].as_bytes().to_vec())
            .unwrap_or_default()
    };
    let now = bu_utmp::now();
    let text = match code {
        b'4' | b'6' => ip(code == b'6', argument),
        b'b' => line.baud.map(|b| b.to_string()).unwrap_or_default().into(),
        b'd' => date(&zone(), now, "%a %b %e  %Y").into(),
        b't' => date(&zone(), now, "%H:%M:%S").into(),
        b'e' => argument.map_or_else(|| b"\x1b".to_vec(), colour),
        b's' => system(0),
        b'n' => system(1),
        b'r' => system(2),
        b'v' => system(3),
        b'm' => system(4),
        b'S' => release(argument),
        b'l' => line.tty.to_vec(),
        b'o' | b'O' => domain(code == b'O'),
        b'u' | b'U' => users(code == b'U'),
        other => vec![other],
    };
    out.extend(text);
}

/// The first address of the interface with this name, whatever its state.
/// Without a name, the first address of an interface that is up, but for the
/// loopback interface.
fn ip(six: bool, interface: Option<&[u8]>) -> Vec<u8> {
    let all = bu_sys::network_interfaces().unwrap_or_default();
    address(&all, six, interface)
        .map(|ip| ip.to_string().into_bytes())
        .unwrap_or_default()
}
fn address(all: &[NetworkInterface], six: bool, name: Option<&[u8]>) -> Option<IpAddr> {
    all.iter()
        .filter(|entry| match name {
            Some(name) => entry.name.as_bytes() == name,
            None => entry.up && !entry.loopback,
        })
        .map(|entry| entry.address)
        .find(|address| address.is_ipv6() == six)
}

/// agetty(8) names the ECMA-48 select graphic rendition parameters.
fn colour(name: &[u8]) -> Vec<u8> {
    const NAMES: [(&str, &str); 23] = [
        ("black", "30"),
        ("blink", "5"),
        ("blue", "34"),
        ("bold", "1"),
        ("brown", "33"),
        ("cyan", "36"),
        ("darkgray", "1;30"),
        ("gray", "37"),
        ("green", "32"),
        ("halfbright", "2"),
        ("lightblue", "1;34"),
        ("lightcyan", "1;36"),
        ("lightgray", "37"),
        ("lightgreen", "1;32"),
        ("lightmagenta", "1;35"),
        ("lightred", "1;31"),
        ("magenta", "35"),
        ("red", "31"),
        ("reset", "0"),
        ("reverse", "7"),
        ("white", "1;37"),
        ("yellow", "1;33"),
        ("underline", "4"),
    ];
    NAMES
        .iter()
        .find(|(known, _)| known.as_bytes() == name)
        .map(|(_, code)| format!("\x1b[{code}m").into_bytes())
        .unwrap_or_default()
}

/// One os-release(5) variable, PRETTY_NAME by default.
fn release(variable: Option<&[u8]>) -> Vec<u8> {
    let text = ["etc/os-release", "usr/lib/os-release"]
        .into_iter()
        .map(|path| files(&root().join(path), ""))
        .find(|text| !text.is_empty())
        .unwrap_or_default();
    let key = variable.unwrap_or(b"PRETTY_NAME");
    let value = text
        .split(|&b| b == b'\n')
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(b"="));
    match value {
        Some(value) => {
            let quoted = |q: &[u8]| value.strip_prefix(q)?.strip_suffix(q);
            let value = quoted(b"\"").or_else(|| quoted(b"'")).unwrap_or(value);
            // ANSI_COLOR holds the parameters, not the sequence.
            if key == b"ANSI_COLOR" {
                return [b"\x1b[", value, b"m"].concat();
            }
            value.to_vec()
        }
        None if variable.is_none() => bu_sys::system_fields()
            .map(|fields| fields[0].as_bytes().to_vec())
            .unwrap_or_default(),
        None => Vec::new(),
    }
}

fn domain(dns: bool) -> Vec<u8> {
    if !dns {
        let name = files(&root().join("proc/sys/kernel/domainname"), "");
        let name = name.trim_ascii();
        return if name.is_empty() { b"(none)" } else { name }.to_vec();
    }
    let node = node();
    let dot = node.iter().position(|&b| b == b'.');
    dot.map_or_else(
        || b"unknown_domain".to_vec(),
        |dot| node[dot + 1..].to_vec(),
    )
}

fn users(words: bool) -> Vec<u8> {
    let records = bu_utmp::current(None).unwrap_or_default();
    let count = records.iter().filter(|r| r.active()).count();
    let unit = match (words, count) {
        // The reference leaves this space.
        (false, _) => " ",
        (true, 1) => " user",
        (true, _) => " users",
    };
    format!("{count}{unit}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_expand_and_other_bytes_stay() {
        let line = Line {
            tty: b"tty3",
            baud: Some(9600),
        };
        let got = expand(b"\xff \\l \\b \\e{red}x\\e{reset}\\e[1m \\\\ \\z\\", &line);
        assert_eq!(got, b"\xff tty3 9600 \x1b[31mx\x1b[0m\x1b[1m \\ z\\");
        assert_eq!(expand(b"[\\e{red]", &line), b"[\x1b");
    }

    /// The addresses and the answers of agetty 2.41.5 in a container with
    /// these interfaces.
    #[test]
    fn an_address_comes_from_the_interface_named() {
        let entry = |name: &str, up, address: &str| NetworkInterface {
            name: name.into(),
            up,
            loopback: name == "lo",
            address: address.parse().unwrap(),
            mask: address.parse().unwrap(),
        };
        let all = [
            entry("lo", true, "127.0.0.1"),
            entry("d2", false, "192.0.2.77"),
            entry("d0", true, "198.51.100.7"),
            entry("d1", true, "203.0.113.9"),
            entry("d1", true, "203.0.113.10"),
            entry("lo", true, "::1"),
            entry("d0", true, "2001:db8:1::7"),
            entry("d1", true, "2001:db8:2::9"),
        ];
        let shown = |six, name: Option<&str>| {
            address(&all, six, name.map(str::as_bytes)).map(|ip| ip.to_string())
        };
        for (six, name, expected) in [
            (false, None, Some("198.51.100.7")),
            (true, None, Some("2001:db8:1::7")),
            (false, Some("d1"), Some("203.0.113.9")),
            (true, Some("d1"), Some("2001:db8:2::9")),
            (false, Some("d2"), Some("192.0.2.77")),
            (false, Some("lo"), Some("127.0.0.1")),
            (true, Some("lo"), Some("::1")),
            (true, Some("d2"), None),
            (false, Some("nosuch"), None),
            (false, Some(""), None),
        ] {
            assert_eq!(shown(six, name).as_deref(), expected, "{six} {name:?}");
        }
        assert_eq!(address(&all[..2], false, None), None);
    }

    #[test]
    fn directories_are_read_in_version_order() {
        let dir = std::env::temp_dir().join(format!("bu-login-issue-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in ["10.issue", "9.issue", "a.txt", ".h.issue"] {
            fs::write(dir.join(name), name).unwrap();
        }
        assert_eq!(files(&dir, ".issue"), b"9.issue10.issue");
        fs::remove_dir_all(dir).unwrap();
    }
}
