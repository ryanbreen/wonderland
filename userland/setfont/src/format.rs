//! The console font in setfont(8)'s files. bu-psf reads and writes the PSF
//! container. Slot counts, row limits, and single u16 keys are those of
//! Breenix's console.
use crate::common::{self, wanted, Work, REFUSED};
use bu_confont::{Report, DATA, FONT};
use bu_psf::{Fault, Form};
use bu_vt::font::Font;
use std::ffi::OsStr;

// Noto has no exportable bitmap. Our reset record carries little-endian
// (Unicode, slot) pairs so a backup from the boot console is reloadable.
const BUILTIN: &[u8] = b"Breenix-Noto-1\n";
/// The status to exit with, and why.
type Bad = (u8, &'static str);
const INVALID: Bad = (DATA, "invalid font");
const UNSUPPORTED: Bad = (
    REFUSED,
    "the console takes fonts 8 pixels wide and up to 32 high, with 256 or 512 glyphs",
);
const BAD_MAP: Bad = (DATA, "invalid Unicode map");
type Result<T> = std::result::Result<T, Bad>;

/// The fonts that setfont has built in.
const FONTS: [(&str, &[u8]); 2] = [
    ("breen-8x12", include_bytes!("../fonts/breen-8x12.psf")),
    ("breen-8x16", include_bytes!("../fonts/breen-8x16.psf")),
];

/// Why the console cannot do what the command line asks for.
pub fn refusal(work: &Work) -> Option<&'static str> {
    let asked = [
        (
            wanted(&work.screen_map).is_some(),
            "the console has no byte map",
        ),
        (
            work.double,
            "the font ioctl only accepts 8-pixel-wide glyphs",
        ),
        (work.size.is_some(), "code page files are not supported"),
        (work.verbose > 0, "option '-v' is not supported"),
        (work.fonts.len() > 1, "the console takes one font"),
    ];
    let mut asked = asked.into_iter();
    asked.find_map(|(asked, reason)| asked.then_some(reason))
}

/// The font `name`: a file, one that comes with the system, or one built in.
pub fn load(name: &OsStr, report: &mut Report<'_>) -> std::result::Result<Font, u8> {
    let bare = name.to_str().map(|n| n.strip_suffix(".psf").unwrap_or(n));
    let built_in = FONTS.iter().find(|(font, _)| Some(*font) == bare);
    let font = match built_in {
        Some((_, data)) if FONT.find(name).is_none() => decode(data),
        _ => decode(&common::read(&common::find(name, report)?, name, report)?),
    };
    font.map_err(|(status, reason)| {
        let name = name.to_string_lossy();
        report.say(format_args!("{name}: {reason}"));
        status
    })
}

/// Give `font` the map that -u asks for: `pairs`, or no map for `none`. Without
/// -u, or with a map that is empty and so is not loaded, it keeps its own.
pub fn choose_map(font: &mut Font, work: &Work, pairs: Option<Vec<[u16; 2]>>) {
    let none = work.unicode_map.is_some() && wanted(&work.unicode_map).is_none();
    if let Some(pairs) = pairs.or_else(|| none.then(Vec::new)) {
        font.map = pairs;
    }
}

fn validate(mut map: Vec<[u16; 2]>, slots: usize) -> Result<Vec<[u16; 2]>> {
    map.sort_unstable();
    if map.len() > u16::MAX as usize
        || map.iter().any(|p| p[1] as usize >= slots)
        || map.windows(2).any(|p| p[0][0] == p[1][0])
    {
        return Err(BAD_MAP);
    }
    Ok(map)
}

pub fn decode(data: &[u8]) -> Result<Font> {
    if let Some(pairs) = data.strip_prefix(BUILTIN) {
        if pairs.len() % 4 != 0 {
            return Err(BAD_MAP);
        }
        let map = pairs
            .chunks_exact(4)
            .map(|p| {
                [
                    u16::from_le_bytes([p[0], p[1]]),
                    u16::from_le_bytes([p[2], p[3]]),
                ]
            })
            .collect();
        return Ok(Font {
            map: validate(map, 512)?,
            ..Font::default()
        });
    }
    let font = match bu_psf::decode(data) {
        Ok(font) => font,
        // No header: 256 bare glyphs.
        Err(Fault::Magic) if !data.is_empty() && data.len() % 256 == 0 => bu_psf::Font {
            form: Form::One,
            width: 8,
            height: (data.len() / 256) as u32,
            size: data.len() / 256,
            glyphs: data.to_vec(),
            count: 256,
            table: None,
        },
        Err(Fault::Short | Fault::Encoding | Fault::Trailing) => return Err(BAD_MAP),
        Err(_) => return Err(INVALID),
    };
    if font.width != 8
        || font.size != font.height as usize
        || !matches!(font.count, 256 | 512)
        || !(1..=32).contains(&font.size)
    {
        return Err(UNSUPPORTED);
    }
    let mut rows = vec![[0; 32]; font.count];
    for (slot, glyph) in rows.iter_mut().zip(font.glyphs.chunks_exact(font.size)) {
        slot[..font.size].copy_from_slice(glyph);
    }
    Ok(Font {
        rows,
        height: font.height as u16,
        map: font.table.as_ref().map(common::pairs).unwrap_or_default(),
    })
}

pub fn encode(font: &Font, full: bool) -> Result<Vec<u8>> {
    let pairs = if full { font.map.as_slice() } else { &[] };
    if font.rows.is_empty() {
        let mut out = BUILTIN.to_vec();
        for pair in pairs {
            for value in pair {
                out.extend(value.to_le_bytes());
            }
        }
        return Ok(out);
    }
    let mut table = (!pairs.is_empty()).then(|| vec![Vec::new(); font.rows.len()]);
    for &[u, pos] in pairs {
        char::from_u32(u.into()).ok_or(BAD_MAP)?;
        table
            .iter_mut()
            .for_each(|t| t[pos as usize].push(vec![u.into()]));
    }
    let size = usize::from(font.height);
    let glyphs = font.rows.iter().flat_map(|row| &row[..size]).copied();
    Ok(bu_psf::encode(&bu_psf::Font {
        form: Form::Two,
        width: 8,
        height: font.height.into(),
        size,
        glyphs: glyphs.collect(),
        count: font.rows.len(),
        table,
    }))
}
