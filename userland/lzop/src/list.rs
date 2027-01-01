//! What -l, --ls, and --info print, and the report of --sysinfo.
use crate::{bytes, Failure, Run, Source};
use bu_diag::file_error;
use bu_lzo::{After, Header, Reader, Sums};
use bu_time::{Timestamp, Zone};
use std::{
    ffi::OsStr,
    io::{self, BufReader, Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::options::Mode;

/// The date of --ls has a time of day in this range about now, in seconds.
const RECENT: std::ops::Range<i64> = -3600..180 * 86400;

#[derive(Default)]
pub(crate) struct Totals {
    rows: u64,
    plain: u64,
    packed: u64,
}

struct Row<'a> {
    source: &'a Source<'a>,
    /// Where decompression would write.
    name: &'a [u8],
    header: &'a Header,
    plain: u64,
    packed: u64,
}

fn ratio(plain: u64, packed: u64) -> f64 {
    if plain == 0 {
        0.0
    } else {
        100.0 * packed as f64 / plain as f64
    }
}

fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |t| t.as_secs().try_into().unwrap_or(i64::MAX))
}

/// Empty for a time that has no date.
fn date(time: i64, zone: &Zone, format: &str) -> String {
    let time = Timestamp::new(time, 0).and_then(|t| zone.format(t, format));
    time.unwrap_or_default()
}

fn local() -> Zone {
    let zone = std::env::var("TZ").ok();
    Zone::load(zone.as_deref()).unwrap_or_else(|_| Zone::utc())
}

/// The stored date in a column of `width`, or blanks if none is stored.
fn stored(header: &Header, format: &str, width: usize) -> String {
    let time = i64::try_from(header.mtime).ok().filter(|t| *t != 0);
    let date = time.map_or(String::new(), |t| date(t, &local(), format));
    format!("{date:width$.width$}")
}

/// Nine letters. As from the original, a file that nobody may use is shown as with 0644.
fn permissions(header: &Header) -> String {
    let mode = match header.mode & 0o7777 {
        mode if mode & 0o777 == 0 => mode | 0o644,
        mode => mode,
    };
    bu_sys::mode_string(mode)[1..].to_owned()
}

fn method(header: &Header) -> String {
    match (header.method, header.level) {
        (1, _) => "LZO1X-1".into(),
        (2, _) => "LZO1X-1(15)".into(),
        (_, 0) => "LZO1X-999".into(),
        (_, level) => format!("LZO1X-999/{level}"),
    }
}

/// One line in the form of `ls -l`.
fn ls(row: &Row, flags: &[u8]) -> Vec<u8> {
    let header = row.header;
    let (uid, gid) = match (row.source.path, &row.source.meta) {
        (Some(_), Some(meta)) => (meta.uid().to_string(), meta.gid().to_string()),
        _ => ("user".into(), "group".into()),
    };
    let now = now();
    let time = match header.mtime {
        0 => now,
        time => time.try_into().unwrap_or(i64::MAX),
    };
    let zone = local();
    let date = if RECENT.contains(&now.saturating_sub(time)) {
        date(time, &zone, "%b %e %H:%M")
    } else {
        // The column has no room for a year of five digits.
        let mut date = date(time, &zone, "%b %e  %Y");
        if date.len() > 12 {
            date.truncate(6);
        }
        date
    };
    let permissions = permissions(header);
    let group = if flags.contains(&b'G') {
        String::new()
    } else {
        format!("{gid:<8} ")
    };
    let size = row.plain;
    let quote: &[u8] = if flags.contains(&b'Q') { b"\"" } else { b"" };
    let kind: &[u8] = if flags.contains(&b'F') && permissions.contains(['x', 's', 't']) {
        b"*"
    } else {
        b""
    };
    let line = format!("-{permissions}   1 {uid:<8} {group}{size:>8} {date:<12} ");
    [line.as_bytes(), quote, row.name, quote, kind].concat()
}

/// The line that --info adds.
fn info(header: &Header) -> String {
    let level = match (header.level, header.method) {
        (0, 1) => 3,
        (0, 2) => 1,
        (0, _) => 9,
        (level, _) => level,
    };
    let [writer, library, needed] = header
        .versions
        .map(|v| format!("{:x}.{:03x}", v >> 12, v & 0xfff));
    let mut line = format!(
        "   {writer} {library} {needed}  Fl: 0x{:08x}  Mo: {:012o}  Me: {}/{level}  OS: {:>2}",
        header.flags,
        header.mode,
        header.method,
        header.flags >> 24
    );
    if header.filter != 0 {
        line += &format!("  Fi: {:>3}", header.filter);
    }
    line
}

impl Run {
    fn row(&mut self, row: &Row) -> io::Result<()> {
        let mut out = bu_sys::Stdout;
        let Row {
            source,
            name,
            header,
            plain,
            packed,
        } = *row;
        let mode = self.opts.mode;
        let verbose = self.opts.verbose;
        let columns = mode == Mode::List && verbose < 2;
        if columns && self.totals.rows == 0 && !self.opts.quiet {
            out.write_all(if verbose > 0 {
                b"Method         Length    Packed  Ratio     Date    Time   Name\n\
------         ------    ------  -----     ----    ----   ----\n"
            } else {
                &b"method      compressed  uncompr. ratio uncompressed_name\n"[..]
            })?;
        }
        self.totals.rows += 1;
        self.totals.plain += plain;
        self.totals.packed += packed;
        let method = method(header);
        let ratio = ratio(plain, packed);
        let mut line = match mode {
            Mode::Ls => ls(row, &self.opts.ls),
            Mode::List if verbose > 1 => {
                let date = stored(header, "%Y-%m-%d %H:%M:%S", 19);
                let start = format!("-{}  {date}  ", permissions(header));
                let blanks = 21usize.saturating_sub(source.name().len()).max(1);
                [start.as_bytes(), source.name(), &b" ".repeat(blanks), name].concat()
            }
            Mode::List if verbose == 0 => {
                let start = format!("{method:<11}{packed:>10}{plain:>10} {ratio:>5.1}% ");
                [start.as_bytes(), name].concat()
            }
            _ => {
                let date = stored(header, "%Y-%m-%d %H:%M", 16);
                let start = format!("{method:<11}{plain:>10}{packed:>10} {ratio:>5.1}%  {date}  ");
                [start.as_bytes(), name].concat()
            }
        };
        line.push(b'\n');
        if mode == Mode::Info {
            line.extend_from_slice(info(header).as_bytes());
            line.push(b'\n');
        }
        out.write_all(&line)
    }

    pub(crate) fn list(&mut self, input: impl Read, source: &Source) -> Result<(), Failure> {
        let mut reader = Reader::new(BufReader::new(input), Sums::Skip);
        let mut header = reader.first()?;
        let mut naming = self.naming(source);
        let mut first = true;
        loop {
            let (name, _) = self.name(source, &header, first, &mut naming);
            first = false;
            let (mut plain, mut packed) = (0, 0);
            while let Some(sizes) = reader.skip()? {
                plain += u64::from(sizes.plain);
                packed += u64::from(sizes.packed);
            }
            self.row(&Row {
                source,
                name: bytes(&name),
                header: &header,
                plain,
                packed,
            })
            .map_err(Failure::Output)?;
            match reader.after()? {
                After::Member(next) => header = next,
                After::End { zeros } => {
                    if zeros {
                        let text = b"ignoring trailing zero bytes in lzop file";
                        self.warning(source.name(), text);
                    }
                    return Ok(());
                }
                After::Garbage { .. } => {
                    self.warning(source.name(), b"ignoring trailing garbage in lzop file");
                    return Ok(());
                }
            }
        }
    }

    pub(crate) fn total(&self) -> io::Result<()> {
        let Totals {
            rows,
            plain,
            packed,
        } = self.totals;
        let verbose = self.opts.verbose;
        if rows < 2 || self.opts.quiet || self.opts.mode != Mode::List || verbose > 1 {
            return Ok(());
        }
        let ratio = ratio(plain, packed);
        let mut out = bu_sys::Stdout;
        if verbose > 0 {
            writeln!(out, "{:14}-------   -------  -----{:20}----", "", "")?;
            writeln!(
                out,
                "{:11}{plain:>10}{packed:>10} {ratio:>5.1}%{:20}{rows} files",
                "", ""
            )
        } else {
            writeln!(
                out,
                "{:11}{packed:>10}{plain:>10} {ratio:>5.1}% (totals -- {rows} files)",
                ""
            )
        }
    }
}

/// Two clocks and LZOP, on standard error as in the reference.
pub(crate) fn system(diag: &bu_diag::Diagnostics) -> ExitCode {
    let format = "%Y-%m-%d %H:%M:%S";
    let now = now();
    let mut text = format!(
        "{}\n\nLocal time is:  {}\nGMT time is:    {}\n\n",
        bu_diag::version_line("lzop", env!("CARGO_PKG_VERSION")),
        date(now, &local(), format),
        date(now, &Zone::utc(), format),
    )
    .into_bytes();
    match std::env::var_os("LZOP").filter(|v| !v.is_empty()) {
        None => text.extend_from_slice(b"Environment variable 'LZOP' is not set.\n\n"),
        Some(value) => {
            text.extend_from_slice(b"Contents of environment variable LZOP: '");
            text.extend_from_slice(OsStr::as_bytes(&value));
            text.extend_from_slice(b"'\n\n");
        }
    }
    let written = bu_sys::stderr().and_then(|mut err| err.write_all(&text));
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => diag.error(file_error(&e), 1),
    }
}
