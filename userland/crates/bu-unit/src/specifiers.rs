//! What the `%` words of unit files stand for, by "SPECIFIERS" of systemd.unit(5).
use crate::{unescape, variable, Name, FILE};
use bu_sys::below::Below;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// No such word, or none in this section.
    Unknown,
    /// The system does not say it.
    Unresolved,
}

/// Where a unit is, and whose it is.
pub struct Place<'a> {
    pub root: &'a Path,
    /// It is of the manager of a user, not of the system.
    pub user: bool,
    pub file: Option<&'a Path>,
}

/// `text` with its words replaced as `[Install]` has them. `who` are the number and the name of
/// the user, if they are known.
pub fn expand(text: &str, name: &Name, root: &Path, who: (u32, &str)) -> Result<String, Bad> {
    replace(text, |word| basic(word, name, root, who))
}

/// The same for the other sections, which have more words.
pub fn resolve(text: &str, name: &Name, place: &Place) -> Result<String, Bad> {
    if !text.contains('%') {
        return Ok(text.into());
    }
    let user = place.user;
    let uid = if user { bu_sys::user_ids().1 } else { 0 };
    let account = bu_sys::accounts::Table::Users.name_of(uid);
    let account = match account {
        Some(name) => String::from_utf8_lossy(&name).into_owned(),
        None if uid == 0 => "root".into(),
        None => uid.to_string(),
    };
    let plain = |part: &str| {
        let bytes = unescape(part).ok_or(Bad::Unresolved)?;
        String::from_utf8(bytes).map_err(|_| Bad::Unresolved)
    };
    let shown = |path: PathBuf| path.to_string_lossy().into_owned();
    // A folder of the system, or a variable of the user with what stands for it below the home.
    let folder = |system: &str, set: &str, below: &str| {
        if !user {
            return Ok(system.to_owned());
        }
        let own = variable(set).or_else(|| Some(variable("HOME")?.join(below)));
        own.map(shown).ok_or(Bad::Unresolved)
    };
    let runtime = || match variable("XDG_RUNTIME_DIR") {
        _ if !user => Ok("/run".to_owned()),
        Some(dir) => Ok(shown(dir)),
        None => Err(Bad::Unresolved),
    };
    let temporary = |usual: &str| {
        let set = ["TMPDIR", "TEMP", "TMP"]
            .iter()
            .find_map(|name| variable(name));
        set.map_or_else(|| usual.into(), shown)
    };
    let file = |file: Option<&Path>| file.map(|file| shown(file.into())).unwrap_or_default();
    replace(text, |word| {
        Ok(match word {
            'A' => release(place.root, "IMAGE_VERSION"),
            'M' => release(place.root, "IMAGE_ID"),
            'P' => plain(name.prefix())?,
            'I' => plain(name.instance().unwrap_or_default())?,
            'J' => plain(name.last())?,
            'f' => {
                let path = plain(name.instance().unwrap_or(name.prefix()))?;
                format!("/{}", path.trim_start_matches('/'))
            }
            'y' => file(place.file),
            'Y' => file(place.file.and_then(Path::parent)),
            'd' => format!("{}/credentials/{name}", runtime()?),
            't' => runtime()?,
            'D' => folder("/usr/share", "XDG_DATA_HOME", ".local/share")?,
            'S' => folder("/var/lib", "XDG_STATE_HOME", ".local/state")?,
            'C' => folder("/var/cache", "XDG_CACHE_HOME", ".cache")?,
            'E' => folder("/etc", "XDG_CONFIG_HOME", ".config")?,
            'L' if user => folder("", "XDG_STATE_HOME", ".local/state")? + "/log",
            'L' => "/var/log".into(),
            'T' => temporary("/tmp"),
            'V' => temporary("/var/tmp"),
            'h' if user => variable("HOME").map(shown).ok_or(Bad::Unresolved)?,
            'h' => "/root".into(),
            's' => shell(place.root, uid).unwrap_or_else(|| "/bin/sh".into()),
            word => return basic(word, name, place.root, (uid, &account)),
        })
    })
}

/// The text of a file of the system.
fn read(root: &Path, file: &str) -> Option<String> {
    let bytes = Below::new(root).ok()?.read(Path::new(file), FILE).ok()?;
    String::from_utf8(bytes).ok()
}

/// The shell of an account.
fn shell(root: &Path, uid: u32) -> Option<String> {
    let table = read(root, "etc/passwd")?;
    let line = table.lines().find_map(|line| {
        let fields: Vec<_> = line.split(':').collect();
        let own = fields.get(2)?.parse() == Ok(uid);
        fields
            .get(6)
            .filter(|_| own)
            .map(|shell| (*shell).to_owned())
    });
    line.filter(|shell| !shell.is_empty())
}

fn replace(text: &str, word: impl Fn(char) -> Result<String, Bad>) -> Result<String, Bad> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            None | Some('%') => out.push('%'),
            Some(letter) => out += &word(letter)?,
        }
    }
    Ok(out)
}

/// The words that every section has.
fn basic(word: char, name: &Name, root: &Path, who: (u32, &str)) -> Result<String, Bad> {
    Ok(match word {
        'i' => name.instance().unwrap_or_default().into(),
        'j' => name.last().into(),
        'n' => name.as_str().into(),
        'N' => name.stem().into(),
        'p' => name.prefix().into(),
        'a' => architecture()?,
        'b' => {
            let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id");
            id.map_err(|_| Bad::Unresolved)?.trim().replace('-', "")
        }
        'm' => machine(root).ok_or(Bad::Unresolved)?,
        'H' => system(1)?,
        'l' => {
            let host = system(1)?;
            host.split('.').next().unwrap_or_default().to_owned()
        }
        'q' => match setting(
            &read(root, "etc/machine-info").unwrap_or_default(),
            "PRETTY_HOSTNAME",
        ) {
            Some(pretty) if !pretty.is_empty() => pretty,
            _ => system(1)?,
        },
        'v' => system(2)?,
        'g' | 'u' => who.1.into(),
        'G' | 'U' => who.0.to_string(),
        'B' => release(root, "BUILD_ID"),
        'o' => release(root, "ID"),
        'w' => release(root, "VERSION_ID"),
        'W' => release(root, "VARIANT_ID"),
        _ => return Err(Bad::Unknown),
    })
}

fn system(field: usize) -> Result<String, Bad> {
    let fields = bu_sys::system_fields().map_err(|_| Bad::Unresolved)?;
    Ok(fields[field].to_string_lossy().into_owned())
}

/// The names that ConditionArchitecture= has.
fn architecture() -> Result<String, Bad> {
    let machine = system(4)?;
    Ok(match &*machine {
        "aarch64" => "arm64".into(),
        "x86_64" => "x86-64".into(),
        "i386" | "i486" | "i586" | "i686" => "x86".into(),
        _ => machine,
    })
}

fn machine(root: &Path) -> Option<String> {
    let id = read(root, "etc/machine-id")?;
    let id = id.trim();
    let fine = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    fine.then(|| id.to_owned())
}

/// A field of os-release(5), or nothing.
fn release(root: &Path, field: &str) -> String {
    let file = ["etc/os-release", "usr/lib/os-release"];
    let there = file.iter().find_map(|file| read(root, file));
    there
        .and_then(|text| setting(&text, field))
        .unwrap_or_default()
}

/// The value of a line `KEY=VALUE`.
fn setting(text: &str, field: &str) -> Option<String> {
    let line = text.lines().rev().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key == field).then_some(value)
    });
    line.map(|line| line.trim().trim_matches(['"', '\'']).to_owned())
}
