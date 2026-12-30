//! How a path is shown, with the colors of LS_COLORS or without.
use super::filter::Facts;
use bu_color::Colors;
use bu_ignore::walk::{Found, Kind};
use std::borrow::Cow;

pub struct Palette {
    colors: Colors,
    folder: Vec<u8>,
}

/// The numbers of a color code in a fixed order, each once: styles, background, and foreground.
/// None if there is something that is no color.
fn code(raw: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut styles = [false; 10];
    let mut grounds = [const { String::new() }; 2];
    let mut parts = text.split(';');
    while let Some(part) = parts.next() {
        let number: u8 = part.parse().ok()?;
        match number {
            0 => (styles, grounds) = Default::default(),
            1..=9 => styles[usize::from(number)] = true,
            22 => (styles[1], styles[2]) = (false, false),
            23..=25 | 27..=29 => {
                let style = usize::from(number - 20);
                styles[style] = false;
                styles[6] &= style != 5;
            }
            30..=37 | 40..=47 => grounds[usize::from(number / 10 != 4)] = number.to_string(),
            90..=97 => grounds[1] = format!("38;5;{}", number - 82),
            100..=107 => grounds[0] = format!("48;5;{}", number - 92),
            39 => grounds[1].clear(),
            49 => grounds[0].clear(),
            38 | 48 => {
                let count = match parts.next()? {
                    "5" => 1,
                    "2" => 3,
                    _ => return None,
                };
                let mut ground = format!("{number};{}", if count == 1 { 5 } else { 2 });
                for _ in 0..count {
                    let value: u8 = parts.next()?.parse().ok()?;
                    ground += &format!(";{value}");
                }
                grounds[usize::from(number == 38)] = ground;
            }
            _ => return None,
        }
    }
    let styles = (1..10).filter(|&style| styles[style]).map(|style| style.to_string());
    let all: Vec<String> = styles.chain(grounds.into_iter().filter(|g| !g.is_empty())).collect();
    Some(all.join(";").into_bytes())
}

fn paint(out: &mut Vec<u8>, code: &[u8], text: &[u8]) {
    if code.is_empty() {
        return out.extend_from_slice(text);
    }
    for part in [b"\x1b[", code, b"m", text, b"\x1b[0m"] {
        out.extend_from_slice(part);
    }
}

impl Palette {
    /// The colors that LS_COLORS names, without the entries that make no sense, and else those
    /// that ls has.
    pub fn new() -> Option<Self> {
        let spec = std::env::var("LS_COLORS").unwrap_or_default();
        let good = |entry: &&str| Colors::parse(entry).is_ok();
        let spec: Vec<&str> = spec.split(':').filter(good).collect();
        let colors = Colors::parse(&spec.join(":")).ok()?;
        let folder = code(colors.get("di")?).unwrap_or_default();
        Some(Self { colors, folder })
    }

    fn of(&self, found: &Found, facts: Option<Facts>) -> Vec<u8> {
        let name = &found.path[found.name..];
        let set = |key: &str| self.colors.is_set(key);
        let ask = || facts.or_else(|| Facts::of(found)).map_or((0, 0), |f| (f.mode, f.links));
        let kind = match found.kind {
            Kind::Link => {
                let broken = || std::fs::metadata(std::path::Path::new(found.whole())).is_err();
                if set("or") && broken() { "or" } else { "ln" }
            }
            Kind::Folder => match ask().0 {
                mode if mode & 0o1002 == 0o1002 && set("tw") => "tw",
                mode if mode & 0o002 != 0 && set("ow") => "ow",
                mode if mode & 0o1000 != 0 && set("st") => "st",
                _ => "di",
            },
            Kind::File => match ask() {
                (mode, _) if mode & 0o4000 != 0 && set("su") => "su",
                (mode, _) if mode & 0o2000 != 0 && set("sg") => "sg",
                (mode, _) if mode & 0o111 != 0 => "ex",
                (_, links) if links > 1 && set("mh") => "mh",
                _ => "fi",
            },
            Kind::Other => match ask().0 & 0o170000 {
                0o140000 => "so",
                0o010000 => "pi",
                0o060000 => "bd",
                _ => "cd",
            },
        };
        let raw = self.colors.for_name(kind, name);
        let raw = raw.or_else(|| self.colors.get("no").filter(|_| kind == "fi"));
        raw.and_then(code).unwrap_or_default()
    }
}

/// PATH with SEPARATOR where a slash is.
pub fn separated<'a>(path: &'a [u8], separator: Option<&[u8]>) -> Cow<'a, [u8]> {
    let Some(separator) = separator.filter(|_| path.contains(&b'/')) else {
        return path.into();
    };
    path.split(|&b| b == b'/').collect::<Vec<_>>().join(separator).into()
}

/// Add the path of FOUND to OUT. A folder has a slash at the end.
pub fn show(
    out: &mut Vec<u8>,
    found: &Found,
    facts: Option<Facts>,
    palette: Option<&Palette>,
    separator: Option<&[u8]>,
) {
    let slash = separator.unwrap_or(b"/");
    let folder = found.kind == Kind::Folder;
    let Some(palette) = palette else {
        out.extend_from_slice(&separated(found.path, separator));
        if folder {
            out.extend_from_slice(slash);
        }
        return;
    };
    let (above, name) = found.path.split_at(found.name);
    if !above.is_empty() {
        paint(out, &palette.folder, &separated(above, separator));
    }
    paint(out, &palette.of(found, facts), name);
    if folder {
        paint(out, &palette.folder, slash);
    }
}

#[cfg(test)]
mod tests {
    use super::code;

    #[test]
    fn codes_are_put_in_order() {
        for (raw, want) in [
            ("01;34", Some("1;34")),
            ("1;32;45", Some("1;45;32")),
            ("38;5;200;48;5;3", Some("48;5;3;38;5;200")),
            ("38;2;1;2;3", Some("38;2;1;2;3")),
            ("90", Some("38;5;8")),
            ("100;97", Some("48;5;8;38;5;15")),
            ("1;1;34;1", Some("1;34")),
            ("22;34", Some("34")),
            ("0", Some("")),
            ("", None),
            (";34", None),
            ("38;5", None),
            ("256", None),
            ("x", None),
        ] {
            let made = code(raw.as_bytes());
            assert_eq!(made.as_deref(), want.map(str::as_bytes), "{raw}");
        }
    }
}
