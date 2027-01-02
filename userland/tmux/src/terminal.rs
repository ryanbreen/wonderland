//! What `show-messages -T` tells of a terminal, and the keys that its entry names.
use crate::keys::{Base, Key};
pub use bu_mux::terminal::*;
use bu_terminfo::Capability;

/// The parts of an entry that `show-messages -T` lists, in its order.
const PARTS: &str = include_str!("capabilities.txt");

/// What features stand for in an entry.
const BY_FEATURE: [(&str, &str, &str); 25] = [
    ("", "Dsbp", "\x1b[?2004l"),
    ("", "Enbp", "\x1b[?2004h"),
    ("", "Dsfcs", "\x1b[?1004l"),
    ("", "Enfcs", "\x1b[?1004h"),
    ("", "tsl", "\x1b]0;"),
    ("", "fsl", "\x07"),
    ("ccolour", "Cr", "\x1b]112\x07"),
    ("ccolour", "Cs", "\x1b]12;%p1%s\x07"),
    ("clipboard", "Ms", "\x1b]52;%p1%s;%p2%s\x07"),
    ("cstyle", "Se", "\x1b[2 q"),
    ("cstyle", "Ss", "\x1b[%p1%d q"),
    (
        "hyperlinks",
        "Hls",
        "\x1b]8;%?%p1%l%tid=%p1%s%;;%p2%s\x1b\\",
    ),
    ("margins", "Clmg", "\x1b[s"),
    ("margins", "Cmg", "\x1b[%i%p1%d;%p2%ds"),
    ("margins", "Dsmg", "\x1b[?69l"),
    ("margins", "Enmg", "\x1b[?69h"),
    ("osc7", "Swd", "\x1b]7;"),
    ("overline", "Smol", "\x1b[53m"),
    ("rectfill", "Rect", ""),
    ("sixel", "Sxl", ""),
    ("strikethrough", "smxx", "\x1b[9m"),
    ("sync", "Sync", "\x1b[?2026%?%p1%{1}%-%tl%eh%;"),
    ("usstyle", "ol", "\x1b[59m"),
    ("usstyle", "Smulx", "\x1b[4:%p1%dm"),
    ("usstyle", "Setulc1", "\x1b[58:5:%p1%dm"),
];
const BY_COLORS: [(&str, &str, &str); 5] = [
    (
        "256",
        "setab",
        "\x1b[%?%p1%{8}%<%t4%p1%d%e%p1%{16}%<%t10%p1%{8}%-%d%e48;5;%p1%d%;m",
    ),
    (
        "256",
        "setaf",
        "\x1b[%?%p1%{8}%<%t3%p1%d%e%p1%{16}%<%t9%p1%{8}%-%d%e38;5;%p1%d%;m",
    ),
    ("RGB", "setrgbb", "\x1b[48;2;%p1%d;%p2%d;%p3%dm"),
    ("RGB", "setrgbf", "\x1b[38;2;%p1%d;%p2%d;%p3%dm"),
    (
        "usstyle",
        "Setulc",
        "\x1b[58:2:%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%d%;m",
    ),
];

/// Bytes with escapes for all that is not printed.
fn escaped(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| match byte {
            7 => "\\a".to_owned(),
            8 => "\\b".to_owned(),
            b'\t' => "\\t".to_owned(),
            b'\n' => "\\n".to_owned(),
            b'\r' => "\\r".to_owned(),
            b'\\' => "\\\\".to_owned(),
            b' '..=b'~' => char::from(byte).to_string(),
            _ => format!("\\{byte:03o}"),
        })
        .collect()
}

/// The keys of an entry whose sequences are not the usual ones.
const KEYS: [(&str, Base); 24] = [
    ("kcuu1", Base::Up),
    ("kcud1", Base::Down),
    ("kcub1", Base::Left),
    ("kcuf1", Base::Right),
    ("khome", Base::Home),
    ("kend", Base::End),
    ("kich1", Base::Insert),
    ("kdch1", Base::Delete),
    ("knp", Base::NPage),
    ("kpp", Base::PPage),
    ("kcbt", Base::BTab),
    ("kf1", Base::F(1)),
    ("kf2", Base::F(2)),
    ("kf3", Base::F(3)),
    ("kf4", Base::F(4)),
    ("kf5", Base::F(5)),
    ("kf6", Base::F(6)),
    ("kf7", Base::F(7)),
    ("kf8", Base::F(8)),
    ("kf9", Base::F(9)),
    ("kf10", Base::F(10)),
    ("kf11", Base::F(11)),
    ("kf12", Base::F(12)),
    ("kbs", Base::BSpace),
];

/// The keys of a terminal's entry that the decoder does not know anyway. A single byte is told apart there too.
pub fn keys(terminal: &Terminal) -> Vec<(Vec<u8>, Key)> {
    let text = |name: &str| terminal.entry.as_ref()?.text(name).map(<[u8]>::to_vec);
    let all = KEYS
        .iter()
        .filter_map(|&(name, base)| Some((text(name)?, Key::new(base))));
    all.filter(|(bytes, _)| {
        bytes.len() > 1 && !bytes.starts_with(b"\x1b[") && !bytes.starts_with(b"\x1bO")
    })
    .collect()
}

/// All parts of its entry, with what features and options add to it, and its flags.
pub fn parts(terminal: &Terminal) -> (u32, String) {
    let own = |name: &str| {
        terminal
            .overrides
            .iter()
            .rev()
            .find_map(|part| match part.strip_prefix(name)? {
                "" => Some(Some("")),
                "@" => Some(None),
                rest => rest.strip_prefix('=').map(Some),
            })
    };
    let mut told = terminal.told;
    if ["Tc", "RGB"]
        .iter()
        .any(|name| own(name).flatten().is_some())
    {
        told |= RGB;
    }
    if told & RGB != 0 {
        told |= COLORS_256;
    }
    let mut out = String::new();
    let mut automatic = true;
    for (at, name) in PARTS.split_whitespace().enumerate() {
        let entry = terminal
            .entry
            .as_ref()
            .and_then(|entry| entry.capability(name.as_bytes()));
        let feature = BY_FEATURE
            .iter()
            .chain(&BY_COLORS)
            .find(|(feature, known, _)| {
                *known == name && (feature.is_empty() || told & named(feature) != 0)
            });
        let functions = name
            .strip_prefix("kf")
            .is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_digit()));
        let off = functions && told & named("ignorefkeys") != 0;
        let is_flag = matches!(name, "am" | "AX" | "bce" | "RGB" | "Sxl" | "Tc" | "XT");
        let text = |bytes: &[u8]| format!("(string) {}", escaped(bytes));
        let value = match (own(name), &entry) {
            (Some(None), _) => None,
            (Some(Some(_)), _) if is_flag => Some("(flag) true".to_owned()),
            (Some(Some(value)), _) if matches!(name, "colors" | "U8") => {
                Some(format!("(number) {}", value.parse().unwrap_or(0)))
            }
            (Some(Some(value)), _) => Some(text(value.replace("\\E", "\x1b").as_bytes())),
            _ if name == "AX" && own("XT").flatten().is_some() => Some("(flag) true".to_owned()),
            (None, _) if name == "Sxl" && feature.is_some() => Some("(flag) true".to_owned()),
            (None, _) if feature.is_some() => feature.map(|(.., value)| text(value.as_bytes())),
            (None, Some(Capability::Text(Some(value)))) if !off => Some(text(value)),
            (None, Some(Capability::Number(Some(value)))) => Some(format!("(number) {value}")),
            (None, Some(Capability::Flag(true))) => Some("(flag) true".to_owned()),
            (None, Some(Capability::Flag(false))) if name == "bce" => {
                Some("(flag) false".to_owned())
            }
            _ => None,
        };
        if name == "am" && value.is_none() {
            automatic = false;
        }
        out += &format!(
            "{at:4}: {name}: {}\n",
            value.as_deref().unwrap_or("[missing]")
        );
    }
    let bits = [("256", 1), ("margins", 4), ("rectfill", 8), ("RGB", 16)];
    (
        bits.iter()
            .filter(|(feature, _)| told & named(feature) != 0)
            .fold(0x20 | if automatic { 0 } else { 2 }, |flags, (_, bit)| {
                flags | bit
            }),
        out,
    )
}
