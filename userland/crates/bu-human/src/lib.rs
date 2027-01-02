//! Display units for file utilities. Callers supply the environment and apply
//! explicit options last.
#![forbid(unsafe_code)]
use bu_messages::{raw, tr, Message};
use bu_nls::{numbers, Numbers};
use std::ffi::OsStr;

pub use bu_fmt::{BlockSize, Scale};

/// The units of a listing, and whether an apostrophe before them asks for
/// marks between the groups of digits.
#[derive(Clone, Debug, PartialEq)]
pub struct Units {
    pub size: BlockSize,
    is_grouped: bool,
}
impl From<BlockSize> for Units {
    fn from(size: BlockSize) -> Self {
        Self {
            size,
            is_grouped: false,
        }
    }
}
impl Units {
    /// The same as `parse`, for a listing.
    fn parse(spec: &str) -> Option<Self> {
        let size = parse(spec)?;
        Some(Self {
            size,
            is_grouped: spec.starts_with('\''),
        })
    }
    /// How the locale writes numbers, if that matters here.
    pub fn numbers(&self) -> Numbers {
        if self.is_grouped || matches!(self.size, BlockSize::Human(_)) {
            Numbers::current()
        } else {
            numbers::C.clone()
        }
    }
    /// Write a count of files, which has no unit but in the human forms.
    pub fn count(&self, files: u128, numbers: &Numbers) -> Vec<u8> {
        match self.size {
            BlockSize::Human(_) => self.format(files, numbers),
            _ => numbers
                .localize(files.to_string().as_bytes(), self.is_grouped)
                .into_owned(),
        }
    }
    pub fn format(&self, bytes: u128, numbers: &Numbers) -> Vec<u8> {
        let text = self.size.format(bytes);
        numbers
            .localize(text.as_bytes(), self.is_grouped)
            .into_owned()
    }
}

/// Parse a --block-size operand. Preserve a bare unit as a display label.
/// Convert base-prefixed counts before handing unit arithmetic to bu-fmt.
pub fn parse(spec: &str) -> Option<BlockSize> {
    let spec = spec.strip_prefix('\'').unwrap_or(spec);
    if spec.is_empty() {
        return None;
    }
    if "human-readable".starts_with(spec) {
        return Some(BlockSize::Human(Scale::Iec));
    }
    if "si".starts_with(spec) {
        return Some(BlockSize::Human(Scale::Si));
    }
    let spec = spec.trim_start();
    if spec.starts_with('\'') {
        return None;
    }
    // GNU accepts lowercase m, g and t even after a count. Only the
    // prefix changes case, so mB and miB retain distinct scales and labels.
    let mut normalized;
    let spec = if let Some(index) = spec.find(['m', 'g', 't']) {
        normalized = spec.to_owned();
        normalized[index..=index].make_ascii_uppercase();
        normalized.as_str()
    } else {
        spec
    };
    let unsigned = spec.strip_prefix('+').unwrap_or(spec);
    if unsigned.starts_with('0') {
        let (digits, radix) = match unsigned
            .strip_prefix("0x")
            .or_else(|| unsigned.strip_prefix("0X"))
        {
            Some(hex) => (hex, 16),
            None => (unsigned, 8),
        };
        let end = digits
            .find(|c: char| !c.is_digit(radix))
            .unwrap_or(digits.len());
        let count = u128::from_str_radix(&digits[..end], radix).ok()?;
        if digits[end..].starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        return BlockSize::parse(&format!("{count}{}", &digits[end..]));
    }
    if unsigned.starts_with(|c: char| c.is_ascii_digit()) {
        return BlockSize::parse(unsigned);
    }
    BlockSize::parse(match spec {
        "KB" => "kB",
        "k" => "K",
        "kiB" => "KiB",
        other => other,
    })
}

/// Parse the size that `option` was given. The error is the whole message.
/// GNU has no blocks of 512 bytes (b), R, or Q here, and no size of 2^64 or more.
pub fn size(option: &'static str, value: &OsStr) -> Result<Units, Message> {
    let text = value.to_str().unwrap_or("?");
    // The originals write the value of this option as it is.
    let shown = raw(&*value.to_string_lossy());
    let count = text.trim_start_matches(['\'', ' ', '+']);
    let hexadecimal = count.strip_prefix("0x").or(count.strip_prefix("0X"));
    // A number that starts with 0 is octal or, after 0x, hexadecimal.
    let (number, radix) = match hexadecimal {
        Some(number) => (number, 16),
        None if count.starts_with('0') => (count, 8),
        None => (count, 10),
    };
    let unit = number.trim_start_matches(|c: char| c.is_digit(radix));
    let digits = &number[..number.len() - unit.len()];
    let known = !unit.starts_with(['b', 'R', 'Q']);
    let parsed = Units::parse(text).filter(|_| known);
    let large =
        |units: &Units| matches!(units.size, BlockSize::Fixed(n, _) if n.get() > u64::MAX.into());
    match parsed {
        Some(size) if !large(&size) => return Ok(size),
        Some(_) => return Err(tr!("%s%s argument '%s' too large", "", option, shown)),
        None => {}
    }
    let nothing = match digits {
        "" => !text
            .trim_start_matches('\'')
            .starts_with(|c: char| "EGKMPTYZ".contains(c.to_ascii_uppercase())),
        _ => !digits.contains(|c| c != '0'),
    };
    Err(if nothing {
        tr!("invalid %s%s argument '%s'", "", option, shown)
    } else if unit.is_empty() {
        tr!("%s%s argument '%s' too large", "", option, shown)
    } else {
        tr!("invalid suffix in %s%s argument '%s'", "", option, shown)
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Display {
    Df,
    Du,
    LsBlocks,
    /// The byte count in a long listing.
    FileSize,
}

impl Display {
    /// The first defined variable wins, even if malformed. A malformed
    /// setting uses the default units instead of consulting lower priorities.
    pub fn resolve<'a>(self, get: impl Fn(&'static str) -> Option<&'a str>) -> Units {
        let key = match self {
            Self::Df => "DF_BLOCK_SIZE",
            Self::Du => "DU_BLOCK_SIZE",
            Self::LsBlocks | Self::FileSize => "LS_BLOCK_SIZE",
        };
        let file = self == Self::FileSize;
        let setting = get(key).or_else(|| get("BLOCK_SIZE")).or_else(|| {
            if file {
                None
            } else {
                get("BLOCKSIZE")
            }
        });
        // Only an absent setting leaves the long listing in bytes.
        setting.and_then(Units::parse).unwrap_or_else(|| {
            let size = BlockSize::resolve(
                None,
                None,
                None,
                get("POSIXLY_CORRECT").is_some(),
                file && setting.is_none(),
            )
            .expect("built-in block size");
            size.into()
        })
    }
}
