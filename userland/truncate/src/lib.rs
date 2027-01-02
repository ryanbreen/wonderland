#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    ffi::OsStr,
    io::{self, Seek},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};
const HELP: &str = "Usage: truncate [OPTION]... FILE...
Resize files, filling any new space with zero bytes.
  -s --size=SIZE  Use bytes or a scaled count. + and - adjust, < and > bound,
                  / rounds down and % rounds up to a multiple.
  -r --reference=FILE  Start at FILE's length
  -o --io-blocks  Count filesystem blocks   -c --no-create  Skip missing files
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("no-create", Some('c'), Arg::Flag),
    Spec::new("io-blocks", Some('o'), Arg::Flag),
    Spec::new("reference", Some('r'), Arg::Required),
    Spec::new("size", Some('s'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
/// The operation of a size, or `=`, and its number, which keeps a plus or a minus. A size
/// with two operations has none.
fn split(size: &[u8]) -> Option<(char, &[u8])> {
    let blank = |b: &u8| b.is_ascii_whitespace() || *b == 0x0b;
    let trim = |text: &[u8]| text.iter().take_while(|b| blank(b)).count();
    let size = &size[trim(size)..];
    match size.first() {
        Some(&op @ (b'<' | b'>' | b'/' | b'%')) => {
            let number = &size[1 + trim(&size[1..])..];
            let signed = matches!(number.first(), Some(b'+' | b'-'));
            (!signed).then_some((char::from(op), number))
        }
        Some(&op @ (b'+' | b'-')) => Some((char::from(op), size)),
        _ => Some(('=', size)),
    }
}
/// The bytes that a number with a unit stands for. A unit alone is one of them, but not
/// after a sign. The error is the reason to show, if there is one.
fn read(number: &[u8]) -> Result<u64, &'static str> {
    let unsigned = number.strip_prefix(b"+").or(number.strip_prefix(b"-"));
    let text = unsigned.unwrap_or(number);
    let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let (digits, unit) = text.split_at(digits);
    if digits.is_empty() && (unit.is_empty() || unsigned.is_some()) {
        return Err("");
    }
    let factor = match unit.split_first() {
        None => 1,
        Some((letter, rest)) => {
            let mut units = b"kK mM gG tT P E Z Y R Q".split(|b| *b == b' ');
            let power = units.position(|names| names.contains(letter));
            let base: u128 = match rest {
                b"" | b"iB" => 1024,
                b"B" => 1000,
                _ => return Err(""),
            };
            base.pow(power.ok_or("")? as u32 + 1)
        }
    };
    let count = digits.iter().fold(0_u128, |n, b| {
        n.saturating_mul(10).saturating_add(u128::from(b - b'0'))
    });
    let count = if digits.is_empty() { 1 } else { count };
    i64::try_from(count.saturating_mul(factor))
        .map(i64::unsigned_abs)
        .map_err(|_| ": Value too large for defined data type")
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "truncate";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.report_help(HELP, 0),
            "version" => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let files = parsed.operands;

    use std::{
        fs::{self, OpenOptions},
        io,
        os::unix::fs::MetadataExt,
        os::unix::fs::OpenOptionsExt,
    };
    let mut create = true;
    let mut blocks = false;
    let mut reference = None;
    let mut size = None;
    let (mut op, mut count) = ('=', 0);
    for o in parsed.options {
        match o.name {
            "no-create" => create = false,
            "io-blocks" => blocks = true,
            "reference" => reference = o.value,
            "size" => {
                let text = o.value.unwrap_or_default();
                let (sign, number) = match split(text.as_bytes()) {
                    // An operation of an earlier size stays, and takes no second sign.
                    Some(('+' | '-', _)) | None if op != '=' => {
                        return diag.usage("multiple relative modifiers specified", 1)
                    }
                    None => return diag.usage("multiple relative modifiers specified", 1),
                    Some(parts) => parts,
                };
                op = match (sign, op) {
                    // The number brings its own sign, so only that it is relative stays.
                    ('=', '-') => '+',
                    ('=', _) => op,
                    _ => sign,
                };
                count = match read(number) {
                    Ok(n) => n,
                    Err(reason) => {
                        let shown = bu_quote::locale(OsStr::from_bytes(number));
                        return diag.error(format!("Invalid number: {shown}{reason}"), 1);
                    }
                };
                if count == 0 && matches!(op, '/' | '%') {
                    return diag.error("division by zero", 1);
                }
                size = o.value;
            }
            _ => {}
        }
    }
    if reference.is_none() && size.is_none() {
        return diag.usage("you must specify either ‘--size’ or ‘--reference’", 1);
    }
    if blocks && size.is_none() {
        return diag.usage("you must specify ‘--size’ with ‘--io-blocks’", 1);
    }
    if reference.is_some() && size.is_some() && op == '=' {
        return diag.usage("you must specify a relative ‘--size’ with ‘--reference’", 1);
    }
    if files.is_empty() {
        return diag.usage("missing file operand", 1);
    }
    let mut base = None;
    if let Some(name) = reference {
        // Only a regular file has its length there. A folder has none at all.
        let length = match fs::metadata(name) {
            Ok(m) if m.is_file() => Ok(m.len()),
            Ok(m) if m.is_dir() => Err(("get the size of", io::ErrorKind::InvalidInput.into())),
            Ok(_) => fs::File::open(name)
                .and_then(|mut file| file.seek(io::SeekFrom::End(0)))
                .map_err(|e| ("get the size of", e)),
            Err(e) => Err(("stat", e)),
        };
        match length {
            Ok(length) => base = Some(length),
            Err((what, e)) => {
                let e = bu_diag::file_error(&e);
                let name = bu_quote::diagnostic(name);
                return diag.error(format!("cannot {what} {name}: {e}"), 1);
            }
        }
    }
    let mut status = ExitCode::SUCCESS;
    for path in files {
        let f = match OpenOptions::new()
            .write(true)
            .create(create)
            .truncate(false)
            // A FIFO without a reader is an error, and nothing to wait for.
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
            .open(path)
        {
            Err(e) if !create && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                status = diag.error(
                    format!(
                        "cannot open {} for writing: {}",
                        bu_quote::diagnostic(path),
                        bu_diag::file_error(&e)
                    ),
                    1,
                );
                continue;
            }
            Ok(f) => f,
        };
        let mut size_text = String::new();
        let result = f.metadata().and_then(|m| {
            let start = base.unwrap_or(m.len());
            let n = u128::from(count) * u128::from(if blocks { m.blksize() } else { 1 });
            let start = u128::from(start);
            let target = match op {
                '+' => start + n,
                '-' => start.saturating_sub(n),
                '<' => start.min(n),
                '>' => start.max(n),
                '/' | '%' if n == 0 => return Err(io::ErrorKind::InvalidInput.into()),
                '/' => start / n * n,
                '%' => start.div_ceil(n) * n,
                _ if size.is_none() => start,
                _ => n,
            };
            if target > i64::MAX as u128 {
                return Err(io::Error::from_raw_os_error(27));
            }
            size_text = format!(" at {target} bytes");
            f.set_len(target as u64)
        });
        if let Err(e) = result {
            status = diag.error(
                format!(
                    "failed to truncate {}{size_text}: {}",
                    bu_quote::diagnostic(path),
                    bu_diag::file_error(&e)
                ),
                1,
            )
        }
    }
    status
}
