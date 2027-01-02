#![forbid(unsafe_code)]
mod options;
use bu_diag::Diagnostics;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::{
    io::{self, BufRead, Read, Write},
    process::ExitCode,
};
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("diff");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 2);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, rest) = bu_opt::getopt_partial(options::OPTIONS, &args);
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed, rest, &args) {
        Ok(s) => ExitCode::from(s),
        Err(e) => {
            report_error(&e);
            2.into()
        }
    }
}

mod output;
mod pairs;
use bu_diff::Format;
use bu_regex::Regex;
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
};
const HELP: &str = "Usage: diff [OPTION]... FILES
Compare two files or directory trees. A dash reads standard input.
  -u -U N -c -C N    unified or context output with N surrounding lines
  -e -n -y -W N      ed, RCS or parallel columns of total width N
  -f, --forward-ed   list edits in input order with the command first
  --left-column --suppress-common-lines    reduce common rows
  -q -s -r -N        brief, report equality, recurse, assume empty files
  -x GLOB -X LIST -S NAME    filter or start directory comparisons
  -i -E -Z -b -w -B -I RE    ignore case, tabs, trailing space, spacing,
                              whitespace, blank lines or matching edits
  -a --binary --strip-trailing-cr    select byte handling
  -p -F RE -L LABEL -t -T --color[=WHEN]   annotate and align output
  --line-format=FMT --changed-group-format=FMT    customize edits
  --from-file=FILE --to-file=FILE    compare several operands
  -l --palette=SPEC    paginate output or set terminal colors
  -d --speed-large-files --horizon-lines=N    tune matching
  --help    show usage    -v, --version    show release
";
/// An error after which no other files are compared.
const MERGED_DIRECTORIES: &[u8] = b"-D option not supported with directories";
type Result<T> = std::result::Result<T, Vec<u8>>;
fn file_error(name: &Path, e: io::Error) -> Vec<u8> {
    [
        name.as_os_str().as_bytes(),
        b": ",
        bu_diag::file_error(&e).as_bytes(),
    ]
    .concat()
}
fn usage(reason: &[&[u8]]) -> Vec<u8> {
    let hint = b"\ndiff: Try 'diff --help' for more information.";
    [&reason.concat(), hint.as_slice()].concat()
}
/// A count as strtoumax(3) reads it: blanks and a plus sign may come first,
/// one that is too large becomes the largest, and an empty value is zero.
fn count(raw: &std::ffi::OsStr) -> Option<usize> {
    let digits = raw.as_bytes().trim_ascii_start();
    let digits = digits.strip_prefix(b"+").unwrap_or(digits);
    let read = raw.is_empty() || !digits.is_empty();
    (read && digits.iter().all(u8::is_ascii_digit)).then(|| {
        digits.iter().fold(0, |n: usize, d| {
            n.saturating_mul(10).saturating_add(usize::from(d - b'0'))
        })
    })
}
/// The options that may come again only with the same value, and the names
/// that a report gives them.
fn conflict(options: &[bu_opt::OptionValue]) -> Result<()> {
    const GROUPS: [&str; 4] = ["unchanged", "old", "new", "changed"];
    let mut seen = std::collections::HashMap::<String, Vec<u8>>::new();
    for o in options {
        let value = o.value.unwrap_or_default().as_bytes();
        let mut set = |slot: String, value: &[u8]| -> bool {
            let old = seen.entry(slot).or_insert_with(|| value.to_vec());
            old != value
        };
        let found: Option<(String, Vec<u8>)> = match o.name {
            "width" | "tabsize" => {
                let number = count(o.value.unwrap_or_default()).unwrap_or(0);
                if set(o.name.into(), number.to_string().as_bytes()) {
                    return Err(format!("conflicting {} options", o.name).into());
                }
                None
            }
            "from-file" | "to-file" => {
                set(o.name.into(), value).then(|| (format!("--{}", o.name), value.to_vec()))
            }
            "starting-file" => set(o.name.into(), value).then(|| ("-S".into(), value.to_vec())),
            "line-format" => GROUPS[..3]
                .iter()
                .any(|kind| set(format!("{kind}-line-format"), value))
                .then(|| ("--line-format".into(), value.to_vec())),
            "ifdef" => GROUPS.iter().find_map(|kind| {
                let format = output::ifdef(kind, value);
                set(format!("{kind}-group-format"), &format).then(|| ("-D".into(), format))
            }),
            name if name.ends_with("-format") => {
                set(name.into(), value).then(|| (format!("--{name}"), value.to_vec()))
            }
            _ => None,
        };
        if let Some((name, value)) = found {
            let head = format!("conflicting {name} option value '");
            return Err(usage(&[head.as_bytes(), &value, b"'"]));
        }
    }
    Ok(())
}
fn report_error(e: &[u8]) {
    let _ = io::stderr().write_all(&[b"diff: ".as_slice(), e, b"\n"].concat());
}
/// Report an error in its place among the output, where both go to one file.
fn report_after(out: &mut impl Write, e: &[u8]) {
    // What cannot be written is an error of the next write.
    let _ = out.flush();
    report_error(e);
}
struct Job<'a> {
    p: bu_opt::Parsed<'a>,
    exclude: Vec<OsString>,
    /// The order of names, once a directory needs it.
    collation: std::cell::OnceCell<bu_collate::Collation>,
    ignore: Vec<Regex>,
    functions: Vec<Regex>,
    format: Format,
    tab: usize,
    color: bool,
    active: HashSet<(usize, u64, u64)>,
    header: Vec<u8>,
    /// What --paginate printed. The messages follow behind all of it.
    pages: Vec<u8>,
    rooms: pairs::Rooms,
    zone: std::cell::OnceCell<bu_time::Zone>,
}
fn input(name: &Path) -> Result<Vec<u8>> {
    let mut data = vec![];
    bu_io::input(name)
        .and_then(|mut f| f.read_to_end(&mut data))
        .map_err(|e| file_error(name, e))?;
    Ok(data)
}
/// Make room for the rest of a file, and for the byte more that shows its end.
fn reserve(data: &mut Vec<u8>, m: Option<&fs::Metadata>) {
    if let Some(m) = m.filter(|m| m.is_file()) {
        let rest = usize::try_from(m.len()).unwrap_or(0) + 1;
        // A size that is wrong costs nothing here. The reading ends where the file does.
        let _ = data.try_reserve_exact(rest.saturating_sub(data.len()));
    }
}
fn differ(a: &mut dyn BufRead, b: &mut dyn BufRead) -> io::Result<bool> {
    loop {
        let (x, y) = (a.fill_buf()?, b.fill_buf()?);
        let n = x.len().min(y.len());
        if n == 0 {
            return Ok(x.len() != y.len());
        }
        if x[..n] != y[..n] {
            return Ok(true);
        }
        a.consume(n);
        b.consume(n);
    }
}
/// `rest` is what is wrong after the options of `p`.
fn run(
    p: bu_opt::Parsed,
    rest: std::result::Result<(), OsString>,
    args: &[std::ffi::OsString],
) -> Result<u8> {
    let mut job = Job {
        p,
        exclude: vec![],
        collation: Default::default(),
        ignore: vec![],
        functions: vec![],
        format: Format::Normal,
        tab: 8,
        color: false,
        active: HashSet::new(),
        header: b"diff".to_vec(),
        pages: Vec::new(),
        rooms: Default::default(),
        zone: Default::default(),
    };
    let mut width = 130;
    let mut style = None;
    // Traditional digits set the context length independently of the style.
    // Let getopt consume values first so e.g. --label -1 remains a label.
    let mut legacy = None::<usize>;
    // The longest of several context lengths counts, but -c and -u on their
    // own leave the choice to the digits.
    let (mut lines, mut usual) = (None::<usize>, false);
    let mut in_digits = false;
    let mut labels = 0;
    for o in &job.p.options {
        if let [d @ b'0'..=b'9'] = o.name.as_bytes() {
            let prev = if in_digits { legacy.unwrap_or(0) } else { 0 };
            legacy = Some(
                prev.saturating_mul(10)
                    .saturating_add(usize::from(*d - b'0')),
            );
            in_digits = true;
            continue;
        }
        in_digits = false;
        if matches!(o.name, "from-file" | "to-file" | "starting-file") {
            continue;
        }
        let raw = o.value.unwrap_or_default();
        let invalid =
            |what: &str| usage(&[b"invalid ", what.as_bytes(), b" '", raw.as_bytes(), b"'"]);
        let kind = match o.name {
            "short-unified" | "unified" | "unified-lines" => Some(("unified", Format::Unified(3))),
            "short-context" | "context" | "context-lines" => Some(("context", Format::Context(3))),
            "ed" => Some(("ed", Format::Ed)),
            "forward-ed" => Some(("forward-ed", Format::ForwardEd)),
            "side-by-side" => Some(("side-by-side", Format::SideBySide(0))),
            "normal" => Some(("normal", Format::Normal)),
            "rcs" => Some(("rcs", Format::Normal)),
            "ifdef" => Some(("ifdef", Format::Normal)),
            name if name.ends_with("-format") => Some(("ifdef", Format::Normal)),
            _ => None,
        };
        if let Some(("unified" | "context", _)) = kind {
            if o.value.is_none() {
                usual = true;
            } else {
                let n = count(raw).ok_or_else(|| invalid("context length"))?;
                lines = lines.max(Some(n));
            }
        }
        if let Some((name, format)) = kind {
            if style.replace(name).is_some_and(|s| s != name) {
                return Err(usage(&[b"conflicting output style options"]));
            }
            job.format = format;
        }
        match o.name {
            "width" => {
                width = count(raw)
                    .filter(|n| (1..=1_000_000).contains(n))
                    .ok_or_else(|| invalid("width"))?
            }
            "tabsize" => {
                job.tab = count(raw)
                    .filter(|n| (1..=65536).contains(n))
                    .ok_or_else(|| invalid("tabsize"))?
            }
            "exclude" => job.exclude.push(raw.to_owned()),
            "exclude-from" => job.exclude.extend(
                input(Path::new(raw))?
                    .split(|&c| c == b'\n')
                    .filter(|s| !s.is_empty())
                    .map(|s| OsString::from_vec(s.to_vec())),
            ),
            "show-c-function" | "show-function-line" | "ignore-matching-lines" => {
                let re = Regex::new_bytes(
                    if o.name == "show-c-function" {
                        if posix_locale("LC_CTYPE") {
                            b"^[a-zA-Z_$]"
                        } else {
                            b"^[[:alpha:]_$]"
                        }
                    } else {
                        raw.as_bytes()
                    },
                    bu_regex::Options {
                        extended: false,
                        ..Default::default()
                    },
                )
                .map_err(|e| {
                    let reason = e.regcomp(raw.as_bytes());
                    [raw.as_bytes(), b": ", reason.as_bytes()].concat()
                })?;
                if o.name == "ignore-matching-lines" {
                    job.ignore.push(re)
                } else {
                    job.functions.push(re)
                }
            }
            "color" => {
                let when = o.value.map_or(Some("auto"), std::ffi::OsStr::to_str);
                job.color = when
                    .and_then(bu_color::When::parse)
                    .ok_or_else(|| invalid("color"))?
                    .enabled(std::io::IsTerminal::is_terminal(&io::stdout()))
            }
            "label" => {
                labels += 1;
                if labels > 2 {
                    return Err("too many file label options".into());
                }
            }
            "horizon-lines" => {
                count(raw).ok_or_else(|| invalid("horizon length"))?;
            }
            _ => {}
        }
    }
    conflict(&job.p.options)?;
    rest.map_err(|e| usage(&[e.as_bytes()]))?;
    if job.color {
        job.color = job
            .raw("palette")
            .is_none_or(|palette| output::check_palette(palette.as_bytes()));
    }
    if matches!(job.format, Format::SideBySide(_)) {
        job.format = Format::SideBySide(width)
    }
    // -F alone leaves the format as it is, and -p asks for context.
    if style.is_none() && job.has("show-c-function") {
        job.format = Format::Context(3)
    }
    let lines = match lines {
        Some(n) => n.max(legacy.unwrap_or(0)).max(if usual { 3 } else { 0 }),
        None => legacy.unwrap_or(3),
    };
    job.format = match job.format {
        Format::Unified(_) => Format::Unified(lines),
        Format::Context(_) => Format::Context(lines),
        other => other,
    };
    let mut names = job.p.operands.iter().map(PathBuf::from).collect::<Vec<_>>();
    let from = job.raw("from-file").map(PathBuf::from);
    let to = job.raw("to-file").map(PathBuf::from);
    if from.is_some() && to.is_some() {
        return Err("--from-file and --to-file both specified".into());
    }
    if from.is_none() && to.is_none() {
        if names.len() < 2 {
            // The operands come last, wherever they were.
            let last = job
                .p
                .operands
                .last()
                .copied()
                .or(args.last().map(|s| s.as_os_str()));
            let last = last.map_or(b"diff".as_slice(), |s| s.as_bytes());
            return Err(usage(&[b"missing operand after '", last, b"'"]));
        }
        if let Some(name) = names.get(2) {
            let name = name.as_os_str().as_bytes();
            return Err(usage(&[b"extra operand '", name, b"'"]));
        }
    }
    let pairs: Vec<_> = if let Some(f) = from {
        names.into_iter().map(|n| (f.clone(), n)).collect()
    } else if let Some(t) = to {
        names.into_iter().map(|n| (n, t.clone())).collect()
    } else {
        vec![(names.remove(0), names.remove(0))]
    };
    for s in args {
        if job
            .p
            .operands
            .iter()
            .any(|operand| std::ptr::eq(*operand, s.as_os_str()))
        {
            continue;
        }
        job.header.push(b' ');
        job.header
            .extend(bu_quote::Style::Shell.quote_bytes(s.as_bytes()));
    }
    let mut status = 0;
    bu_io::stdout(|out| {
        let mut messages = Vec::new();
        for (mut a, mut b) in pairs {
            // Without --dereference a link to a directory is a file too.
            let is_dir = |path: &Path| job.metadata(path).is_ok_and(|m| m.is_dir());
            if is_dir(&a) != is_dir(&b) {
                let (dir, file) = if is_dir(&a) {
                    (&mut a, &b)
                } else {
                    (&mut b, &a)
                };
                if file == Path::new("-") {
                    report_after(out, b"cannot compare '-' to a directory");
                    status = 2;
                    break;
                }
                if job.metadata(file).is_ok() {
                    if let Some(name) = Path::new(file).file_name() {
                        dir.push(name);
                        // Not even -N compares FILE with a file that the
                        // directory lacks.
                        if let Err(e) = job.metadata(dir) {
                            report_after(out, &file_error(dir, e));
                            status = 2;
                            continue;
                        }
                    }
                }
            }
            let result = if job.has("paginate") {
                // What is no page comes after all pages.
                let result = job.compare(&a, &b, None, &mut messages);
                out.write_all(&std::mem::take(&mut job.pages))?;
                result
            } else {
                job.compare(&a, &b, None, out)
            };
            match result {
                Ok(n) => status = status.max(n),
                Err(e) if e == MERGED_DIRECTORIES => {
                    report_after(out, &e);
                    status = 2;
                    break;
                }
                Err(e) => {
                    report_after(out, &e);
                    status = 2;
                }
            }
        }
        out.write_all(&messages)
    })
    .map_err(output_error)?;
    Ok(status)
}

// Recursive diff headers use double quotes for spaces, control bytes,
// quotes, and backslashes. All other path bytes are literal.
fn header_path(path: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if !path.iter().any(|&b| b <= b' ' || matches!(b, b'"' | b'\\')) {
        return path.into();
    }
    let mut out = vec![b'"'];
    for &b in path {
        match b {
            0..=31 => out.extend(bu_quote::Style::Escape.quote_bytes(&[b])),
            b'"' | b'\\' => out.extend([b'\\', b]),
            _ => out.push(b),
        }
    }
    out.push(b'"');
    out.into()
}

/// Whether a file is neither regular, nor a directory, nor a link. Opening one
/// may wait for ever.
fn special(m: &fs::Metadata) -> bool {
    !m.is_file() && !m.is_dir() && !m.is_symlink()
}

/// Whether standard input is open, and nothing of it has been read. Only then
/// is it equal to a file because it is that file.
fn whole_input() -> bool {
    use io::Seek;
    bu_sys::stdin_file().is_ok_and(|mut f| f.stream_position().unwrap_or(0) == 0)
}

/// What a report calls a file of this type.
fn kind(m: &fs::Metadata) -> &'static str {
    let t = m.file_type();
    if t.is_dir() {
        "a directory"
    } else if t.is_symlink() {
        "a symbolic link"
    } else if t.is_fifo() {
        "a fifo"
    } else if t.is_socket() {
        "a socket"
    } else if t.is_char_device() {
        "a character special file"
    } else if t.is_block_device() {
        "a block special file"
    } else if m.len() == 0 {
        "a regular empty file"
    } else {
        "a regular file"
    }
}

fn posix_locale(category: &str) -> bool {
    ["LC_ALL", category, "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty())
        .is_none_or(|value| value == "C" || value == "POSIX")
}

fn output_error(e: io::Error) -> String {
    format!("standard output: {}", bu_diag::file_error(&e))
}
impl Job<'_> {
    fn collation(&self) -> &bu_collate::Collation {
        self.collation.get_or_init(bu_collate::Collation::current)
    }
    fn has(&self, key: &str) -> bool {
        self.p.options.iter().any(|o| o.name == key)
    }
    fn raw(&self, key: &str) -> Option<&std::ffi::OsStr> {
        self.p.options.iter().rev().find(|o| o.name == key)?.value
    }
    fn metadata(&self, path: &Path) -> io::Result<fs::Metadata> {
        if path == Path::new("-") {
            use std::os::fd::AsFd;
            fs::File::from(io::stdin().as_fd().try_clone_to_owned()?).metadata()
        } else if self.has("no-dereference") {
            fs::symlink_metadata(path)
        } else {
            fs::metadata(path)
        }
    }
    /// Whether files are only the same if every byte is.
    fn exact(&self) -> bool {
        !self.p.options.iter().any(|o| {
            matches!(
                o.name,
                "ignore-case"
                    | "ignore-blank-lines"
                    | "ignore-matching-lines"
                    | "strip-trailing-cr"
                    | "ignore-all-space"
                    | "ignore-space-change"
                    | "ignore-tab-expansion"
                    | "ignore-trailing-space"
            )
        })
    }
    /// Compare two files or directories. PRESENT is whether each is in the
    /// directory that a recursion reads, and `None` for the operands.
    fn compare(
        &mut self,
        left: &Path,
        right: &Path,
        present: Option<[bool; 2]>,
        out: &mut impl Write,
    ) -> Result<u8> {
        let root = present.is_none();
        let names = [left, right].map(|path| path.as_os_str().as_bytes());
        let [a, b] = names;
        let mut info = [left, right].map(|path| Some(self.metadata(path)));
        match present {
            // Only what a directory lacks may stand for an empty file. A name
            // that is there, and leads to nothing, is an error.
            Some(present) => {
                for (info, present) in info.iter_mut().zip(present) {
                    info.take_if(|_| !present);
                }
            }
            None => {
                let found = info.each_ref().map(|m| matches!(m, Some(Ok(_))));
                for i in 0..2 {
                    let empty =
                        self.has("new-file") || i == 0 && self.has("unidirectional-new-file");
                    info[i].take_if(|m| {
                        let gone = matches!(m, Err(e) if e.kind() == io::ErrorKind::NotFound);
                        let other = [a, b][1 - i] == b"-" || found[1 - i];
                        gone && empty && other
                    });
                }
            }
        }
        let mut failed = false;
        let [ma, mb] = [(left, info[0].take()), (right, info[1].take())].map(|(path, m)| {
            m.and_then(|m| {
                m.map_err(|e| {
                    report_after(out, &file_error(path, e));
                    failed = true;
                })
                .ok()
            })
        });
        if failed {
            return Ok(2);
        }
        // The messages call the files by their labels.
        let mut labels = self.p.options.iter().filter(|o| o.name == "label");
        let [a, b] = [a, b].map(|name| {
            let label = labels.next().and_then(|o| o.value);
            label.map_or(name, OsStrExt::as_bytes).to_vec()
        });
        let (a, b) = (a.as_slice(), b.as_slice());
        let da = ma.as_ref().is_some_and(fs::Metadata::is_dir);
        let db = mb.as_ref().is_some_and(fs::Metadata::is_dir);
        let emit = |out: &mut dyn Write, parts: &[&[u8]]| {
            out.write_all(&parts.concat())
                .map_err(|e| bu_diag::file_error(&e).into_bytes())
        };
        let brief = self.has("brief");
        let merged =
            self.has("ifdef") || self.p.options.iter().any(|o| o.name.ends_with("-format"));
        let link = |m: &Option<fs::Metadata>| m.as_ref().is_some_and(fs::Metadata::is_symlink);
        // Links are only said to differ, in every format.
        let columns =
            matches!(self.format, Format::SideBySide(_)) && !self.has("suppress-common-lines");
        let common_output = !(brief || link(&ma) && link(&mb)) && (columns || merged);
        let mut same = false;
        if let (Some(ma), Some(mb)) = (&ma, &mb) {
            // A file is equal to itself, and only a format that shows what is
            // common needs to read it.
            same = (ma.dev(), ma.ino()) == (mb.dev(), mb.ino())
                && ((names[0] == b"-") == (names[1] == b"-") || whole_input());
            // So is a device that has two names.
            let device = |m: &fs::Metadata| {
                let t = m.file_type();
                (t.is_char_device() || t.is_block_device()).then(|| (t.is_block_device(), m.rdev()))
            };
            let twin = !root && device(ma).is_some() && device(ma) == device(mb);
            if (same || twin) && !common_output && !(da && merged) {
                if !da && self.has("report-identical-files") {
                    emit(out, &[b"Files ", a, b" and ", b, b" are identical\n"])?;
                }
                return Ok(0);
            }
            if da != db
                || ma.is_symlink() != mb.is_symlink()
                || !root && (special(ma) || special(mb))
            {
                emit(
                    out,
                    &[
                        b"File ",
                        a,
                        b" is ",
                        kind(ma).as_bytes(),
                        b" while file ",
                        b,
                        b" is ",
                        kind(mb).as_bytes(),
                        b"\n",
                    ],
                )?;
                return Ok(1);
            }
        }
        if da || db {
            if merged {
                return Err(MERGED_DIRECTORIES.into());
            }
            if !root && !self.has("recursive") {
                emit(
                    out,
                    &[
                        b"Common subdirectories: ",
                        names[0],
                        b" and ",
                        names[1],
                        b"\n",
                    ],
                )?;
                return Ok(0);
            }
            let ids: HashSet<_> = [&ma, &mb]
                .into_iter()
                .enumerate()
                .filter_map(|(i, m)| m.as_ref().map(|m| (i, m.dev(), m.ino())))
                .collect();
            if !ids.is_disjoint(&self.active) {
                return Err("recursive directory loop".into());
            }
            self.active.extend(ids.iter().copied());
            let r = self.tree(left, right, [ma.is_some(), mb.is_some()], root, out);
            for id in ids {
                self.active.remove(&id);
            }
            return r;
        }
        // An empty file cannot stand for a link.
        for (m, other, path) in [(&ma, &mb, left), (&mb, &ma, right)] {
            if m.is_none() && link(other) && path != Path::new("-") {
                return Err(file_error(path, io::ErrorKind::NotFound.into()));
            }
        }
        let open = |name: &Path, m: Option<&fs::Metadata>| -> Result<Box<dyn BufRead>> {
            if m.is_some_and(|m| m.is_symlink()) {
                return fs::read_link(name)
                    .map(|v| {
                        Box::new(io::Cursor::new(v.as_os_str().as_encoded_bytes().to_vec()))
                            as Box<dyn BufRead>
                    })
                    .map_err(|e| bu_diag::file_error(&e).into_bytes());
            }
            if m.is_none() && name != Path::new("-") {
                return Ok(Box::new(io::empty()));
            }
            if let Some(m) = m.filter(|m| m.is_file() && name != Path::new("-")) {
                let small = pairs::small(name, m.len()).map_err(|e| file_error(name, e))?;
                if let Some(data) = small {
                    return Ok(Box::new(io::Cursor::new(data)));
                }
            }
            bu_io::input(name.as_os_str()).map_err(|e| file_error(name, e))
        };
        let exact = self.exact();
        let script = matches!(self.format, Format::Ed | Format::ForwardEd) && !(brief && exact);
        let report = |out: &mut dyn Write, different: bool| -> Result<u8> {
            if different {
                let (prefix, a, b) = if link(&ma) && link(&mb) {
                    ("Symbolic links", names[0], names[1])
                } else if brief {
                    ("Files", a, b)
                } else {
                    ("Binary files", a, b)
                };
                emit(
                    out,
                    &[prefix.as_bytes(), b" ", a, b" and ", b, b" differ\n"],
                )?;
            } else if self.has("report-identical-files") {
                emit(out, &[b"Files ", a, b" and ", b, b" are identical\n"])?;
            }
            Ok(different.into())
        };
        // As in the original, two sizes are enough for -q, also where a file cannot be read.
        if let (true, Some(ma), Some(mb)) = (brief && exact && left != right, &ma, &mb) {
            let sized = pairs::is_sized(ma) && pairs::is_sized(mb);
            if sized && ma.len() != mb.len() && (!names.contains(&&b"-"[..]) || whole_input()) {
                return report(out, true);
            }
        }
        let first = open(left, ma.as_ref());
        if left == right && !common_output {
            first?;
            return report(out, false);
        }
        let mut second = None;
        if left != right && !same {
            match open(right, mb.as_ref()) {
                Ok(file) => second = Some(file),
                Err(e) => {
                    if let Err(e) = first {
                        report_after(out, &e);
                    }
                    return Err(e);
                }
            }
        }
        let mut first = first?;
        let err = |e: io::Error| bu_diag::file_error(&e).into_bytes();
        let mut x = vec![];
        let mut y = vec![];
        if let Some(other) = second.as_mut() {
            if brief && exact
                || ma.as_ref().is_some_and(fs::Metadata::is_symlink)
                    && mb.as_ref().is_some_and(fs::Metadata::is_symlink)
            {
                return report(out, differ(&mut first, other).map_err(err)?);
            }
            first.by_ref().take(4096).read_to_end(&mut x).map_err(err)?;
            other.by_ref().take(4096).read_to_end(&mut y).map_err(err)?;
            if !self.has("text") && (x.contains(&0) || y.contains(&0)) {
                return report(out, x != y || differ(&mut first, other).map_err(err)?);
            }
            // Only regular files can be read again if a long common prefix ends.
            if !common_output
                && !script
                && x == y
                && left != Path::new("-")
                && right != Path::new("-")
                && ma.as_ref().is_some_and(fs::Metadata::is_file)
                && mb.as_ref().is_some_and(fs::Metadata::is_file)
            {
                // Two sizes that differ say as much.
                let known = |m: &Option<fs::Metadata>| {
                    m.as_ref().filter(|m| pairs::is_sized(m)).map(|m| m.len())
                };
                let sizes = known(&ma).zip(known(&mb));
                if sizes.is_none_or(|(one, other)| one == other) {
                    if !differ(&mut first, other).map_err(err)? {
                        return report(out, false);
                    }
                    first = open(left, ma.as_ref())?;
                    *other = open(right, mb.as_ref())?;
                    x.clear();
                    y.clear();
                }
            }
            reserve(&mut y, mb.as_ref());
            other.read_to_end(&mut y).map_err(err)?;
        }
        reserve(&mut x, ma.as_ref());
        first.read_to_end(&mut x).map_err(err)?;
        if second.is_none() {
            if !self.has("text") && x.iter().take(4096).any(|&c| c == 0) {
                return report(out, false);
            }
            y.clone_from(&x);
        }
        // Scripts compare complete lines, but report each missing newline behind their commands.
        let mut incomplete = Vec::new();
        if script {
            for (name, data) in [(a, &mut x), (b, &mut y)] {
                if !data.is_empty() && !data.ends_with(b"\n") {
                    data.push(b'\n');
                    incomplete.push([name, b": No newline at end of file\n"].concat());
                }
            }
        }
        let status = |out: &mut _, status| {
            incomplete.iter().for_each(|e| report_after(out, e));
            if incomplete.is_empty() {
                status
            } else {
                2
            }
        };
        if !common_output && x == y {
            return if incomplete.is_empty() {
                report(out, false)
            } else {
                Ok(status(out, 0))
            };
        }
        let ignored = |s: &[u8]| {
            self.ignore
                .iter()
                .any(|re| re.is_match_bytes(s).unwrap_or(false))
        };
        let d = bu_diff::compare(
            &x,
            &y,
            &bu_diff::Options {
                ignore_case: self.has("ignore-case"),
                ignore_blank: self.has("ignore-blank-lines"),
                ignore: (!self.ignore.is_empty()).then_some(&ignored),
                strip_trailing_cr: self.has("strip-trailing-cr"),
                minimal: self.has("minimal"),
                speed_large_files: self.has("speed-large-files"),
                space: if self.has("ignore-all-space") {
                    bu_diff::Space::All
                } else if self.has("ignore-space-change") {
                    bu_diff::Space::Changes
                } else {
                    bu_diff::Space::Exact
                },
                // The captured -EZ combination uses -Z's comparison.
                tab_width: (self.has("ignore-tab-expansion") && !self.has("ignore-trailing-space"))
                    .then_some(self.tab),
                trim_end: self.has("ignore-trailing-space"),
                horizon: self.raw("horizon-lines").and_then(count).unwrap_or(0).max(
                    match self.format {
                        Format::Context(n) | Format::Unified(n) => n,
                        _ => 0,
                    },
                ),
                anchors: bu_diff::Anchors::None,
                by_indent: false,
            },
        );
        let different = d.different();
        if brief {
            let differs = report(out, different)?;
            return Ok(status(out, differs));
        }
        {
            let mut bytes = self.render(&d, left, right);
            if self.has("paginate") {
                let pages = self.paginate(&bytes, a, b)?;
                self.pages.extend(pages);
                bytes.clear();
            }
            // Two columns are announced even where they are empty.
            if !root && !self.has("paginate") && (columns || !bytes.is_empty()) {
                let (left, right) = (header_path(a), header_path(b));
                emit(out, &[&self.header, b" ", &left, b" ", &right, b"\n"])?;
            }
            out.write_all(&bytes).map_err(output_error)?;
        }
        if !different && self.has("report-identical-files") {
            emit(out, &[b"Files ", a, b" and ", b, b" are identical\n"])?
        }
        Ok(status(out, different.into()))
    }
    /// Compare two directories, one of which may not be there.
    fn tree(
        &mut self,
        a: &Path,
        b: &Path,
        there: [bool; 2],
        root: bool,
        out: &mut impl Write,
    ) -> Result<u8> {
        // Most files of two trees are the same. Those need no more than that, unless the
        // format shows what is common, or says that a last line has no end.
        let brief = self.has("brief");
        let quick = (brief
            || matches!(
                self.format,
                Format::Normal | Format::Unified(_) | Format::Context(_)
            ))
            && self.exact()
            && !self.has("ifdef")
            && !self.has("label")
            && !self.p.options.iter().any(|o| o.name.ends_with("-format"));
        // A pair of directories stays open for each level of these. Deeper ones are closed
        // before those in them are opened.
        let quick = quick && self.active.len() <= bu_sys::shell::most_open();
        let fold = self
            .p
            .options
            .iter()
            .rev()
            .find(|o| o.name.ends_with("ignore-file-name-case"))
            .is_some_and(|o| o.name == "ignore-file-name-case");
        let mut held = [None, None];
        for (i, dir) in [a, b].into_iter().enumerate().filter(|(i, _)| there[*i]) {
            let at = bu_sys::Entry {
                parent: None,
                name: dir,
            };
            match at.open_read(true, true) {
                Ok(open) => held[i] = Some(open),
                Err(e) => report_after(out, &file_error(dir, e)),
            }
        }
        if held
            .iter()
            .zip(there)
            .any(|(open, there)| open.is_some() != there)
        {
            return Ok(2);
        }
        let mut lists = [Vec::new(), Vec::new()];
        let first = self.raw("starting-file").filter(|_| root);
        for (list, open) in lists.iter_mut().zip(&held) {
            if let Some(open) = open {
                bu_sys::children_into(open, list).map_err(|e| bu_diag::file_error(&e))?;
            }
            list.retain(|child| {
                !self
                    .exclude
                    .iter()
                    .any(|p| bu_walk::matches(p, &child.name))
                    && first.is_none_or(|first| {
                        let name = child.name.as_encoded_bytes();
                        let order = self.collation().compare(name, first.as_encoded_bytes());
                        order.is_ge()
                    })
            });
        }
        let pairs = pairs::pairs(&mut lists, fold, self.collation());
        let held = match held {
            [Some(l), Some(r)] if quick => Some([l, r]),
            held => {
                drop(held);
                None
            }
        };
        let identical = self.has("report-identical-files");
        let mut status = 0;
        for [l, r] in pairs {
            let l = l.map(|at| &lists[0][at]);
            let r = r.map(|at| &lists[1][at]);
            if let (Some([dl, dr]), Some(l), Some(r)) = (&held, l, r) {
                if l.kind == bu_sys::S_IFREG && r.kind == bu_sys::S_IFREG {
                    let pair = [pairs::entry(dl, l), pairs::entry(dr, r)];
                    let same = self.rooms.same(pair, brief);
                    let said: Option<&[u8]> = match same {
                        Some(true) if !identical => continue,
                        Some(true) => Some(b" are identical\n"),
                        Some(false) if brief => Some(b" differ\n"),
                        _ => None,
                    };
                    if let Some(said) = said {
                        let [l, r] = [(a, l), (b, r)].map(|(dir, child)| dir.join(&child.name));
                        let [l, r] = [&l, &r].map(|path| path.as_os_str().as_bytes());
                        out.write_all(&[b"Files ", l, b" and ", r, said].concat())
                            .map_err(|e| bu_diag::file_error(&e))?;
                        status = status.max((same == Some(false)).into());
                        continue;
                    }
                }
            }
            let l = l.map(|child| &child.name);
            let r = r.map(|child| &child.name);
            let Some(name) = l.or(r) else { continue };
            let dir = if l.is_some() { a } else { b };
            let assume_empty =
                self.has("new-file") || l.is_none() && self.has("unidirectional-new-file");
            let mut only = false;
            if l.is_none() || r.is_none() {
                only = !assume_empty;
                if assume_empty {
                    let path = dir.join(name);
                    match self.metadata(&path) {
                        Ok(m) => only = special(&m),
                        Err(e) => {
                            report_after(out, &file_error(&path, e));
                            status = 2;
                            continue;
                        }
                    }
                }
            }
            if only {
                out.write_all(
                    &[
                        b"Only in ".as_slice(),
                        dir.as_os_str().as_bytes(),
                        b": ",
                        name.as_bytes(),
                        b"\n",
                    ]
                    .concat(),
                )
                .map_err(|e| bu_diag::file_error(&e))?;
                status = status.max(1);
                continue;
            }
            let left = Path::new(a).join(l.unwrap_or(name));
            let right = Path::new(b).join(r.unwrap_or(name));
            match self.compare(&left, &right, Some([l.is_some(), r.is_some()]), out) {
                Ok(n) => status = status.max(n),
                Err(e) => {
                    report_after(out, &e);
                    status = 2;
                }
            }
        }
        Ok(status)
    }
}
