//! GNU Binary Utilities, "Controlling ar on the Command Line".
use super::edit::DEPS;
use super::Result;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

const HELP: &str = "Usage: ar [-]OP[FLAGS] [OPTIONS] [POSITION] [COUNT] ARCHIVE [MEMBER ...]
  r  add or replace files       q  append without replacing
  d  delete members             m  move members
  t  list names                 p  print member data
  x  extract files              s  rebuild the symbol index
FLAGS, which scripts look for in these brackets:
  [a] place after POSITION      [b], [i] place before POSITION
  [c] expect creation           [v] show actions or details
  [D] reproducible (default)    [U] store file metadata
  [f] shorten names             [P] use full paths
  [N] select occurrence COUNT   [o] restore extraction times
  [O] list data offsets         [u] replace newer files only
  [S] omit index                [T], --thin  reference external files
  [l], --record-libdeps LIST    record linker arguments
OPTIONS:
  --output DIR                  extract into DIR
  V, --version                  show version
  @FILE                         read more arguments from FILE
  --help                        show usage
  -M                            follow the script on standard input
  --target FORMAT               format of the members, which is known from each
  --plugin FILE                 no effect, since no plugin is needed";
/// The names of formats that --target takes.
const FORMATS: [&str; 17] = [
    "elf64-littleaarch64",
    "elf64-bigaarch64",
    "elf32-littleaarch64",
    "elf32-bigaarch64",
    "elf32-littlearm",
    "elf32-bigarm",
    "elf64-x86-64",
    "elf32-x86-64",
    "elf32-i386",
    "elf32-iamcu",
    "elf64-little",
    "elf64-big",
    "elf32-little",
    "elf32-big",
    "binary",
    "plugin",
    "default",
];

#[derive(Default)]
pub(super) struct Options {
    pub encoder: Option<super::Encoder>,
    pub op: u8,
    pub archive: PathBuf,
    pub inputs: Vec<OsString>,
    pub position: Option<(bool, OsString)>,
    pub instance: Option<usize>,
    pub output: Option<PathBuf>,
    pub deps: Option<Vec<u8>>,
    pub verbose: bool,
    pub create: bool,
    pub preserve: bool,
    pub offsets: bool,
    pub paths: bool,
    pub thin: bool,
    pub truncate: bool,
    pub update: bool,
    pub actual: bool,
    pub index: Option<bool>,
    /// Whether this is ranlib, which says so in its messages.
    pub ranlib: bool,
}

/// The one long option that a word names, in full or by its beginning.
fn long_name(word: &[u8]) -> &'static [u8] {
    const NAMES: [&[u8]; 7] = [
        b"help",
        b"output",
        b"plugin",
        b"record-libdeps",
        b"target",
        b"thin",
        b"version",
    ];
    let mut names = NAMES.into_iter().filter(|name| name.starts_with(word));
    match (names.next(), names.next()) {
        (Some(name), next) if next.is_none() || name == word => name,
        _ => b"",
    }
}

/// Put the words of a file in the place of @FILE. Quotes and backslashes keep blanks in a
/// word, and a name that does not open stands for itself.
fn expand(args: impl Iterator<Item = OsString>) -> Result<Vec<OsString>> {
    let mut out = Vec::new();
    let mut left: Vec<_> = args.collect();
    left.reverse();
    let mut files = 0;
    while let Some(word) = left.pop() {
        let file = word.as_bytes().strip_prefix(b"@").map(OsStr::from_bytes);
        let Some(text) = file.and_then(|file| std::fs::read(file).ok()) else {
            out.push(word);
            continue;
        };
        files += 1;
        if files > 2000 {
            return Err("too many @-files encountered".into());
        }
        let mut words = Vec::new();
        let mut word: Option<Vec<u8>> = None;
        let mut quote = None;
        let mut bytes = text.into_iter();
        while let Some(b) = bytes.next() {
            match b {
                b'\\' => word.get_or_insert_default().extend(bytes.next()),
                _ if quote == Some(b) => quote = None,
                b'\'' | b'"' if quote.is_none() => {
                    quote = Some(b);
                    word.get_or_insert_default();
                }
                b' ' | b'\t'..=b'\r' if quote.is_none() => words.extend(word.take()),
                _ => word.get_or_insert_default().push(b),
            }
        }
        words.extend(word);
        left.extend(words.into_iter().rev().map(OsString::from_vec));
    }
    Ok(out)
}

/// Words that are no command for ar: what is wrong, if that needs saying, and the usage.
fn misused(what: &str) -> super::Error {
    if !what.is_empty() {
        let _ = super::warning(what.as_bytes());
    }
    bu_sys::eprintln!("{HELP}");
    super::Error(Vec::new(), super::FAILURE)
}

impl Options {
    pub fn parse(release: &str, args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut opt = Self::default();
        let mut position = None;
        let mut count = false;
        let mut key = false;
        let mut version = false;
        let mut script = false;
        let mut deterministic = false;
        let mut words = Vec::new();
        let mut format = None;
        let mut args = expand(args)?.into_iter();
        // Options can stand anywhere, up to a double dash.
        while let Some(word) = args.next() {
            let bytes = word.as_bytes();
            if bytes == b"--" {
                words.extend(args.by_ref());
                break;
            }
            if let Some(long) = bytes.strip_prefix(b"--") {
                let mut parts = long.splitn(2, |b| *b == b'=');
                let name = long_name(parts.next().unwrap());
                let value = parts.next();
                let mut operand = || {
                    value
                        .map(|s| OsString::from_vec(s.to_vec()))
                        .or_else(|| args.next())
                        .ok_or_else(|| {
                            let text =
                                format!("option '--{}' requires an argument", name.escape_ascii());
                            misused(&text)
                        })
                };
                match name {
                    b"plugin" => drop(operand()?),
                    b"target" => format = Some(operand()?),
                    b"output" => opt.output = Some(operand()?.into()),
                    b"record-libdeps" => opt.deps = Some(operand()?.into_vec()),
                    b"thin" if value.is_none() => opt.thin = true,
                    b"help" if value.is_none() => {
                        super::line(HELP.as_bytes())?;
                        return Ok(None);
                    }
                    b"version" if value.is_none() => version = true,
                    b"" => {
                        let word = String::from_utf8_lossy(bytes).into_owned();
                        return Err(misused(&format!("unrecognized option '{word}'")));
                    }
                    _ => {
                        let name = String::from_utf8_lossy(name);
                        let text = format!("option '--{name}' doesn't allow an argument");
                        return Err(misused(&text));
                    }
                }
            } else if !key && bytes == b"-X32_64" {
                continue;
            } else if !key || bytes.starts_with(b"-") && bytes != b"-" {
                key = true;
                let flags = bytes.strip_prefix(b"-").unwrap_or(bytes);
                for (i, &flag) in flags.iter().enumerate() {
                    match flag {
                        b'd' | b'm' | b'p' | b'q' | b'r' | b't' | b'x' => {
                            if opt.op != 0 {
                                return Err("two different operation options specified".into());
                            }
                            opt.op = flag;
                        }
                        b's' => opt.index = Some(true),
                        b'S' => opt.index = Some(false),
                        b'a' | b'b' | b'i' => position = Some(flag == b'a'),
                        b'c' => opt.create = true,
                        b'D' => {
                            deterministic = true;
                            opt.actual = false;
                        }
                        b'U' => {
                            opt.actual = true;
                            deterministic = false;
                        }
                        b'f' => opt.truncate = true,
                        b'l' => {
                            opt.deps = Some(if i + 1 == flags.len() {
                                args.next()
                                    .ok_or_else(|| misused("option requires an argument -- 'l'"))?
                                    .into_vec()
                            } else {
                                flags[i + 1..].to_vec()
                            });
                            break;
                        }
                        b'N' => count = true,
                        b'o' => opt.preserve = true,
                        b'O' => opt.offsets = true,
                        b'P' => opt.paths = true,
                        b'T' => opt.thin = true,
                        b'u' => opt.update = true,
                        b'v' => opt.verbose = true,
                        b'V' => version = true,
                        b'h' => {
                            super::line(HELP.as_bytes())?;
                            return Ok(None);
                        }
                        b'M' => script = true,
                        _ => {
                            let flag = String::from_utf8_lossy(&flags[i..]);
                            let flag = flag.chars().next().unwrap_or_default();
                            return Err(misused(&format!("invalid option -- '{flag}'")));
                        }
                    }
                }
            } else {
                words.push(word);
            }
            if version {
                super::line(bu_bytes::version_text("ar", release).as_bytes())?;
                return Ok(None);
            }
        }
        if script {
            // The script names everything.
            opt.op = b'M';
            return Ok(Some(opt));
        }
        if words.is_empty() {
            return Err(misused(""));
        }
        if opt.op == 0 {
            if opt.index != Some(true) {
                return Err(misused(""));
            }
            opt.op = b's';
        }
        if opt.update {
            if opt.op != b'r' {
                return Err("`u' is only meaningful with the `r' option.".into());
            }
            // The dates still count: a member that D stored has the epoch's.
            if deterministic {
                super::warning(b"`u' is not meaningful with the `D' option.")?;
            } else if !opt.actual {
                super::warning(b"`u' modifier ignored since `D' is the default (see `U')")?;
            }
        }
        if opt.op == b'q' && opt.index == Some(true) {
            opt.op = b'r';
        }
        let mut words = words.into_iter();
        if let Some(after) = position {
            opt.position = Some((after, words.next().ok_or("missing position")?));
        }
        if count {
            if !matches!(opt.op, b'd' | b'x') {
                return Err("`N' is only meaningful with the `x' and `d' options.".into());
            }
            let n = words.next().ok_or("missing count")?;
            opt.instance = Some(
                n.to_str()
                    .and_then(|s| s.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or("Value for `N' must be positive.")?,
            );
        }
        opt.archive = words.next().ok_or_else(|| misused(""))?.into();
        if format.is_some_and(|name| FORMATS.iter().all(|one| name != *one)) {
            let text = [opt.archive.as_os_str().as_bytes(), b": invalid bfd target"].concat();
            return Err(super::Error(text, super::FAILURE));
        }
        opt.inputs = words.collect();
        if opt.deps.is_some() {
            // The record is one more file, after the first.
            let place = opt.inputs.len().min(1);
            opt.inputs.insert(place, OsStr::from_bytes(DEPS).into());
        }
        Ok(Some(opt))
    }
}
