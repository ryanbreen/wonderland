#![forbid(unsafe_code)]
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = "Usage: sdiff [OPTION]... LEFT RIGHT
Display two files in parallel and optionally merge their changes.
  -w, --width N             Set the combined display width, normally 130 columns.
  -l, --left-column         Show matching text on the left only.
  -s, --suppress-common-linesHide unchanged lines.
  -o, --output FILE         Prompt for changes and write the result to FILE.
  -i, --ignore-case         Disregard differences in letter case.
  -b, --ignore-space-change Treat runs of whitespace alike.
  -W, --ignore-all-space    Ignore whitespace in comparisons.
  -Z, --ignore-trailing-spaceIgnore whitespace at line ends.
  -t, --expand-tabs         Display tabs as spaces.
      --tabsize N           Use tab stops every N columns.
  -B, --ignore-blank-lines  Ignore changes consisting of blank lines.
  -E, --ignore-tab-expansion Ignore changes in tab expansion.
  -I, --ignore-matching-lines RE Ignore changes where every line matches.
      --strip-trailing-cr   Drop a carriage return before a newline.
  -d, --minimal             Seek a shortest edit script.
  -H, --speed-large-files   Favor speed on large inputs.
  -a, --text                Compare binary data as lines.
      --diff-program=PROGRAM Find the changes with PROGRAM.
  --help                    Show this summary.
  --version                 Print the release.
";

const OPTIONS: &[Spec] = &[
    Spec::new("width", Some('w'), Arg::Required),
    Spec::new("left-column", Some('l'), Arg::Flag),
    Spec::new("suppress-common-lines", Some('s'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("ignore-case", Some('i'), Arg::Flag),
    Spec::new("ignore-space-change", Some('b'), Arg::Flag),
    Spec::new("ignore-all-space", Some('W'), Arg::Flag),
    Spec::new("ignore-trailing-space", Some('Z'), Arg::Flag),
    Spec::new("expand-tabs", Some('t'), Arg::Flag),
    Spec::new("tabsize", None, Arg::Required),
    Spec::new("ignore-blank-lines", Some('B'), Arg::Flag),
    Spec::new("ignore-tab-expansion", Some('E'), Arg::Flag),
    Spec::new("ignore-matching-lines", Some('I'), Arg::Required),
    Spec::new("strip-trailing-cr", None, Arg::Flag),
    Spec::new("minimal", Some('d'), Arg::Flag),
    Spec::new("speed-large-files", Some('H'), Arg::Flag),
    Spec::new("text", Some('a'), Arg::Flag),
    Spec::new("diff-program", None, Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("sdiff");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 2);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return refuse("sdiff", &e),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let last = args.last().cloned().unwrap_or_else(|| "sdiff".into());
    match run(parsed, &last) {
        Ok(status) => ExitCode::from(status),
        Err(e) => match e.get_ref().and_then(|e| e.downcast_ref::<Usage>()) {
            Some(Usage(name, reason)) => refuse(name, reason),
            None => diag.error(e, 2),
        },
    }
}

fn refuse(name: &str, reason: &OsStr) -> ExitCode {
    let hint = format!("\n{name}: Try '{name} --help' for more information.\n");
    let lead = format!("{name}: ");
    let text = [lead.as_bytes(), reason.as_encoded_bytes(), hint.as_bytes()].concat();
    let _ = io::stderr().lock().write_all(&text);
    ExitCode::from(2)
}

/// A usage error of sdiff, or of the diff that the reference runs for the columns. The
/// operand keeps its exact bytes.
#[derive(Debug)]
struct Usage(&'static str, OsString);
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", bu_diag::option_value(&self.1))
    }
}
impl std::error::Error for Usage {}

use bu_diff::program::{compare_with, Refusal};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{BufRead, Read},
    ops::Range,
    os::unix::{ffi::OsStringExt, fs::MetadataExt},
    path::Path,
    process::Command,
};

/// Shown after an answer that is none of these.
const ANSWERS: &[u8] = b"l or 1:\tTake the left side.
r or 2:\tTake the right side.
el or e1:\tEdit the left side, and take the result.
er or e2:\tEdit the right side, and take the result.
eb:\tEdit the two sides together.
ed:\tEdit the two sides together, with a line above each that names its file.
e:\tEdit an empty file.
s:\tHide the lines that are the same in both files.
v:\tShow the lines that are the same in both files.
q:\tStop here.
";

/// One file's part of a change.
struct Side<'a> {
    name: &'a OsStr,
    lines: Range<usize>,
    text: &'a [u8],
}

fn edit(choice: &[u8], sides: [Side; 2]) -> io::Result<Vec<u8>> {
    let path = std::env::temp_dir().join(format!("sdiff.{}", std::process::id()));
    let (guard, mut f) = bu_sys::ScratchFile::create(path)?;
    let headers = ["--- ", "+++ "];
    let letters = [b"l1", b"r2"];
    for ((side, header), letters) in sides.iter().zip(headers).zip(letters) {
        let lines = &side.lines;
        if choice == b"d" && !lines.is_empty() {
            f.write_all(header.as_bytes())?;
            f.write_all(side.name.as_encoded_bytes())?;
            write!(f, " {}", lines.start + 1)?;
            if lines.len() > 1 {
                write!(f, ",{}", lines.end)?;
            }
            f.write_all(b"\n")?;
        }
        if matches!(choice, b"b" | b"d") || choice.first().is_some_and(|c| letters.contains(c)) {
            f.write_all(side.text)?;
        }
    }
    drop(f);
    let editor = std::env::var_os("EDITOR").unwrap_or_else(|| "ed".into());
    let status = Command::new(&editor).arg(guard.path()).status();
    if let Some(reason) = bu_diff::program::failure(&editor, status, 0) {
        return Err(io::Error::other(reason));
    }
    // Many editors put a new file in the place of the old one.
    let mut file = File::open(guard.path())?;
    guard.adopt(&file)?;
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    Ok(text)
}

fn choose(
    out: &mut impl Write,
    dest: &mut impl Write,
    hide: &mut bool,
    sides: [Side; 2],
) -> io::Result<bool> {
    loop {
        out.write_all(b"%")?;
        out.flush()?;
        let mut line = Vec::new();
        if bu_sys::stdin()?.read_until(b'\n', &mut line)? == 0 {
            return Ok(false);
        }
        // An answer needs the newline that ends it.
        let word = match line.strip_suffix(b"\n") {
            Some(line) => line.trim_ascii(),
            None => b"",
        };
        match word {
            b"q" => return Ok(false),
            b"s" | b"v" => {
                *hide = word == b"s";
                continue;
            }
            b"l" | b"1" => dest.write_all(sides[0].text)?,
            b"r" | b"2" => dest.write_all(sides[1].text)?,
            [b'e', rest @ ..]
                if matches!(
                    rest.trim_ascii(),
                    b"" | b"l" | b"r" | b"1" | b"2" | b"b" | b"d"
                ) =>
            {
                dest.write_all(&edit(rest.trim_ascii(), sides)?)?
            }
            _ => {
                let _ = io::stderr().lock().write_all(ANSWERS);
                continue;
            }
        }
        return Ok(true);
    }
}

fn run(p: Parsed, last: &OsStr) -> io::Result<u8> {
    let mut patterns = Vec::new();
    let (mut expand, mut ignore_tabs, mut tab) = (false, false, 8);
    let mut opts = bu_diff::Options::default();
    let mut width = 130;
    let (mut left, mut hide, mut text) = (false, false, false);
    let mut dest = None;
    let mut program = None;
    // The options for another program, each with its value.
    let mut passed: Vec<(&str, Option<&OsStr>)> = Vec::new();
    for o in p.options {
        let word = match o.name {
            "width" => Some("-W"),
            "left-column" => Some("--left-column"),
            "ignore-case" => Some("-i"),
            "ignore-space-change" => Some("-b"),
            "ignore-all-space" => Some("-w"),
            "ignore-trailing-space" => Some("-Z"),
            "expand-tabs" => Some("-t"),
            "tabsize" => Some("--tabsize"),
            "ignore-blank-lines" => Some("-B"),
            "ignore-tab-expansion" => Some("-E"),
            "ignore-matching-lines" => Some("-I"),
            "strip-trailing-cr" => Some("--strip-trailing-cr"),
            "minimal" => Some("-d"),
            "speed-large-files" => Some("-H"),
            "text" => Some("-a"),
            _ => None,
        };
        if let Some(word) = word {
            passed.push((word, o.value));
        }
        let wrong = |what: &str| {
            let value = o.value.unwrap_or_default().as_encoded_bytes();
            let text = [format!("invalid {what} '").as_bytes(), value, b"'"].concat();
            io::Error::other(Usage("diff", OsString::from_vec(text)))
        };
        match o.name {
            "width" => {
                width = o
                    .value
                    .and_then(OsStr::to_str)
                    .and_then(|s| s.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or_else(|| wrong("width"))?
            }
            "output" => dest = o.value,
            "left-column" => left = true,
            "suppress-common-lines" => hide = true,
            "ignore-case" => opts.ignore_case = true,
            // The option that ignores more wins, in either order.
            "ignore-space-change" if opts.space == bu_diff::Space::All => {}
            "ignore-space-change" => opts.space = bu_diff::Space::Changes,
            "ignore-all-space" => opts.space = bu_diff::Space::All,
            "ignore-trailing-space" => opts.trim_end = true,
            "expand-tabs" => expand = true,
            "tabsize" => {
                tab = o
                    .value
                    .and_then(OsStr::to_str)
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|n| (1..=1_000_000).contains(n))
                    .ok_or_else(|| wrong("tabsize"))?
            }
            "ignore-tab-expansion" => ignore_tabs = true,
            "ignore-blank-lines" => opts.ignore_blank = true,
            "strip-trailing-cr" => opts.strip_trailing_cr = true,
            "ignore-matching-lines" => patterns.push(
                bu_regex::Regex::new_bytes(
                    o.value.unwrap().as_encoded_bytes(),
                    bu_regex::Options {
                        extended: false,
                        ..Default::default()
                    },
                )
                .map_err(|_| io::Error::other("invalid regular expression"))?,
            ),
            "minimal" => opts.minimal = true,
            "speed-large-files" => opts.speed_large_files = true,
            "text" => text = true,
            "diff-program" => program = o.value,
            _ => unreachable!(),
        }
    }
    let usage = |reason: &str, operand: &OsStr| {
        let mut message = OsString::from(reason);
        message.push(" '");
        message.push(operand);
        message.push("'");
        io::Error::other(Usage("sdiff", message))
    };
    let [a, b] = p.operands.as_slice() else {
        return Err(match p.operands.as_slice() {
            [] => usage("missing operand after", last),
            [only] => usage("missing operand after", only),
            [_, _, extra, ..] => usage("extra operand", extra),
            _ => unreachable!(),
        });
    };
    let is_directory = |path: &OsStr| path != "-" && fs::metadata(path).is_ok_and(|m| m.is_dir());
    let folders = [a, b].map(|path| is_directory(path));
    if folders == [true; 2] && dest.is_some() {
        return Err(io::Error::other(
            "both files to be compared are directories",
        ));
    }
    let words = |(word, value)| [Some(OsStr::new(word)), value].into_iter().flatten();
    // diff finds the files in a folder, and compares one pair after the other.
    // A merge has one pair, which is found below.
    if folders.contains(&true) && dest.is_none() {
        program = program.or(Some(OsStr::new("diff")));
    }
    // Without a file to write, the program's own output is the whole answer.
    if let (Some(program), None) = (program, dest) {
        use std::os::unix::process::CommandExt;
        let e = Command::new(program)
            .args(passed.into_iter().flat_map(words))
            .args(hide.then_some("--suppress-common-lines"))
            .args(["-y", "--"])
            .args([a, b])
            .exec();
        return Err(bu_diag::labeled(bu_diag::option_value(program), e));
    }
    if dest.is_some() && [a, b].iter().any(|path| **path == "-") {
        return Err(io::Error::other(
            "cannot interactively merge standard input",
        ));
    }
    let complain = |path: &OsStr, e: &io::Error| {
        let mut err = io::stderr().lock();
        // Without -o, the reference's sdiff becomes its diff.
        let _ = err
            .write_all(if dest.is_some() {
                b"sdiff: "
            } else {
                b"diff: "
            })
            .and_then(|_| err.write_all(path.as_encoded_bytes()))
            .and_then(|_| writeln!(err, ": {}", bu_diag::file_error(e)));
    };
    // A directory stands for its file of the other operand's name.
    let within = |dir: &OsStr, file: &OsStr| -> Option<OsString> {
        let name = Path::new(file).file_name().filter(|_| file != "-")?;
        Some(Path::new(dir).join(name).into_os_string())
    };
    let first = folders[0].then(|| within(a, b)).flatten();
    let second = folders[1].then(|| within(b, a)).flatten();
    let a = first.as_deref().unwrap_or(a);
    let b = second.as_deref().unwrap_or(b);
    // The reference's diff opens both files before reading either, and names
    // each one it cannot open, so a missing file leaves stdin unread. '-'
    // on both sides is one input compared with itself.
    let mut opened = Vec::new();
    for path in [a, b] {
        if path == "-" {
            opened.push(None);
            continue;
        }
        match File::open(path) {
            Ok(file) => opened.push(Some(file)),
            Err(e) => {
                complain(path, &e);
                if dest.is_some() {
                    break;
                }
            }
        }
    }
    if opened.len() < 2 {
        return Ok(2);
    }
    let mut data = [Vec::new(), Vec::new()];
    let mut stdin_read = false;
    for (i, (path, file)) in [a, b].into_iter().zip(opened).enumerate() {
        let result = match file {
            Some(mut file) => file.read_to_end(&mut data[i]).map(drop),
            None if stdin_read => {
                data[i] = data[0].clone();
                Ok(())
            }
            None => {
                stdin_read = true;
                bu_sys::stdin().and_then(|mut input| input.read_to_end(&mut data[i]).map(drop))
            }
        };
        if let Err(e) = result {
            complain(path, &e);
            return Ok(2);
        }
    }
    let [a_data, b_data] = data;
    let mut out = io::BufWriter::new(bu_diag::Labeled::new("standard output", bu_sys::Stdout));
    let create = |path: &OsStr| {
        if let Ok(target) = fs::metadata(path) {
            let output = (target.dev(), target.ino());
            for src in [a, b] {
                if fs::metadata(src).is_ok_and(|m| (m.dev(), m.ino()) == output) {
                    return Err(io::Error::other("output is an input file"));
                }
            }
        }
        File::create(path).map_err(|e| bu_diag::labeled(bu_diag::option_value(path), e))
    };
    // Two binary files have no lines to merge. As from the original, there is an output file
    // then, and it is empty, except that a file that was there keeps its text.
    let unmerged = |line: &[u8], out: &mut dyn Write| {
        if let Some(path) = dest {
            let mut options = File::options();
            let file = options.write(true).create(true).truncate(false).open(path);
            file.map_err(|e| bu_diag::labeled(bu_diag::option_value(path), e))?;
        }
        out.write_all(line)?;
        out.flush()?;
        Ok(1)
    };
    if !text && program.is_none() && (a_data.contains(&0) || b_data.contains(&0)) {
        if a_data == b_data {
            // The original leaves the output empty, which loses the text.
            if let Some(path) = dest {
                create(path)?.write_all(&a_data)?;
            }
            return Ok(0);
        }
        let [a, b] = [a, b].map(OsStr::as_encoded_bytes);
        let line = [b"Binary files ", a, b" and ", b, b" differ\n"].concat();
        return unmerged(&line, &mut out);
    }
    let ignored = |line: &[u8]| {
        patterns
            .iter()
            .any(|re| re.is_match_bytes(line).unwrap_or(false))
    };
    opts.ignore = (!patterns.is_empty()).then_some(&ignored);
    opts.tab_width = (ignore_tabs && !opts.trim_end).then_some(tab);
    let diff = bu_diff::compare(&a_data, &b_data, &opts);
    let edits = match program {
        Some(program) => {
            // A list of changes has no columns. A value may look like an option.
            passed.retain(|(word, _)| !["-W", "--left-column", "-t"].contains(word));
            let args: Vec<_> = passed.into_iter().flat_map(words).collect();
            let pair = [(a, &a_data[..]), (b, &b_data[..])];
            match compare_with("sdiff", program, &args, pair)? {
                Ok(edits) => edits,
                Err(Refusal::Failed(text)) => return Err(io::Error::other(text)),
                Err(Refusal::Said(line)) if line.starts_with(b"Binary files ") => {
                    return unmerged(&line, &mut out)
                }
                Err(Refusal::Said(line)) => {
                    let line = String::from_utf8_lossy(&line);
                    return Err(io::Error::other(line.trim_end_matches('\n').to_owned()));
                }
            }
        }
        None => diff.edits().collect(),
    };
    let code = u8::from(!edits.is_empty());
    let Some(path) = dest else {
        let columns = diff.display_columns(width, left, hide, tab, expand);
        if let Err(e) = out.write_all(&columns).and_then(|()| out.flush()) {
            bu_diag::Diagnostics("diff").error(e, 2);
            return Ok(2);
        }
        return Ok(code);
    };
    // The name of the call by which the original finds a full disk.
    let mut dest = bu_diag::Labeled::new("fclose", create(path)?);
    let (l, r) = (diff.lines(true), diff.lines(false));
    let mut prior = [0; 2];
    for (x, y) in edits
        .into_iter()
        .chain(std::iter::once((l.len()..l.len(), r.len()..r.len())))
    {
        // The two sides can still differ in what the options ignore.
        let same = l.text(prior[0]..x.start);
        dest.write_all(same)?;
        if !hide {
            let other = r.text(prior[1]..y.start);
            out.write_all(
                &bu_diff::compare(same, other, &opts)
                    .display_columns(width, left, false, tab, expand),
            )?
        }
        if x.is_empty() && y.is_empty() {
            break;
        }
        prior = [x.end, y.end];
        let (lhs, rhs) = (l.text(x.clone()), r.text(y.clone()));
        out.write_all(
            &bu_diff::compare(lhs, rhs, &opts).display_columns(width, false, false, tab, expand),
        )?;
        let sides = [
            Side {
                name: a,
                lines: x,
                text: lhs,
            },
            Side {
                name: b,
                lines: y,
                text: rhs,
            },
        ];
        if !choose(&mut out, &mut dest, &mut hide, sides)? {
            return Ok(2);
        }
    }
    out.flush()?;
    Ok(code)
}
