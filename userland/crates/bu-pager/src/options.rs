//! less(1) 668 OPTIONS. Keep path, prompt and search arguments as bytes.
use super::{
    charset::Charset,
    keys::Bindings,
    layout::printable,
    plain::Sequences,
    search::Search,
    secure::{Closed, Feature},
    settings::{self, Kind, Named, Sign},
    Mode,
};
use bu_opt::{Arg, Spec};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

#[derive(Default, Clone, Copy)]
pub(crate) enum Amount {
    #[default]
    Default,
    Fixed(isize),
    Fraction(f64),
}
impl Amount {
    /// The number that `bytes` begin with, and its length.
    pub fn leading(bytes: &[u8]) -> Option<(isize, usize)> {
        let sign = usize::from(bytes.starts_with(b"-"));
        let len = digits(&bytes[sign..]);
        let text = std::str::from_utf8(&bytes[..sign + len]).ok()?;
        (len > 0).then(|| {
            let most = if sign == 1 { isize::MIN } else { isize::MAX };
            (text.parse().unwrap_or(most), sign + len)
        })
    }
    /// The number or fraction that `bytes` begin with.
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if let Some(rest) = bytes.strip_prefix(b".") {
            let len = digits(rest).min(6);
            let text = std::str::from_utf8(&bytes[..len + 1]).unwrap_or_default();
            return text
                .parse()
                .map(Self::Fraction)
                .map_err(|_| "Invalid fraction");
        }
        let (n, _) = Self::leading(bytes).ok_or("Invalid number")?;
        Ok(Self::Fixed(n))
    }
    pub fn size(self, span: usize, default: usize) -> usize {
        match self {
            Self::Default | Self::Fixed(0) => default,
            Self::Fixed(n) if n < 0 => span.saturating_sub(n.unsigned_abs()),
            Self::Fixed(n) => n as usize,
            Self::Fraction(f) => (span as f64 * f) as usize,
        }
    }
}
impl std::fmt::Display for Amount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Default => f.write_str("0"),
            Self::Fixed(n) => write!(f, "{n}"),
            Self::Fraction(n) => f.write_str(n.to_string().trim_start_matches('0')),
        }
    }
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Processing {
    #[default]
    Normal,
    Raw,
    Control,
}

#[derive(Default)]
pub(crate) struct Options {
    pub more: bool,
    /// -R
    pub ansi: bool,
    pub chop: bool,
    pub number: bool,
    pub quit: bool,
    pub primary: bool,
    pub smart: bool,
    pub end: bool,
    pub follow: bool,
    pub hint: bool,
    pub no_pause: bool,
    pub logical: bool,
    pub clear: bool,
    /// Which of -c and -C is on.
    pub paint: u8,
    pub over: bool,
    pub squeeze: bool,
    pub lines: Option<usize>,
    pub start: usize,
    pub pattern: Option<Vec<u8>>,
    pub files: Vec<OsString>,
    pub all_files: bool,
    pub initial: Vec<u8>,
    pub skip_screen: bool,
    pub skip_target: bool,
    pub ignore: bool,
    pub jump: Amount,
    pub window: isize,
    pub shift: Amount,
    pub match_shift: Amount,
    pub one_match: bool,
    pub no_highlight: bool,
    pub incremental: bool,
    pub modifiers: Vec<u8>,
    pub no_duplicates: bool,
    pub no_open: bool,
    pub force: bool,
    pub dumb: bool,
    pub quit_eof: bool,
    pub quit_again: bool,
    pub quit_intr: bool,
    pub intr: u8,
    pub follow_name: bool,
    pub close: bool,
    pub buffers: isize,
    pub bounded: bool,
    pub quiet: bool,
    pub silent: bool,
    pub no_vbell: bool,
    pub no_keypad: bool,
    pub back_limit: isize,
    pub forward_limit: isize,
    pub redraw: bool,
    pub style: u8,
    pub prompts: BTreeMap<u8, Vec<u8>>,
    pub no_lines: bool,
    pub file_size: bool,
    pub status: bool,
    pub status_width: usize,
    pub number_width: usize,
    pub status_line: bool,
    pub unread: bool,
    pub any_unread: bool,
    pub use_color: bool,
    pub colors: BTreeMap<u8, Vec<u8>>,
    pub blank: bool,
    pub raw: bool,
    pub special: Processing,
    pub bs: Option<Processing>,
    pub cr: Option<Processing>,
    pub tab: Option<Processing>,
    pub tabs: Vec<usize>,
    pub modelines: isize,
    pub marker: Vec<u8>,
    pub wrap: bool,
    pub header: usize,
    pub columns: usize,
    pub header_start: usize,
    pub unnumbered: bool,
    pub skip_lines: bool,
    pub skip_columns: bool,
    pub tag: Option<Vec<u8>>,
    pub tags: OsString,
    pub quotes: (u8, u8),
    pub charset: Charset,
    /// LESS_TERMCAP_md, _us, and _so: what starts bold, underlined, and standout text.
    pub fonts: [Option<Vec<u8>>; 3],
    pub sequences: Sequences,
    pub keys: Bindings,
    pub closed: Closed,
    /// The patterns of `&`, and how often they changed.
    pub filters: Vec<Search>,
    pub filters_changed: usize,
    /// -o or -O, and whether it writes over a file.
    pub log: Option<(OsString, bool)>,
    /// The log that is open.
    pub logging: Option<OsString>,
    /// Which of --mouse and --MOUSE is on.
    pub mouse: u8,
    pub wheel: isize,
    pub save_marks: bool,
    pub show_errors: bool,
    /// The file that was on the screen before this one.
    pub previous: Option<OsString>,
    pub backslash: bool,
    pub version: Vec<u8>,
    /// What was wrong with the command line.
    pub notices: Vec<Vec<u8>>,
}

pub const LESS: &str = "Usage: less [OPTIONS] [+COMMAND] [FILE ...]
Space moves forward, b moves back, g and G jump to the ends, q quits.
Search with / or ?, repeat with n or N, switch files with :n and :p.
Type h for the commands, and - with an option to change it while less runs.
  -m -M -P FORM   show progress or choose a prompt
  -N -J -s -~     numbers, status, squeeze blank lines, hide tildes
  -S -# N -x N    clip, shift by N cells, choose tab stops
  -R -r -u -U     show colors, raw bytes, overstrikes or controls
  -F -X -e -E -K  leave on short input, skip init, quit at EOF or interrupt
  -i -I -a -A     smart or full case folding, skip page or target
  -g -G -p RE -j N  first or no highlight, initial search, target row
  -t TAG -T PATH  jump to a tag or select its index
  +G +F +N        start at end, follow input, or go to line N
  --lesskey-src=PATH    load text key bindings
  --header=L,C,N        pin L rows and C columns starting on line N
  --wordwrap            prefer breaks between words
  --incsearch           show matches as you type";
pub const HELP: &str = include_str!("help.txt");
const MORE: &str = "Usage: more [OPTIONS] [+LINE|+/PATTERN] [FILE ...]
Read a page at a time. Press Space for a page, Enter for a line or q to quit.
  -n N, -N  set page length   -s  collapse blank lines
  -l  ignore page breaks      -f  count unwrapped lines
  -d  show key hints          -e  leave at end of input
  -p  clear between pages     -c  overwrite from the top
  -u  accepted for compatibility";

const MORE_OPTIONS: &[Spec] = &[
    Spec::new("silent", Some('d'), Arg::Flag),
    Spec::new("logical", Some('f'), Arg::Flag),
    Spec::new("no-pause", Some('l'), Arg::Flag),
    Spec::new("print-over", Some('c'), Arg::Flag),
    Spec::new("clean-print", Some('p'), Arg::Flag),
    Spec::new("exit-on-eof", Some('e'), Arg::Flag),
    Spec::new("squeeze", Some('s'), Arg::Flag),
    Spec::new("plain", Some('u'), Arg::Flag),
    Spec::new("lines", Some('n'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// An argument error in the argument's own bytes. `hint` adds getopt's
/// "Try 'more --help'" line, which util-linux more prints for option errors.
#[derive(Debug)]
pub(crate) struct Usage {
    pub text: Vec<u8>,
    pub hint: bool,
}
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use bu_bytes::ByteSlice;
        write!(f, "{}", self.text.diagnostic())
    }
}
impl std::error::Error for Usage {}
fn usage(pieces: &[&[u8]], hint: bool) -> io::Error {
    io::Error::other(Usage {
        text: pieces.concat(),
        hint,
    })
}
/// more's page length, where zero stands for the height of the screen.
fn more_count(value: &[u8]) -> io::Result<Option<usize>> {
    std::str::from_utf8(value)
        .ok()
        .and_then(|s| s.parse().ok())
        .map(|n| Some(n).filter(|&n| n > 0))
        .ok_or_else(|| usage(&[b"argument error: '", value, b"'"], false))
}

/// The tab stops of a modeline.
pub fn tabs(b: &[u8]) -> Option<Vec<usize>> {
    let mut stops = Vec::new();
    for part in b.split(|&c| c == b',') {
        let n = std::str::from_utf8(part).ok()?.parse().ok()?;
        if n <= stops.last().copied().unwrap_or(0) {
            return None;
        }
        stops.push(n)
    }
    Some(stops)
}

fn digits(text: &[u8]) -> usize {
    text.iter().take_while(|b| b.is_ascii_digit()).count()
}

// In LESS a string argument runs to an unquoted '$' or the end of
// the variable. Only the next option starts a new argv-like word.
fn defaults(mut rest: &[u8], more: bool) -> impl Iterator<Item = OsString> + '_ {
    let mut backslash = false;
    std::iter::from_fn(move || {
        rest = rest.trim_ascii_start();
        if !more {
            while let Some(tail) = rest.strip_prefix(b"$") {
                rest = tail.trim_ascii_start();
            }
        }
        if rest.is_empty() {
            return None;
        }
        let word = rest.split(u8::is_ascii_whitespace).next()?;
        let mut end = word.len();
        if !more && !word.starts_with(b"+") {
            let strings = b"DjkoOpPtTx\"#";
            let string = if let Some(long) = word.strip_prefix(b"--") {
                let name = long.split(|&c| c == b'=').next()?;
                backslash |= name == b"use-backslash";
                settings::long(name)
                    .is_ok_and(|n| n.setting.letters.iter().any(|c| strings.contains(c)))
                    || matches!(name, b"lesskey-content" | b"lesskey-src" | b"rscroll")
            } else {
                word.iter().any(|c| strings.contains(c))
            };
            if string {
                let mut quoted = false;
                end = rest
                    .iter()
                    .position(|&c| {
                        let stop = c == b'$' && !quoted;
                        quoted = backslash && !quoted && c == b'\\';
                        stop
                    })
                    .unwrap_or(rest.len());
            }
        }
        let (arg, tail) = rest.split_at(end);
        rest = tail;
        Some(if !more && !matches!(arg[0], b'-' | b'+') {
            OsString::from_vec([b"-".as_slice(), arg].concat())
        } else {
            OsString::from_vec(arg.to_vec())
        })
    })
}

impl Options {
    pub fn parse(
        mode: Mode,
        version: &str,
        argv: impl Iterator<Item = OsString>,
    ) -> io::Result<Option<Self>> {
        let more = mode == Mode::More;
        // Defaults from less(1) -b, -x, -P, -T, --intr, --rscroll and field widths.
        let mut opt = Self {
            more,
            quit: more && env::var_os("POSIXLY_CORRECT").is_none(),
            buffers: 64,
            back_limit: -1,
            forward_limit: -1,
            window: -1,
            version: bu_diag::version_line(mode.name(), version).into_bytes(),
            intr: 24,
            number_width: 7,
            status_width: 2,
            tabs: vec![8],
            style: b's',
            tags: "tags".into(),
            quotes: (b'"', b'"'),
            marker: vec![b'>'],
            wheel: 1,
            ..Self::default()
        };
        if !more {
            let (closed, faults) = Closed::from_environment();
            opt.closed = closed;
            faults.into_iter().for_each(|fault| opt.notice(fault));
            if !closed.has(Feature::Lesskey) {
                for fault in opt.standard_keys() {
                    fault
                        .split(|&c| c == b'\n')
                        .for_each(|line| opt.notice(line))
                }
            }
        }
        let env_args = opt.env(if more { "MORE" } else { "LESS" });
        let env_args = env_args.unwrap_or_default();
        let mut args = defaults(env_args.as_bytes(), more).chain(argv.skip(1));
        if more {
            return Ok(opt.more_options(args, version)?.then_some(opt));
        }
        while let Some(arg) = args.next() {
            match arg.as_bytes() {
                b"--" => {
                    opt.files.extend(args);
                    break;
                }
                b"--help" | b"-?" => {
                    bu_diag::stdout(|out| writeln!(out, "{LESS}"))?;
                    return Ok(None);
                }
                b"--version" | b"-V" => {
                    bu_diag::stdout(|out| {
                        writeln!(out, "{}", bu_diag::version_line(mode.name(), version))
                    })?;
                    return Ok(None);
                }
                [b'+', cmd @ ..] => {
                    let cmd = if let Some(c) = cmd.strip_prefix(b"+") {
                        opt.all_files = true;
                        c
                    } else {
                        cmd
                    };
                    opt.first_command(cmd)
                }
                // less takes no option after the first file.
                b"-" => {
                    opt.files.push(arg);
                    opt.files.extend(args);
                    break;
                }
                [b'-', flags @ ..] => {
                    if !opt.less(flags, &mut args) {
                        opt.report()?;
                        return Ok(None);
                    }
                }
                _ => {
                    opt.files.push(arg);
                    opt.files.extend(args);
                    break;
                }
            }
        }
        opt.report()?;
        Ok(Some(opt))
    }

    /// A variable that a key file can set. more knows only the environment.
    pub fn env(&self, name: &str) -> Option<OsString> {
        if self.more {
            env::var_os(name)
        } else {
            self.keys.var(name)
        }
    }

    /// `+`: what to do when a file comes up.
    pub fn first_command(&mut self, cmd: &[u8]) {
        match cmd {
            b"G" | b"F" => {
                self.end = true;
                self.follow = cmd == b"F"
            }
            [b'/', p @ ..] => {
                // What stands behind the pattern are more keys.
                let mut parts = p.splitn(2, |&c| c == b'\n');
                self.pattern = parts.next().map(<[u8]>::to_vec);
                self.initial = parts.next().unwrap_or_default().to_vec();
            }
            // A filter needs no newline, as a search does not.
            [b'&', p @ ..] if !p.contains(&b'\n') => self.initial = [cmd, b"\n"].concat(),
            [b'0'..=b'9', ..] if cmd.iter().all(u8::is_ascii_digit) => {
                self.start = Amount::leading(cmd).map_or(0, |(n, _)| n as usize).max(1) - 1
            }
            _ => self.initial = cmd.to_vec(),
        }
    }

    /// The `+` command: from now on every file starts with `cmd`.
    pub fn every_file(&mut self, cmd: &[u8]) {
        self.end = false;
        self.follow = false;
        self.pattern = None;
        self.start = 0;
        self.initial.clear();
        self.all_files = !cmd.is_empty();
        self.first_command(cmd);
    }

    /// What stands in a row that no text reaches.
    pub fn tilde(&self) -> Vec<u8> {
        if self.blank {
            Vec::new()
        } else {
            [&self.style(b'd'), b"~\x1b[m".as_slice()].concat()
        }
    }

    /// What decides which matches stand out.
    pub fn lit(&self) -> [bool; 4] {
        [self.smart, self.ignore, self.no_highlight, self.one_match]
    }

    /// Print what was wrong with the command line.
    fn report(&self) -> io::Result<()> {
        let mut err = bu_sys::messages().lock();
        for notice in &self.notices {
            err.write_all(&super::told(notice, io::stderr()))?;
            writeln!(err)?;
        }
        Ok(())
    }

    /// Say what is wrong with an option and go on without it, as less does.
    fn notice(&mut self, text: impl Into<Vec<u8>>) {
        self.notices.push(text.into())
    }

    /// Whether to go on. An option without its value ends the command line.
    fn less(&mut self, flags: &[u8], args: &mut impl Iterator<Item = OsString>) -> bool {
        const HINT: &[u8] = b" option (\"less --help\" for help)";
        let (sign, mut flags) = match flags.strip_prefix(b"+") {
            Some(rest) if !rest.is_empty() => (Sign::Plus, rest),
            _ => (Sign::None, flags),
        };
        if let Some(name) = flags.strip_prefix(b"-") {
            let (sign, name) = match name.strip_prefix(b"+") {
                Some(rest) => (Sign::Plus, rest),
                None => (sign, name),
            };
            let split = name.iter().position(|&c| c == b'=');
            let (word, value) = match split {
                Some(at) => (&name[..at], Some(&name[at + 1..])),
                None => (name, None),
            };
            let shown = printable(name);
            let named = match settings::long(word) {
                Ok(named) => named,
                Err(true) => {
                    self.notice(
                        [
                            shown.as_slice(),
                            b" is an ambiguous abbreviation (\"less --help\" for help)",
                        ]
                        .concat(),
                    );
                    return true;
                }
                Err(false) => {
                    self.notice([b"There is no ", shown.as_slice(), HINT].concat());
                    return true;
                }
            };
            if !named.setting.takes_value() {
                if value.is_some() {
                    let text = b" option should not be followed by =";
                    self.notice([b"The ", shown.as_slice(), text].concat());
                } else {
                    self.start(named, sign);
                }
                return true;
            }
            let next;
            let value = match value {
                Some(value) => {
                    let number = matches!(named.setting.kind, Kind::Number { .. });
                    if number && Amount::leading(value).is_none() {
                        self.notice([b"Number is required after ", shown.as_slice()].concat());
                        return false;
                    }
                    value
                }
                None => {
                    let Some(arg) = args.next() else {
                        return self.wanted(named);
                    };
                    next = arg;
                    next.as_bytes()
                }
            };
            self.give(named, value);
            return true;
        }
        while let Some((&flag, rest)) = flags.split_first() {
            if flag.is_ascii_digit() {
                // -N is a window of N lines.
                if let Some((n, len)) = Amount::leading(flags) {
                    self.window = n;
                    flags = &flags[len..];
                }
                continue;
            }
            flags = rest;
            let Some(named) = settings::letter(flag) else {
                self.notice([b"There is no -", printable(&[flag]).as_slice(), HINT].concat());
                continue;
            };
            if !named.setting.takes_value() {
                self.start(named, sign);
                continue;
            }
            if flags.is_empty() {
                let Some(arg) = args.next() else {
                    return self.wanted(named);
                };
                let rest = self.text(named, arg.as_bytes());
                return rest.is_empty() || self.less(rest, args);
            }
            let value = flags;
            if b"bhjxyz#".contains(&flag) {
                // A number ends where its digits do, and options may follow.
                let mut end = Amount::leading(value).map_or(0, |(_, len)| len);
                while value.get(end) == Some(&b',') && flag == b'x'
                    || end == 0 && value.starts_with(b".")
                {
                    end += 1 + digits(&value[end + 1..]);
                }
                let (number, after) = value.split_at(end);
                flags = after.strip_prefix(b"$").unwrap_or(after);
                if !number.is_empty() || flag == b'#' || flag == b'j' {
                    self.give(named, number);
                } else if flag != b'x' {
                    self.notice([b"Number is required after -", &[flag][..]].concat());
                }
                continue;
            }
            flags = self.text(named, value);
        }
        true
    }

    /// Give an option its value, up to a `$` that more letters follow.
    fn text<'a>(&mut self, named: Named, value: &'a [u8]) -> &'a [u8] {
        let mut arg = Vec::new();
        let mut iter = value.iter();
        while let Some(&c) = iter.next() {
            if c == b'$' {
                break;
            }
            if c == b'\\' && self.backslash {
                arg.push(*iter.next().unwrap_or(&c))
            } else {
                arg.push(c)
            }
        }
        self.give(named, &arg);
        let rest = iter.as_slice();
        rest.strip_prefix(b"-").unwrap_or(rest)
    }

    fn start(&mut self, named: Named, sign: Sign) {
        named.start(self, sign)
    }

    fn wanted(&mut self, named: Named) -> bool {
        self.notice(format!("Value is required after {}", named.setting.title()));
        false
    }

    /// Give an option its value from the command line.
    fn give(&mut self, named: Named, value: &[u8]) {
        let result = match named.setting.kind {
            Kind::Number { set, .. } => match Amount::leading(value) {
                Some((n, _)) => set(self, n).map_err(Into::into),
                None => Err(format!("Number is required after {}", named.setting.title()).into()),
            },
            Kind::Text { set, .. } => set(self, value),
            _ => Err(named.query(self)),
        };
        if let Err(text) = result {
            // A key file can have two lines to say.
            for line in text.split(|&c| c == b'\n') {
                self.notice(line)
            }
        }
    }

    /// The form of a prompt: -P's, or the one from less(1) PROMPTS.
    pub fn prompt(&self, kind: u8) -> &[u8] {
        self.prompts.get(&kind).map_or_else(
            || match kind {
                b'm' => {
                    br"?n?f%f .?m(%T %i of %m) ..?e(END) ?x- Next\: %x.:?pB%pB\%:byte %bB?s/%s...%t"
                        .as_slice()
                }
                b'M' => {
                    br"?f%f .?n?m(%T %i of %m) ..?ltlines %lt-%lb?L/%L. :byte %bB?s/%s. .?e(END) ?x- Next\: %x.:?pB%pB\%..%t"
                }
                b'=' => {
                    br"?f%f .?m(%T %i of %m) .?ltlines %lt-%lb?L/%L. .byte %bB?s/%s. ?e(END) :?pB%pB\%..%t"
                }
                b'h' => {
                    b"HELP -- ?eEND -- Press g to see it again:Press RETURN for more., or q when done"
                }
                _ => br"?n?f%f .?m(%T %i of %m) ..?e(END) ?x- Next\: %x..%t",
            },
            Vec::as_slice,
        )
    }
    /// -b in bytes.
    pub fn memory(&self) -> usize {
        if self.buffers < 0 {
            usize::MAX
        } else {
            self.buffers.unsigned_abs().max(1).saturating_mul(1024)
        }
    }
    /// How far Space and b move on a screen of `rows` with `height` for text.
    pub fn step(&self, rows: usize, height: usize) -> usize {
        match self.window {
            -1 | 0 => height,
            n if n < 0 => rows.saturating_sub(n.unsigned_abs()),
            n => n.unsigned_abs(),
        }
        .max(1)
    }
    pub fn target(&self, height: usize) -> usize {
        match self.jump {
            Amount::Fixed(n) if n < 0 => height.saturating_sub(n.unsigned_abs()),
            _ => self
                .jump
                .size(height.saturating_add(1), 1)
                .saturating_sub(1),
        }
        .max(self.header)
        .min(height.saturating_sub(1))
    }
    /// The command line of more. Nothing is left to do after --help and --version.
    fn more_options(
        &mut self,
        args: impl Iterator<Item = OsString>,
        version: &str,
    ) -> io::Result<bool> {
        let number = |digits: &[u8]| !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
        let mut ended = false;
        let mut words = Vec::new();
        for arg in args {
            match arg.as_bytes() {
                [b'+', b'/', pattern @ ..] => self.pattern = Some(pattern.to_vec()),
                [b'+', n @ ..] if number(n) => {
                    let line = std::str::from_utf8(n).ok().and_then(|n| n.parse().ok());
                    self.start = line.unwrap_or(usize::MAX).max(1) - 1
                }
                [b'-', n @ ..] if number(n) && !ended => {
                    words.push(OsString::from_vec([b"-n", n].concat()))
                }
                word => {
                    ended |= word == b"--";
                    words.push(arg)
                }
            }
        }
        let parsed = bu_opt::parse_native(MORE_OPTIONS, &words, false, |_| false)
            .map_err(|e| usage(&[e.as_bytes()], true))?;
        for option in parsed.options {
            match option.name {
                "silent" => self.hint = true,
                "logical" => self.logical = true,
                "no-pause" => self.no_pause = true,
                "print-over" => self.over = true,
                "clean-print" => self.clear = true,
                "exit-on-eof" => self.quit = true,
                "squeeze" => self.squeeze = true,
                "lines" => self.lines = more_count(option.value.unwrap_or_default().as_bytes())?,
                "help" => {
                    bu_diag::stdout(|out| writeln!(out, "{MORE}"))?;
                    return Ok(false);
                }
                "version" => {
                    let line = bu_diag::version_line("more", version);
                    bu_diag::stdout(|out| writeln!(out, "{line}"))?;
                    return Ok(false);
                }
                // -u says what more does in any case.
                _ => (),
            }
        }
        self.files = parsed.operands.into_iter().map(OsString::from).collect();
        Ok(true)
    }
}
