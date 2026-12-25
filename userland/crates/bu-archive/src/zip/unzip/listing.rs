//! The two listings, -l and -v. Columns, names of methods, and rounding are
//! those of captures.
use super::*;

/// The name that the long listing has for a member's method.
fn method(e: &Member) -> String {
    // §4.4.4: bits 1 and 2 say how hard the compressor tried.
    let effort = ['N', 'X', 'F', 'S'][usize::from(e.flags >> 1 & 3)];
    match e.method {
        0 => "Stored".into(),
        1 => "Shrunk".into(),
        n @ 2..=5 => format!("Reduce{}", n - 1),
        6 => "Implode".into(),
        7 => "Token".into(),
        8 => format!("Defl:{effort}"),
        9 => format!("Def64{effort}"),
        10 => "ImplDCL".into(),
        12 => "BZip2".into(),
        14 => "LZMA".into(),
        18 => "Terse".into(),
        19 => "IBMLZ77".into(),
        95 => "XZ".into(),
        97 => "WavPack".into(),
        98 => "PPMd".into(),
        n => format!("Unk:{n:03}"),
    }
}

/// How much smaller the data got, in tenths of a percent.
pub(super) fn saving(size: i128, packed: i128) -> i128 {
    let saved = 1000 * (size - packed);
    match size {
        0 => 0,
        _ => (2 * saved + saved.signum() * size) / (2 * size),
    }
}

/// The same in percent, rounded once more. unzip has always written the double of a
/// size without a sign, though other growth has one.
fn percent(size: u64, packed: u64) -> String {
    let tenths = saving(size.into(), packed.into());
    let percent = (tenths.abs() + 5) / 10;
    let sign = if tenths < 0 && percent != 100 {
        "-"
    } else {
        ""
    };
    format!("{sign}{percent}%")
}

/// A date that the archive has as such is shown as it is, even if there is
/// no such day.
fn date(e: &Member, zone: &Zone) -> String {
    let d = e.dos;
    let local = e.modified.and_then(|t| Timestamp::new(t, 0).ok());
    local
        .and_then(|t| zone.format(t, "%Y-%m-%d %H:%M").ok())
        .unwrap_or_else(|| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                1980 + (d >> 25),
                d >> 21 & 15,
                d >> 16 & 31,
                d >> 11 & 31,
                d >> 5 & 63
            )
        })
}

pub(super) fn list(o: &Options, talk: &mut Talk, survey: &Survey, places: &[usize]) -> Result<()> {
    let terminal = io::stdout().is_terminal();
    let long = o.mode == Mode::Verbose;
    let zone = zone();
    let framed = o.quiet < 2;
    if framed {
        let (heads, rules) = if long {
            (
                " Length   Method    Size  Cmpr    Date    Time   CRC-32   Name",
                "--------  ------  ------- ---- ---------- ----- --------  ----",
            )
        } else {
            (
                "  Length      Date    Time    Name",
                "---------  ---------- -----   ----",
            )
        };
        let (more, below) = match o.lower {
            0 => ("", ""),
            _ => (" (\"^\" ==> case", "   conversion)"),
        };
        writeln!(talk.out, "{heads}{more}\n{rules}{below}")?;
    }
    let (mut size, mut packed) = (0u64, 0u64);
    for f in places.iter().map(|&i| &survey.entries[i]) {
        let e = &f.entry;
        let date = date(e, zone);
        let sealed = e.flags & crypt::ENCRYPTED != 0;
        let stored = e.compressed.saturating_sub(if sealed { crypt::HEADER } else { 0 });
        if long {
            write!(
                talk.out,
                "{:8}  {:<7}{stored:8} {:>4} {date} {:08x} ",
                e.size,
                method(e),
                percent(e.size, stored),
                e.crc
            )?;
        } else {
            write!(talk.out, "{:9}  {date}  ", e.size)?;
        }
        let mark: &[u8] = if f.lower { b"^" } else { b" " };
        talk.say(&[mark, &shown(&e.name, terminal), b"\n"])?;
        if o.quiet == 0 && !e.comment.is_empty() {
            line(&mut talk.out, &remark(&e.comment, terminal))?;
        }
        size = size.wrapping_add(e.size);
        packed = packed.wrapping_add(stored);
    }
    if !framed || survey.broken.is_some() {
        return Ok(());
    }
    let n = places.len();
    let files = if n == 1 { "file" } else { "files" };
    if long {
        let ratio = percent(size, packed);
        writeln!(
            talk.out,
            "--------          -------  ---                            -------\n\
             {size:8}{packed:17} {ratio:>4}                            {n} {files}"
        )
    } else {
        writeln!(
            talk.out,
            "---------                     -------\n{size:9}                     {n} {files}"
        )
    }
}
