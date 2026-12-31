//! What the `%` words of an `[Install]` section stand for, by "SPECIFIERS" of systemd.unit(5).
use crate::Name;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// No such word, or none in this section.
    Unknown,
    /// The system does not say it.
    Unresolved,
}

/// `text` with its words replaced. `who` are the number and the name of the user, if they are known.
pub fn expand(text: &str, name: &Name, root: &Path, who: (u32, &str)) -> Result<String, Bad> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(word) = chars.next() else {
            out.push('%');
            break;
        };
        out += &match word {
            '%' => "%".into(),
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
            'l' | 'q' => {
                let host = system(1)?;
                host.split('.').next().unwrap_or_default().to_owned()
            }
            'v' => system(2)?,
            'g' | 'u' => who.1.into(),
            'G' | 'U' => who.0.to_string(),
            'B' => release(root, "BUILD_ID"),
            'o' => release(root, "ID"),
            'w' => release(root, "VERSION_ID"),
            'W' => release(root, "VARIANT_ID"),
            _ => return Err(Bad::Unknown),
        };
    }
    Ok(out)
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
    let id = std::fs::read_to_string(root.join("etc/machine-id")).ok()?;
    let id = id.trim();
    let fine = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    fine.then(|| id.to_owned())
}

/// A field of os-release(5), or nothing.
fn release(root: &Path, field: &str) -> String {
    let read = |file: &str| std::fs::read_to_string(root.join(file)).ok();
    let text = read("etc/os-release")
        .or_else(|| read("usr/lib/os-release"))
        .unwrap_or_default();
    let line = text.lines().rev().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key == field).then_some(value)
    });
    line.unwrap_or_default()
        .trim_matches(['"', '\''])
        .to_owned()
}
