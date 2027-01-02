//! Paginate text or print files in parallel columns (GNU coreutils §4.2).
#![forbid(unsafe_code)]
use bu_bytes::ByteSlice;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_time::{Times, Timestamp, Zone};
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    io::{self, BufRead, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};
const DIAG: Diagnostics<'_> = Diagnostics("pr");
const HELP: &str = "\
Usage: pr [OPTION]... [FILE]...
Prepare pages from each FILE, reading standard input for - or no files.
  -COLUMNS, --columns=N        fill N columns down the page
  -a, --across                 fill columns from left to right
  -d, --double-space          insert a blank line after each row
  -o, --indent=N              indent output by N spaces
  -s, --separator[=CHAR]      separate columns with CHAR (default tab)
  -S, --sep-string[=STRING]   put STRING between columns that keep their width
  -b                          accepted: a last page always has balanced columns
  -J, --join-lines            print full lines across columns
  -e, --expand-tabs[=CHAR[N]] expand input tabs
  -i, --output-tabs[=CHAR[N]] replace spaces with tabs
  -c, --show-control-chars    show control characters as ^X, and other bytes in octal
  -v, --show-nonprinting      escape nonprinting bytes in octal
      --pages=FIRST[:LAST]    print only the selected pages (or +FIRST[:LAST])
  -m, --merge                  place input files side by side
  -l, --length=N               lines per page including margins (66)
  -w, --width=N                set header and multi-column width (72)
  -W, --page-width=N           also clip single-column lines
  -n, --number-lines[=SEP[DIGITS]]  prefix lines with a number (5 digits, tab)
  -N, --first-line-number=N    number the first line N
  -t, --omit-header            drop top and bottom margins
  -T, --omit-pagination        also discard form feeds
  -h, --header=TEXT            replace the file name in page headings
  -D, --date-format=FORMAT     set the date style in page headings
  -F, -f, --form-feed          end each page with a form feed
  -r, --no-file-warnings       silence file open errors
      --help                   display these instructions
      --version                display the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("double-space", Some('d'), Arg::Flag),
    Spec::new("indent", Some('o'), Arg::Required),
    Spec::new("separator", Some('s'), Arg::Optional),
    Spec::new("sep-string", Some('S'), Arg::Optional),
    Spec::short_only("balance", 'b'),
    Spec::new("join-lines", Some('J'), Arg::Flag),
    Spec::new("expand-tabs", Some('e'), Arg::Optional),
    Spec::new("output-tabs", Some('i'), Arg::Optional),
    Spec::new("show-control-chars", Some('c'), Arg::Flag),
    Spec::new("show-nonprinting", Some('v'), Arg::Flag),
    Spec::new("pages", None, Arg::Required),
    Spec::new("columns", None, Arg::Required),
    Spec::new("across", Some('a'), Arg::Flag),
    Spec::new("merge", Some('m'), Arg::Flag),
    Spec::new("length", Some('l'), Arg::Required),
    Spec::new("width", Some('w'), Arg::Required),
    Spec::new("page-width", Some('W'), Arg::Required),
    Spec::new("number-lines", Some('n'), Arg::Optional),
    Spec::new("first-line-number", Some('N'), Arg::Required),
    Spec::new("omit-header", Some('t'), Arg::Flag),
    Spec::new("omit-pagination", Some('T'), Arg::Flag),
    Spec::new("header", Some('h'), Arg::Required),
    Spec::new("date-format", Some('D'), Arg::Required),
    Spec::new("form-feed", Some('F'), Arg::Flag),
    Spec::short_only("form-feed", 'f'),
    Spec::new("no-file-warnings", Some('r'), Arg::Flag),
    // The digits of -COLUMNS, which may stand among other letters.
    Spec::short_only("0", '0'),
    Spec::short_only("1", '1'),
    Spec::short_only("2", '2'),
    Spec::short_only("3", '3'),
    Spec::short_only("4", '4'),
    Spec::short_only("5", '5'),
    Spec::short_only("6", '6'),
    Spec::short_only("7", '7'),
    Spec::short_only("8", '8'),
    Spec::short_only("9", '9'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// How -c and -v show the bytes that do not print.
#[derive(Clone, Copy, Default, PartialEq)]
enum Escape {
    #[default]
    None,
    Caret,
    Octal,
}
impl Escape {
    fn bytes(self, raw: &[u8]) -> Option<impl Iterator<Item = String> + '_> {
        if self == Self::None || raw == b"\t" || matches!(raw, [b' '..=b'~']) {
            return None;
        }
        Some(raw.iter().map(move |&b| match b {
            0..32 | 127 if self == Self::Caret => format!("^{}", char::from(b ^ 64)),
            _ => format!("\\{b:03o}"),
        }))
    }
}

#[derive(Default)]
struct Layout {
    indent: usize,
    double: bool,
    join: bool,
    /// Several columns turn input tabs to spaces, unless a tab stands between them.
    expand: bool,
    /// Whether -s or -J joins the columns with `separator` instead of gaps.
    separated: bool,
    /// What stands between columns, or none for -s alone with a page width.
    separator: Option<Vec<u8>>,
    /// Whether separated columns keep their widths, as with -s and a width.
    align: bool,
    input_tab: Option<(u8, usize)>,
    output_tab: Option<(u8, usize)>,
    escape: Escape,
    first: usize,
    last: Option<usize>,
}

struct Style<'a> {
    layout: Layout,
    length: usize,
    width: usize,
    columns: usize,
    merge: bool,
    across: bool,
    header: Option<&'a [u8]>,
    date: &'a [u8],
    margins: bool,
    discard: bool,
    feed: bool,
    clip: bool,
    number: Option<(u8, usize)>,
    /// The number of the first line that is printed, if -N gives it.
    start: Option<isize>,
}

const TOO_LARGE: &str = ": Value too large for defined data type";
/// The number that is all of `value`, or else what to say after the value.
fn number(value: &[u8], least: isize) -> Result<isize, &'static str> {
    let text = value.trim_ascii_start();
    let digits = text.strip_prefix(b"-").or(text.strip_prefix(b"+"));
    let digits = digits.unwrap_or(text);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err("");
    }
    let number = std::str::from_utf8(text).ok().and_then(|s| s.parse().ok());
    match number {
        Some(n) if (least..=i32::MAX as isize).contains(&n) => Ok(n),
        Some(n) if n < least && n >= i32::MIN as isize && least > 0 => {
            Err(": Numerical result out of range")
        }
        _ => Err(TOO_LARGE),
    }
}
fn positive(value: &[u8], name: &str) -> Result<usize, ExitCode> {
    number(value, 1)
        .map(isize::unsigned_abs)
        .map_err(|why| DIAG.error(format_args!("{name}: ‘{}’{why}", value.diagnostic()), 1))
}
/// The character and the number that -e, -i, and -n take. `usual` has those that an
/// earlier one of these options gave.
fn pair(value: &[u8], usual: (u8, usize), option: char) -> Result<(u8, usize), ExitCode> {
    let (ch, digits) = match value.split_first() {
        Some((&c, rest)) if !c.is_ascii_digit() => (c, rest),
        _ => (usual.0, value),
    };
    if digits.is_empty() {
        return Ok((ch, usual.1));
    }
    number(digits, 1)
        .map(|n| (ch, n.unsigned_abs()))
        .map_err(|why| {
            let why = if why == TOO_LARGE { why } else { "" };
            DIAG.usage(
                format_args!(
                    "'-{option}' extra characters or invalid number in the argument: ‘{}’{why}",
                    digits.diagnostic()
                ),
                1,
            )
        })
}

/// The range of `--pages=FIRST[:LAST]` or `+FIRST[:LAST]`. `None` is one that
/// has no pages or that something follows, and with a plus sign that is a file.
fn pages(range: &[u8], option: &str) -> Result<Option<(usize, Option<usize>)>, ExitCode> {
    let mut rest = range;
    let refuse = |start: &str, end: &str| {
        let range = bu_quote::diagnostic(OsStr::from_bytes(range));
        DIAG.error(format_args!("{start}{option} argument {range}{end}"), 1)
    };
    let number = |rest: &mut &[u8]| {
        let skipped = rest.trim_ascii_start();
        let digits = skipped.strip_prefix(b"+").unwrap_or(skipped);
        let end = digits
            .iter()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(digits.len());
        if end == 0 {
            return Err(refuse("invalid ", ""));
        }
        let after = &digits[end..];
        *rest = after;
        std::str::from_utf8(&digits[..end])
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or_else(|| refuse("", " too large"))
    };
    let first = number(&mut rest)?;
    let mut last = None;
    if let Some(more) = rest.strip_prefix(b":") {
        rest = more;
        last = Some(number(&mut rest)?);
        if !rest.is_empty() {
            return Err(refuse("invalid suffix in ", ""));
        }
    }
    let known = rest.is_empty() && first != 0 && last.is_none_or(|last| last >= first);
    Ok(known.then_some((first, last)))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return DIAG.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    run(&args).unwrap_or_else(|e| e)
}
fn run(args: &[OsString]) -> Result<ExitCode, ExitCode> {
    let p =
        bu_opt::parse_native(OPTIONS, args, false, |_| false).map_err(|e| DIAG.usage_os(&e, 1))?;
    let mut style = Style {
        layout: Layout::default(),
        length: 66,
        width: 72,
        columns: 1,
        merge: false,
        across: false,
        header: None,
        date: b"%Y-%m-%d %H:%M",
        margins: true,
        discard: false,
        feed: false,
        clip: false,
        number: None,
        start: None,
    };
    let mut quiet = false;
    let mut string = None;
    let mut columns = String::new();
    let mut digits = false;
    let (mut width_given, mut page_width, mut uncut) = (false, false, false);
    for opt in &p.options {
        let val = opt.value.unwrap_or_default().as_bytes();
        let after_digit = std::mem::take(&mut digits);
        match opt.name {
            "help" => return Ok(DIAG.help(HELP, 0)),
            "version" => return Ok(DIAG.version(env!("CARGO_PKG_VERSION"), 0)),
            "double-space" => style.layout.double = true,
            "indent" => {
                style.layout.indent = number(val, 0).map(isize::unsigned_abs).map_err(|why| {
                    let val = val.diagnostic();
                    DIAG.error(
                        format_args!("'-o MARGIN' invalid line offset: ‘{val}’{why}"),
                        1,
                    )
                })?
            }
            "balance" => (),
            "join-lines" => style.layout.join = true,
            "separator" => {
                style.layout.separated = true;
                style.layout.separator = (!val.is_empty()).then(|| val.to_vec())
            }
            "sep-string" => string = Some(val.to_vec()),
            "show-control-chars" => {
                if style.layout.escape == Escape::None {
                    style.layout.escape = Escape::Caret
                }
            }
            "show-nonprinting" => style.layout.escape = Escape::Octal,
            "expand-tabs" | "output-tabs" => {
                if opt.name == "expand-tabs" {
                    let usual = style.layout.input_tab.unwrap_or((b'\t', 8));
                    style.layout.input_tab = Some(pair(val, usual, 'e')?);
                } else {
                    let usual = style.layout.output_tab.unwrap_or((b'\t', 8));
                    style.layout.output_tab = Some(pair(val, usual, 'i')?);
                }
            }
            "pages" => {
                let Some((first, last)) = pages(val, "--pages")? else {
                    return Err(
                        DIAG.error(format_args!("invalid page range ‘{}’", val.diagnostic()), 1)
                    );
                };
                (style.layout.first, style.layout.last) = (first, last);
            }
            "merge" => style.merge = true,
            "across" => style.across = true,
            "columns" => style.columns = positive(val, "invalid number of columns")?,
            "width" | "page-width" => {
                let name = match opt.name {
                    "width" => "'-w PAGE_WIDTH' invalid number of characters",
                    _ => "'-W PAGE_WIDTH' invalid number of characters",
                };
                let width = positive(val, name)?;
                // -W sets the width whichever comes last.
                if opt.name == "page-width" || !page_width {
                    style.width = width;
                }
                page_width |= opt.name == "page-width";
                // A -w after it lets single columns run on again.
                uncut = opt.name == "width";
                width_given = true;
            }
            "length" => style.length = positive(val, "'-l PAGE_LENGTH' invalid number of lines")?,
            "number-lines" => {
                let usual = style.number.unwrap_or((b'\t', 5));
                style.number = Some(pair(val, usual, 'n')?)
            }
            "first-line-number" => {
                let start = number(val, i32::MIN as isize).map_err(|why| {
                    let val = val.diagnostic();
                    DIAG.error(
                        format_args!("'-N NUMBER' invalid starting line number: ‘{val}’{why}"),
                        1,
                    )
                })?;
                style.start = Some(start);
            }
            "header" => style.header = Some(val),
            "date-format" => style.date = val,
            "omit-pagination" => {
                style.margins = false;
                style.discard = true;
            }
            "omit-header" => {
                style.margins = false;
                style.discard = false;
            }
            "form-feed" => style.feed = true,
            "no-file-warnings" => quiet = true,
            digit => {
                if !after_digit {
                    columns.clear();
                }
                columns.push_str(digit);
                digits = true;
            }
        }
    }
    if !columns.is_empty() {
        style.columns = positive(columns.as_bytes(), "invalid number of columns")?;
    }
    let mut files = Vec::new();
    let mut positional = false;
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    for path in p.operands {
        let place = args[..end]
            .iter()
            .position(|a| std::ptr::eq(a.as_os_str(), path));
        if let (Some(place), Some(range)) = (place, path.as_bytes().strip_prefix(b"+")) {
            // The old form names a file once a range is there.
            let ranged = |a: &OsString| a == "--pages" || a.as_bytes().starts_with(b"--pages=");
            let earlier = positional || args[..place].iter().any(ranged);
            if !earlier {
                if let Some(range) = pages(range, "+")? {
                    positional = true;
                    if !args[place..end].iter().any(ranged) {
                        (style.layout.first, style.layout.last) = range;
                    }
                    continue;
                }
            }
        }
        files.push(path)
    }
    if files.is_empty() {
        files.push(OsStr::new("-"))
    }
    let columns_given = !columns.is_empty() || p.options.iter().any(|o| o.name == "columns");
    if style.merge && (columns_given || style.across) {
        let why = if columns_given {
            "cannot specify number of columns when printing in parallel"
        } else {
            "cannot specify both printing across and printing in parallel"
        };
        return Err(DIAG.error(why, 1));
    }
    if style.length <= 10 {
        style.margins = false;
        style.discard = false;
    }
    // One column, or one file that -m prints by itself, is cut only where a
    // width is given.
    let several = style.columns > 1 || style.merge && files.len() > 1;
    let multi = several || (columns_given || style.merge) && width_given;
    style.clip = page_width && !uncut;
    if let Some(string) = string {
        // The string replaces what -s asked for. The columns keep their width,
        // unless -J lets them go.
        let tab = string == b"\t" && !style.layout.join;
        style.layout.separator = Some(if tab { vec![b' '] } else { string });
        style.layout.separated = style.layout.join;
        style.clip |= multi;
        style.clip &= !style.layout.join;
    } else if style.layout.join || style.layout.separated {
        // pr(1): -s alone separates with a tab without -w and with no
        // character with it, and keeps truncating columns when -w is set.
        // -J turns truncation off.
        let bare = style.layout.separated && style.layout.separator.is_none();
        if !(bare && width_given) {
            style.layout.separator.get_or_insert(vec![b'\t']);
        }
        style.layout.separated = true;
        style.clip &= !style.layout.join;
        style.clip |= width_given && multi && !style.layout.join;
        style.layout.align = style.clip && multi;
    } else {
        style.clip |= multi;
    }
    style.layout.expand = style.layout.separator.as_deref() != Some(b"\t");
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for group in files.chunks(if style.merge { files.len() } else { 1 }) {
            let mut inputs = Vec::new();
            // Repeated dashes take their lines from the same standard input.
            let mut columns = Vec::new();
            let mut stdin = None;
            for &path in group {
                if let (true, Some(index)) = (path == "-", stdin) {
                    columns.push(index);
                    continue;
                }
                match bu_io::input(path) {
                    Ok(input) => {
                        let mut name = bu_diag::input_name(path);
                        if path == "-" {
                            stdin = Some(inputs.len());
                            name = "'standard input'".into();
                        }
                        columns.push(inputs.len());
                        inputs.push(Box::new(bu_diag::Labeled::new(name, input)) as Input);
                    }
                    Err(e) => {
                        failed = true;
                        if !quiet {
                            DIAG.error(
                                format_args!(
                                    "{}: {}",
                                    bu_diag::input_name(path),
                                    bu_diag::file_error(&e)
                                ),
                                1,
                            );
                        }
                    }
                }
            }
            if !inputs.is_empty() {
                style.print(inputs, &columns, group[0], out)?;
            }
        }
        Ok(())
    });
    Ok(DIAG.finish(result, failed.into()))
}

fn date(file: Option<&OsStr>, fmt: &[u8]) -> io::Result<Vec<u8>> {
    let time = if let Some(name) = file {
        let meta = std::fs::metadata(name)?;
        Timestamp::new(meta.mtime(), meta.mtime_nsec() as u32)
    } else {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        Timestamp::new(now.as_secs() as i64, now.subsec_nanos())
    }
    .map_err(|_| io::Error::other("time out of range"))?;
    let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
    zone.format_in(time, fmt, &Times::current())
        .map_err(|_| io::Error::other("invalid date format"))
}

/// A file, or standard input for one or more dashes.
type Input = Box<dyn BufRead>;

fn form_feed(input: &mut Input) -> io::Result<()> {
    input.consume(1);
    if input.fill_buf()?.first() == Some(&b'\n') {
        input.consume(1)
    }
    Ok(())
}

/// The lines that one file gives, a page at a time. A form feed ends a
/// partial line and the page, and can be followed by one newline. Repeated
/// dashes share an input, but each ends its own page.
struct Source {
    input: usize,
    lines: usize,
    limit: usize,
    /// The page ended at its line limit, so the next one can start with a
    /// form feed that does not add a page.
    full: bool,
    feed: bool,
    ended: bool,
    /// The last line had no end.
    cut: bool,
}
impl Source {
    fn new(input: usize, limit: usize) -> Self {
        Self {
            input,
            lines: 0,
            limit,
            full: false,
            feed: false,
            ended: false,
            cut: false,
        }
    }
    fn next_page(&mut self) {
        self.full = self.lines == self.limit;
        self.lines = 0;
        self.feed = false;
        self.ended = false;
    }
    /// Whether another line starts on this page.
    fn line(&mut self, inputs: &mut [Input]) -> io::Result<bool> {
        let input = &mut inputs[self.input];
        while !self.ended {
            if self.lines == self.limit {
                self.ended = true;
                break;
            }
            match input.fill_buf()?.first() {
                None => self.ended = true,
                Some(12) => {
                    form_feed(input)?;
                    self.ended = self.lines != 0 || !self.full;
                    self.feed = self.ended;
                    self.full = false;
                }
                Some(_) => break,
            }
        }
        Ok(!self.ended)
    }
    /// Pass on the line in pieces as they arrive.
    fn read(
        &mut self,
        inputs: &mut [Input],
        mut take: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let input = &mut inputs[self.input];
        self.lines += 1;
        loop {
            let bytes = input.fill_buf()?;
            let end = bytes.iter().position(|&c| c == b'\n' || c == 12);
            let (n, delimiter) = match end {
                Some(n) => (n, Some(bytes[n])),
                None => (bytes.len(), None),
            };
            if n == 0 && delimiter.is_none() {
                self.cut = true;
                return Ok(());
            }
            take(&bytes[..n])?;
            input.consume(n);
            match delimiter {
                None => (),
                Some(12) => {
                    self.feed = true;
                    self.ended = true;
                    return form_feed(input);
                }
                Some(_) => {
                    input.consume(1);
                    return Ok(());
                }
            }
        }
    }
}

/// The length of a trailing character that needs more bytes.
fn unfinished(bytes: &[u8]) -> usize {
    (1..=bytes.len().min(3))
        .find(|n| {
            std::str::from_utf8(&bytes[bytes.len() - n..])
                .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
        })
        .unwrap_or(0)
}

/// Join a piece to the character that the last one left unfinished.
fn whole<'a>(partial: &mut Vec<u8>, piece: &'a [u8], last: bool) -> Cow<'a, [u8]> {
    // Most lines are one piece, and end in ASCII.
    if partial.is_empty() && (last || piece.last().is_none_or(u8::is_ascii)) {
        return Cow::Borrowed(piece);
    }
    let mut bytes = std::mem::take(partial);
    bytes.extend_from_slice(piece);
    if !last {
        *partial = bytes.split_off(bytes.len() - unfinished(&bytes));
    }
    Cow::Owned(bytes)
}

/// The length of the printable ASCII that starts these bytes, up to a space or not.
fn plain(bytes: &[u8], spaces: bool) -> usize {
    let end = bytes
        .iter()
        .position(|&b| !(b.is_ascii_graphic() || b == b' ' && spaces));
    end.unwrap_or(bytes.len())
}

/// The columns a character takes when this many of its column are in use, with a tab stop
/// every TAB columns.
fn advance(c: Option<char>, raw: &[u8], used: usize, tab: usize) -> usize {
    match c {
        Some('\t') => tab - used % tab,
        Some('\x08') => 0,
        _ => bu_screen::columns(raw),
    }
}

/// The part of a row that one line can fill. The line arrives in pieces.
struct Cell {
    start: usize,
    /// What a number in front of the text takes, which tabs of the input count too.
    before: usize,
    width: usize,
    /// The start of a character that the last piece did not finish.
    partial: Vec<u8>,
    full: bool,
}

// Defer spaces so that a run crossing a column boundary can become a tab.
struct Row<'a, W> {
    out: &'a mut W,
    /// Whether spaces become tabs in the output, and tabs spaces in the input.
    tabs: bool,
    expand: bool,
    layout: &'a Layout,
    pos: usize,
    sent: usize,
}
impl<W: Write> Row<'_, W> {
    /// Write the blank run up to `pos`: a single column as a space, a longer
    /// run with a tab at each stop it reaches.
    fn spaces(&mut self) -> io::Result<()> {
        let single = self.pos == self.sent + 1;
        while self.tabs && !single && self.sent < self.pos {
            let (ch, stop) = self.layout.output_tab.unwrap_or((b'\t', 8));
            let next = self.sent + stop - self.sent % stop;
            if next > self.pos {
                break;
            }
            self.out.write_all(&[ch])?;
            self.sent = next;
        }
        // The output can be past `pos` when a separated column overflowed;
        // then what follows is written where the output is.
        bu_io::pad(self.out, b' ', self.pos.saturating_sub(self.sent))?;
        self.sent = self.sent.max(self.pos);
        Ok(())
    }
    /// Write the string of -S. Its spaces can end up in a tab.
    fn string(&mut self, string: &[u8]) -> io::Result<()> {
        for &b in string {
            self.pos += 1;
            if b != b' ' {
                self.pos -= 1;
                self.spaces()?;
                self.out.write_all(&[b])?;
                self.pos += 1;
                self.sent += 1;
            }
        }
        Ok(())
    }
    /// Write a line number. Behind that of a column, a tab is so many spaces.
    fn number(
        &mut self,
        number: isize,
        (sep, digits): (u8, usize),
        column: bool,
    ) -> io::Result<()> {
        let text = number.to_string();
        self.pos += digits.saturating_sub(text.len());
        self.spaces()?;
        self.out
            .write_all(&text.as_bytes()[text.len().saturating_sub(digits)..])?;
        let shown = digits.min(text.len());
        self.pos += shown;
        self.sent += shown;
        if sep == b'\t' && column {
            self.pos += 8 - digits % 8;
        } else if sep == b' ' && self.tabs {
            // It can become part of a tab, and ends no line.
            self.pos += 1;
        } else {
            self.out.write_all(&[sep])?;
            if sep == b'\t' {
                self.pos += 8 - self.pos % 8;
                self.sent += 8 - self.sent % 8;
            } else {
                self.pos += 1;
                self.sent += 1;
            }
        }
        Ok(())
    }
    fn cell(&self, before: usize, width: usize) -> Cell {
        Cell {
            start: self.pos,
            before,
            width,
            partial: Vec::new(),
            full: false,
        }
    }
    fn text(&mut self, cell: &mut Cell, piece: &[u8], last: bool) -> io::Result<()> {
        if !self.tabs
            && cell.width == usize::MAX
            && self.layout.input_tab.is_none()
            && self.layout.escape == Escape::None
        {
            return self.out.write_all(piece);
        }
        if cell.full {
            return Ok(());
        }
        let bytes = whole(&mut cell.partial, piece, last);
        // Printable ASCII goes in runs, unless -e takes some of it for tabs.
        let input_tab = self.layout.input_tab;
        let bulk = input_tab.is_none_or(|(ch, _)| ch.is_ascii_control());
        let mut rest = &bytes[..];
        while !rest.is_empty() {
            let used = self.pos.saturating_sub(cell.start);
            let run = plain(rest, !self.tabs).min(cell.width.saturating_sub(used));
            if bulk && self.tabs && rest[0] == b' ' && used < cell.width {
                self.pos += 1;
                rest = &rest[1..];
                continue;
            }
            if bulk && run > 0 {
                self.spaces()?;
                self.out.write_all(&rest[..run])?;
                self.pos += run;
                self.sent += run;
                rest = &rest[run..];
                continue;
            }
            let Some(u) = rest.units().next() else {
                break;
            };
            let raw;
            (raw, rest) = rest.split_at(u.width());
            // A tab that starts the text goes a whole stop, as the original's does.
            let at = if used == 0 { 0 } else { cell.before + used };
            if let Some((_, stop)) = self.layout.input_tab.filter(|(ch, _)| raw == [*ch]) {
                let spaces = stop - at % stop;
                self.pos += spaces.min(cell.width.saturating_sub(used));
                if !self.tabs {
                    self.spaces()?;
                }
                continue;
            }
            // With another character for -e, tabs are still 8 columns.
            let expand = self.expand && raw == b"\t";
            if let Some(shown) = self.layout.escape.bytes(raw) {
                for byte in shown {
                    if self.pos.saturating_sub(cell.start) + byte.len() > cell.width {
                        cell.full = true;
                        return Ok(());
                    }
                    self.spaces()?;
                    self.out.write_all(byte.as_bytes())?;
                    self.pos += byte.len();
                    self.sent += byte.len();
                }
                continue;
            }
            let n = advance(u.scalar(), raw, at, 8);
            if u.scalar() == Some('\x08') {
                self.pos = self.pos.saturating_sub(1);
                self.sent = self.sent.min(self.pos);
            }
            if self.pos.saturating_sub(cell.start) + n > cell.width {
                cell.full = true;
                break;
            }
            if expand || self.tabs && raw == b" " {
                self.pos += n;
                if !self.tabs {
                    self.spaces()?
                }
            } else {
                self.spaces()?;
                self.out.write_all(raw)?;
                self.pos += n;
                self.sent += n;
            }
        }
        Ok(())
    }
    /// Copy a line from its source without holding it.
    fn line(
        &mut self,
        source: &mut Source,
        inputs: &mut [Input],
        before: usize,
        width: usize,
    ) -> io::Result<()> {
        let mut cell = self.cell(before, width);
        source.read(inputs, |piece| self.text(&mut cell, piece, false))?;
        if cell.partial.is_empty() {
            return Ok(());
        }
        self.text(&mut cell, &[], true)
    }
}

/// The most memory that the lines of a held page can use.
const PAGE: usize = 16 * 1024 * 1024;

/// The lines of one page, each cut where it leaves its cell.
#[derive(Default)]
struct Page {
    text: Vec<u8>,
    /// Where each line ends in the text.
    ends: Vec<u32>,
}
impl Page {
    fn line(&self, i: usize) -> &[u8] {
        let start = i.checked_sub(1).map_or(0, |i| self.ends[i]);
        &self.text[start as usize..self.ends[i] as usize]
    }
    fn check(&self) -> io::Result<()> {
        if self.text.len() + size_of_val(&self.ends[..]) > PAGE {
            return Err(io::Error::other("page too long to hold in columns"));
        }
        Ok(())
    }
    fn hold(
        &mut self,
        source: &mut Source,
        inputs: &mut [Input],
        before: usize,
        width: usize,
        tab: usize,
    ) -> io::Result<()> {
        // A backspace in the cell's first column can leave it.
        let mut col = 0isize;
        let mut partial = Vec::new();
        let mut full = false;
        let mut fit = |piece: &[u8], last| {
            if full {
                return Ok(());
            }
            let bytes = whole(&mut partial, piece, last);
            let mut rest = &bytes[..];
            while !rest.is_empty() {
                let used = col.max(0) as usize;
                let run = plain(rest, true).min(width.saturating_sub(used));
                if run > 0 && col >= 0 {
                    col += run as isize;
                    self.text.extend_from_slice(&rest[..run]);
                    rest = &rest[run..];
                    continue;
                }
                let Some(u) = rest.units().next() else {
                    break;
                };
                let raw;
                (raw, rest) = rest.split_at(u.width());
                let at = if used == 0 { 0 } else { before + used };
                let n = advance(u.scalar(), raw, at, tab);
                if used + n > width {
                    full = true;
                    break;
                }
                col += if u.scalar() == Some('\x08') {
                    -1
                } else {
                    n as isize
                };
                self.text.extend_from_slice(raw);
            }
            self.check()
        };
        source.read(inputs, |piece| fit(piece, false))?;
        fit(&[], true)?;
        self.ends.push(self.text.len() as u32);
        self.check()
    }
}

impl Style<'_> {
    fn print(
        &self,
        mut inputs: Vec<Input>,
        files: &[usize],
        name: &OsStr,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let file = (!self.merge && name != "-").then_some(name);
        let title = self
            .header
            .or_else(|| file.map(OsStr::as_bytes))
            .unwrap_or_default();
        let date = if self.margins {
            date(file, self.date)?
        } else {
            Vec::new()
        };
        let body = if self.margins {
            self.length - 10
        } else {
            self.length
        };
        let spacing = if self.layout.double { 2 } else { 1 };
        let height = (body / spacing).max(1);
        // An odd line has no place on a page of double-spaced rows.
        let body = height * spacing;
        let count = if self.merge {
            files.len()
        } else {
            self.columns
        };
        let num_width = self
            .number
            .map_or(0, |(sep, d)| d + if sep == b'\t' { 8 - d % 8 } else { 1 });
        let (left, before) = if self.merge {
            (num_width, 0)
        } else {
            (0, num_width)
        };
        // Columns are a space apart, or a separator apart, or adjoin when -s
        // has no character.
        let gap = match &self.layout.separator {
            Some(separator) => separator.len(),
            None => usize::from(!self.layout.separated),
        };
        let cell = self.width.saturating_sub(left + (count - 1) * gap) / count;
        let tabs = self.layout.output_tab.is_some() || count > 1;
        if count > 1 && cell == 0 && self.clip {
            return Err(io::Error::other("page width too narrow"));
        }
        let limit = if self.merge { height } else { height * count };
        let mut sources: Vec<_> = files.iter().map(|&i| Source::new(i, limit)).collect();
        let text_width = if self.clip {
            cell.saturating_sub(before).max(1)
        } else {
            usize::MAX
        };
        // Text that is not cut has tab stops of its own.
        let before = if self.clip { before } else { 0 };
        let titles = bu_screen::columns(&date) + bu_screen::columns(title);
        let mut first = self.start.unwrap_or(1);
        let mut margin = Vec::new();
        let mut row = Row {
            layout: &self.layout,
            out: &mut margin,
            pos: self.layout.indent,
            sent: 0,
            tabs,
            expand: false,
        };
        row.spaces()?;
        // The room for a held page, which the next one uses again.
        let mut room = Page::default();
        for page in 1..=self.layout.last.unwrap_or(usize::MAX) {
            let mut started = false;
            // A page that ended at its limit has another one after it, even if
            // that turns out to have no lines.
            let open = page == 1 || sources.iter().any(|s| s.feed || s.lines == s.limit);
            for source in &mut sources {
                source.next_page();
                started |= source.line(&mut inputs)? || source.feed;
            }
            if !started {
                let count = if open { page } else { page - 1 };
                if self.layout.first > count {
                    DIAG.error(
                        format_args!(
                            "starting page number {} exceeds page count {count}",
                            self.layout.first
                        ),
                        0,
                    );
                }
                break;
            }
            if page < self.layout.first {
                for source in &mut sources {
                    while source.line(&mut inputs)? {
                        source.read(&mut inputs, |_| Ok(()))?;
                    }
                }
                if self.start.is_none() {
                    first += sources.iter().map(|s| s.lines).max().unwrap_or(0) as isize;
                }
                continue;
            }
            if self.margins {
                let label = format!("Page {page}");
                let spaces = self.width.saturating_sub(titles + label.len()).max(2);
                out.write_all(&margin)?;
                out.write_all(b"\n\n")?;
                bu_io::pad(out, b' ', self.layout.indent)?;
                out.write_all(&date)?;
                bu_io::pad(out, b' ', spaces / 2)?;
                out.write_all(title)?;
                bu_io::pad(out, b' ', spaces - spaces / 2)?;
                writeln!(out, "{label}\n\n")?;
            }
            // Only columns that run down the page have to wait for its last
            // line, which decides how many rows there are.
            let held = if self.merge || self.across || count == 1 {
                None
            } else {
                let mut page = std::mem::take(&mut room);
                page.text.clear();
                page.ends.clear();
                let tab = self.layout.input_tab.filter(|&(ch, _)| ch == b'\t');
                let tab = tab.map_or(8, |(_, stop)| stop);
                while sources[0].line(&mut inputs)? {
                    page.hold(&mut sources[0], &mut inputs, before, text_width, tab)?;
                }
                Some(page)
            };
            let mut rows = 0;
            let mut used = 0;
            let mut n = 0;
            let mut whole = false;
            loop {
                let more = match &held {
                    Some(page) => rows < page.ends.len().div_ceil(count),
                    None => {
                        let mut more = false;
                        for source in &mut sources {
                            more |= source.line(&mut inputs)?;
                        }
                        more
                    }
                };
                if !more {
                    break;
                }
                let mut row = Row {
                    layout: &self.layout,
                    out,
                    pos: self.layout.indent,
                    sent: 0,
                    tabs,
                    expand: count > 1 && self.layout.expand || self.layout.input_tab.is_some(),
                };
                if !tabs || count > 1 && self.number.is_some() {
                    row.spaces()?
                }
                if let (true, Some(num)) = (self.merge, self.number) {
                    row.number(first + rows as isize, num, count > 1)?
                }
                whole = true;
                for x in 0..count {
                    let mut line = None;
                    let mut idx = n;
                    if let Some(page) = &held {
                        // Balance the last page by giving the first columns one extra line.
                        let lines = page.ends.len();
                        let (short, extra) = (lines / count, lines % count);
                        if rows >= short + usize::from(x < extra) {
                            whole = false;
                            break;
                        }
                        idx = x * short + x.min(extra) + rows;
                        line = Some(page.line(idx));
                    } else if !self.merge && !sources[0].line(&mut inputs)? {
                        whole = false;
                        break;
                    }
                    let start = self.layout.indent + left + x * (cell + gap);
                    if count == 1 {
                        // It begins where the indent and the number end.
                    } else if !self.layout.separated {
                        let string = self.layout.separator.as_ref().filter(|_| x != 0);
                        row.pos = start - string.map_or(0, Vec::len);
                    } else if self.layout.align && x != 0 {
                        // Fill the last column to its width; the separator,
                        // if any, follows it.
                        row.pos = row.pos.max(start - gap);
                    }
                    if x != 0 && (!self.layout.separated || self.layout.align) {
                        // A column's blanks end where the next column starts.
                        row.spaces()?;
                    }
                    if let (Some(sep), true) = (&self.layout.separator, x != 0) {
                        row.spaces()?;
                        if !self.layout.separated {
                            row.string(sep)?;
                            row.spaces()?;
                            row.pos = start;
                        } else if self.layout.align {
                            row.out.write_all(sep)?;
                            // A column that overflowed its width leaves the
                            // output past the next column's start.
                            row.sent += sep.len();
                            row.pos = start;
                        } else {
                            row.out.write_all(sep)?;
                            row.pos += sep.len();
                            row.sent = row.pos;
                        }
                    }
                    if let (false, Some(num)) = (self.merge, self.number) {
                        row.number(first + idx as isize, num, count > 1)?
                    } else if count > 1 {
                        row.spaces()?
                    }
                    let source = &mut sources[if self.merge { x } else { 0 }];
                    if let Some(line) = line {
                        let mut cell = row.cell(before, text_width);
                        row.text(&mut cell, line, true)?
                    } else if source.line(&mut inputs)? {
                        row.line(source, &mut inputs, before, text_width)?
                    }
                    n += usize::from(!self.merge);
                }
                // A row that lacks a column has no blank line after it, nor has a last
                // line without an end.
                let cut = held.is_none() && sources.iter().all(|source| source.cut);
                let lines = if whole && !cut { spacing } else { 1 };
                bu_io::pad(row.out, b'\n', lines)?;
                used += lines;
                rows += 1;
            }
            let was_held = held.is_some();
            room = held.unwrap_or_default();
            first += if self.merge { rows } else { n } as isize;
            let feed = sources.iter().any(|source| source.feed);
            if self.margins && !self.feed {
                bu_io::pad(out, b'\n', body - used + 5)?
            } else if (self.margins || feed) && !self.discard {
                // On a page that is not full, the original looks for one more row,
                // except where it knows that there is none.
                if self.margins && used < body {
                    let double = self.layout.double && !(whole && was_held);
                    bu_io::pad(out, b'\n', usize::from(double) + usize::from(rows == 0))?
                }
                out.write_all(&[12])?
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(
        options: &[&str],
        files: &[usize],
        input: impl BufRead + 'static,
    ) -> io::Result<Vec<u8>> {
        let number = |name: &str, default| {
            let value = options.iter().find_map(|s| s.strip_prefix(name));
            value.map_or(default, |s| s.parse().unwrap())
        };
        let style = Style {
            layout: Layout::default(),
            length: number("-l", 66),
            width: number("-w", 72),
            columns: number("-c", 1),
            merge: options.contains(&"-m"),
            across: false,
            header: None,
            date: b"",
            margins: false,
            discard: false,
            feed: false,
            clip: true,
            number: None,
            start: None,
        };
        let mut out = Vec::new();
        style.print(vec![Box::new(input)], files, OsStr::new("-"), &mut out)?;
        Ok(out)
    }

    // Expected bytes are from GNU pr 9.7 with LC_ALL=C.
    #[test]
    fn a_form_feed_ends_only_its_own_column() {
        let input = io::Cursor::new("a\x0cb\nc\nd\n");
        let out = pages(&["-m", "-w9", "-l2"], &[0, 0], input).unwrap();
        assert_eq!(
            out.escape_ascii().to_string(),
            r"a    b\n     c\n\x0cd    \n"
        );
    }

    #[test]
    fn a_held_line_keeps_the_text_after_marks_without_width() {
        let input = [b"A", &[0; 5000][..], b"B\nC\n"].concat();
        let out = pages(&["-c2", "-w20"], &[0], io::Cursor::new(input)).unwrap();
        assert_eq!(out.len(), 5007);
        assert!(out.contains(&b'B'));
    }

    #[test]
    fn a_page_too_large_to_hold_is_an_error() {
        // Neither input ends, so only the limit can stop the reading.
        for byte in [b"\n", b"\0"] {
            let input = io::BufReader::new(io::repeat(byte[0]));
            assert!(pages(&["-c2", "-l2000000000"], &[0], input).is_err());
        }
    }
}
