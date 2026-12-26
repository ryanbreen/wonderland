#![forbid(unsafe_code)]
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = "Usage: diff3 [OPTION]... MINE BASE THEIRS
Compare three versions of a file.
  -m, --merge               Write merged text instead of a script.
  -e, --ed                  Apply their changes, preferring them on conflict.
  -A, --show-all            Include the base text in marked conflicts.
  -E, --show-overlap        Mark conflicts with just the two alternatives.
  -3, --easy-only           Apply only nonoverlapping changes.
  -x, --overlap-only        Apply only conflicting changes.
  -X                        Write only overlapping changes.
  -i                        Append write and quit commands to an ed script.
  --strip-trailing-cr       Remove CR before each newline.
  -L, --label NAME          Set a marker label in operand order.
  -T, --initial-tab         Indent report lines with a tab.
  -a, --text                Compare binary input as lines.
  --diff-program=PROGRAM    Find the changes with PROGRAM.
  --help                    Show this summary.
  --version                 Print the release.
";

const OPTIONS: &[Spec] = &[
    Spec::new("merge", Some('m'), Arg::Flag),
    Spec::new("ed", Some('e'), Arg::Flag),
    Spec::new("show-all", Some('A'), Arg::Flag),
    Spec::new("show-overlap", Some('E'), Arg::Flag),
    Spec::new("easy-only", Some('3'), Arg::Flag),
    Spec::new("overlap-only", Some('x'), Arg::Flag),
    Spec::short_only("overlap-marked", 'X'),
    Spec::short_only("write-quit", 'i'),
    Spec::new("strip-trailing-cr", None, Arg::Flag),
    Spec::new("label", Some('L'), Arg::Required),
    Spec::new("initial-tab", Some('T'), Arg::Flag),
    Spec::new("text", Some('a'), Arg::Flag),
    Spec::new("diff-program", None, Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("diff3");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 2);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return refuse(&e),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed) {
        Ok(status) => ExitCode::from(status),
        Err(e) => match e.get_ref().and_then(|e| e.downcast_ref::<Usage>()) {
            Some(Usage(reason)) => refuse(reason),
            None => diag.error(e, 2),
        },
    }
}

fn refuse(reason: &OsStr) -> ExitCode {
    complain(&[
        b"diff3: ",
        reason.as_bytes(),
        b"\ndiff3: Try 'diff3 --help' for more information.\n",
    ]);
    ExitCode::from(2)
}

use bu_diff::program::{compare_with, Refusal};
use std::{
    ffi::OsStr,
    fs::File,
    io::{Read, Seek},
    ops::Range,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
};

type Lines<'a> = Vec<&'a [u8]>;
type Hunk = [Range<usize>; 3];
type Edits = Vec<bu_diff::program::Edit>;

// Align reports on theirs, but merge and script edits on the base. Edits sharing even
// an endpoint have no unchanged line between them and form one hunk.

fn hunks(changes: [(usize, Edits); 2], anchor: usize) -> Vec<Hunk> {
    let mut edits = Vec::new();
    for (i, changes) in changes {
        edits.extend(changes.into_iter().map(|(a, b)| (a, b, i)));
    }
    edits.sort_by_key(|(a, _, _)| a.start);
    let mut result = Vec::new();
    let mut cursor = [0; 3];
    let mut iter = edits.into_iter().peekable();
    while let Some((first, _, _)) = iter.peek() {
        let start = cursor.map(|n| n + (first.start - cursor[anchor]));
        let mut end = start;
        while let Some((a, b, i)) = iter.next_if(|(a, _, _)| a.start <= end[anchor]) {
            let extra = a.end.saturating_sub(end[anchor]);
            end = end.map(|n| n + extra);
            end[i] = end[i] - a.len() + b.len();
        }
        result.push(std::array::from_fn(|i| start[i]..end[i]));
        cursor = end;
    }
    result
}

/// The other program that finds the changes, with the options it is given.
struct Finder<'a> {
    program: &'a OsStr,
    options: Vec<&'a OsStr>,
    operands: &'a [&'a OsStr],
}

impl Finder<'_> {
    // The program compares file `i` with the anchor, as the reference has it do.
    fn edits(
        &self,
        files: &[Vec<u8>; 3],
        lines: [usize; 3],
        i: usize,
        anchor: usize,
    ) -> io::Result<Edits> {
        let pair = [i, anchor].map(|n| (self.operands[n], &files[n][..]));
        let edits =
            compare_with("diff3", self.program, &self.options, pair)?.map_err(|refusal| {
                match refusal {
                    Refusal::Failed(text) => io::Error::other(text),
                    Refusal::Said(line) => {
                        let line = String::from_utf8_lossy(&line);
                        io::Error::other(format!("diff failed: {}", line.trim_end_matches('\n')))
                    }
                }
            })?;
        // As many lines as the other file has lie before each change, and after
        // the last one.
        let ends = (lines[i]..lines[i], lines[anchor]..lines[anchor]);
        let mut shift = 0;
        for (a, b) in edits.iter().chain([&ends]) {
            if a.start.wrapping_sub(b.start) != shift {
                return Err(io::Error::other(
                    "diff failed: the changes do not fit the files",
                ));
            }
            shift = a.end.wrapping_sub(b.end);
        }
        Ok(edits.into_iter().map(|(a, b)| (b, a)).collect())
    }
}

fn address(r: &Range<usize>) -> String {
    match r.len() {
        0 => format!("{}a", r.start),
        1 => format!("{}c", r.end),
        _ => format!("{},{}c", r.start + 1, r.end),
    }
}

fn marker(out: &mut impl Write, mark: &[u8], label: &OsStr) -> io::Result<()> {
    out.write_all(mark)?;
    out.write_all(label.as_bytes())?;
    writeln!(out)
}

fn copy(out: &mut impl Write, lines: &[&[u8]]) -> io::Result<()> {
    for line in lines {
        out.write_all(line)?
    }
    Ok(())
}

fn conflict_text(block: &mut Vec<u8>, lines: &[&[u8]], script: bool) -> io::Result<()> {
    copy(block, lines)?;
    if script && !block.ends_with(b"\n") {
        block.push(b'\n');
    }
    Ok(())
}

fn report(
    out: &mut impl Write,
    h: &Hunk,
    parts: [&[&[u8]]; 3],
    odd: usize,
    tab: bool,
) -> io::Result<()> {
    write!(out, "====")?;
    if odd != 0 {
        write!(out, "{odd}")?
    }
    writeln!(out)?;
    for i in if odd == 2 { [0, 2, 1] } else { [0, 1, 2] } {
        writeln!(out, "{}:{}", i + 1, address(&h[i]))?;
        if (odd == 1 && i == 1) || (odd >= 2 && i == 0) {
            continue;
        }
        for line in parts[i] {
            out.write_all(if tab { b"\t" } else { b"  " })?;
            out.write_all(line)?;
            if !line.ends_with(b"\n") {
                out.write_all(b"\n\\ No newline at end of file\n")?
            }
        }
    }
    Ok(())
}

// An ed input block ends at a lone dot. Quote every leading dot
// and remove one layer after the block has been inserted. The first and the last
// line of a block can be markers, which have no dots.
fn ed_block(out: &mut impl Write, start: usize, bytes: &[u8], markers: bool) -> io::Result<()> {
    let mut quoted = false;
    let mut count = 0;
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        if line.starts_with(b".") {
            out.write_all(b".")?;
            quoted = true
        }
        out.write_all(line)?;
        count += 1;
    }
    if !bytes.ends_with(b"\n") {
        writeln!(out)?
    }
    writeln!(out, ".")?;
    if quoted {
        let skip = usize::from(markers);
        match (start + 1 + skip, start + count - skip) {
            (first, last) if first == last => writeln!(out, "{first}s/^\\.//")?,
            (first, last) => writeln!(out, "{first},{last}s/^\\.//")?,
        }
    }
    Ok(())
}

/// A usage error. The operand keeps its exact bytes.
#[derive(Debug)]
struct Usage(OsString);
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", bu_diag::option_value(&self.0))
    }
}
impl std::error::Error for Usage {}

fn operand_usage(reason: &str, operand: &OsStr) -> io::Error {
    let mut message = OsString::from(reason);
    message.push(" '");
    message.push(operand);
    message.push("'");
    io::Error::other(Usage(message))
}

fn complain(parts: &[&[u8]]) {
    let mut err = io::stderr().lock();
    for part in parts {
        let _ = err.write_all(part);
    }
}

/// Whether standard input is the file at PATH, from its start.
fn starts(path: &OsStr) -> bool {
    let place = |file: std::fs::Metadata| (file.is_file(), file.dev(), file.ino());
    let input = || -> io::Result<_> {
        let mut input = bu_sys::stdin_file()?;
        Ok((place(input.metadata()?), input.stream_position()?))
    };
    let file = std::fs::metadata(path).map(place);
    file.is_ok_and(|file| file.0 && input().is_ok_and(|input| input == (file, 0)))
}

// The reference compares BASE with THEIRS, then MINE with THEIRS. For any output but
// the report, it is THEIRS with BASE, then MINE with BASE. Each
// comparison opens both of its files before reading either, so a missing
// file stops it before standard input is read, and a binary file fails
// only a comparison whose two files differ.
fn read_inputs(operands: &[&OsStr], text: bool, merge: bool) -> io::Result<Option<[Vec<u8>; 3]>> {
    const FAILED: &[u8] = b"diff3: subsidiary program 'diff' failed (exit status 2)\n";
    let mut files: [Vec<u8>; 3] = Default::default();
    let mut loaded = [false; 3];
    let pairs = if merge {
        [[2, 1], [0, 1]]
    } else {
        [[1, 2], [0, 2]]
    };
    for pair in pairs {
        let kinds = pair.map(|i| {
            (operands[i] != "-").then(|| std::fs::metadata(operands[i]).ok().map(|m| m.is_dir()))
        });
        if let [Some(Some(a)), Some(Some(b))] = kinds {
            if a != b {
                let kind = |dir| if dir { "directory" } else { "regular file" };
                let [x, y] = pair.map(|i| operands[i].as_bytes());
                complain(&[
                    b"diff3: diff failed: File ",
                    x,
                    format!(" is a {} while file ", kind(a)).as_bytes(),
                    y,
                    format!(" is a {}\n", kind(b)).as_bytes(),
                ]);
                return Ok(None);
            }
        }
        let mut opened = Vec::new();
        let mut failed = false;
        for i in pair.into_iter().filter(|&i| !loaded[i]) {
            if operands[i] == "-" {
                opened.push((i, None));
                continue;
            }
            match File::open(operands[i]) {
                Ok(file) => opened.push((i, Some(file))),
                Err(e) => {
                    failed = true;
                    complain(&[
                        b"diff: ",
                        operands[i].as_bytes(),
                        format!(": {}\n", bu_diag::file_error(&e)).as_bytes(),
                    ]);
                }
            }
        }
        if failed {
            complain(&[FAILED]);
            return Ok(None);
        }
        for (i, file) in opened {
            let [x, y] = pair;
            let other = OsStr::new(operands[x + y - i]);
            let result = match file {
                Some(mut file) => file.read_to_end(&mut files[i]),
                // A file is the same as itself without a look at it, and then standard
                // input still has it for the other comparison.
                None if starts(other) => std::fs::read(other).map(|data| {
                    files[i] = data;
                    0
                }),
                None => bu_sys::stdin().and_then(|mut input| input.read_to_end(&mut files[i])),
            };
            if let Err(e) = result {
                let message = format!(": {}\n", bu_diag::file_error(&e));
                complain(&[
                    b"diff: ",
                    operands[i].as_bytes(),
                    message.as_bytes(),
                    FAILED,
                ]);
                return Ok(None);
            }
            loaded[i] = true;
        }
        let [a, b] = pair.map(|i| &files[i]);
        if !text && a != b && (a.contains(&0) || b.contains(&0)) {
            let [x, y] = pair.map(|i| operands[i].as_bytes());
            complain(&[
                b"diff3: diff failed: Binary files ",
                x,
                b" and ",
                y,
                b" differ\n",
            ]);
            return Ok(None);
        }
    }
    Ok(Some(files))
}

fn run(p: Parsed) -> io::Result<u8> {
    let usage = |reason: &str| io::Error::other(Usage(reason.into()));
    let mut labels = Vec::new();
    let mut mode = None;
    let (mut quit, mut strip) = (false, false);
    let (mut merge, mut tab, mut text) = (false, false, false);
    let mut program = None;
    for o in p.options {
        match o.name {
            "merge" => merge = true,
            "write-quit" => quit = true,
            "strip-trailing-cr" => strip = true,
            "initial-tab" => tab = true,
            "text" => text = true,
            "diff-program" => program = o.value,
            "label" if labels.len() < 3 => labels.extend(o.value),
            "label" => return Err(usage("too many file label options")),
            key => {
                if mode.replace(key).is_some_and(|old| old != key) {
                    return Err(usage("incompatible options"));
                }
            }
        }
    }
    let mode = match mode {
        // The original takes them for two, and writes the same with each.
        Some("overlap-marked") => "overlap-only",
        Some(mode) => mode,
        None if merge => "show-all",
        None => "report",
    };
    // Only these modes write labels.
    if merge && quit || !labels.is_empty() && !matches!(mode, "show-all" | "show-overlap") {
        return Err(usage("incompatible options"));
    }
    match p.operands.len() {
        0 => return Err(operand_usage("missing operand after", OsStr::new("diff3"))),
        1 | 2 => {
            return Err(operand_usage(
                "missing operand after",
                p.operands[p.operands.len() - 1],
            ))
        }
        3 => {}
        _ => return Err(operand_usage("extra operand", p.operands[3])),
    }
    // The file that takes part in both comparisons is read twice, so the reference
    // refuses a second '-' beside it. The other two may both be standard input, but not
    // for a merge, which reads MINE again.
    let anchor = if mode == "report" { 2 } else { 1 };
    let stdin = |i: usize| p.operands[i] == "-";
    if stdin(anchor) && (stdin(0) || stdin(3 - anchor)) || merge && stdin(0) && stdin(2) {
        return Err(io::Error::other(
            "'-' specified for more than one input file",
        ));
    }
    labels.extend(&p.operands[labels.len()..]);
    let Some(mut files) = read_inputs(&p.operands, text || program.is_some(), mode != "report")?
    else {
        return Ok(2);
    };
    // A merge copies MINE's unchanged lines as they are, CRs included; the
    // comparison, and the text it supplies, use the stripped lines.
    let mine = (strip && merge).then(|| files[0].clone());
    // The other program strips the lines itself.
    let whole = (strip && program.is_some()).then(|| files.clone());
    if strip {
        for data in &mut files {
            let mut used = 0;
            for i in 0..data.len() {
                if data[i] == b'\r' && data.get(i + 1) == Some(&b'\n') {
                    continue;
                }
                data[used] = data[i];
                used += 1;
            }
            data.truncate(used);
        }
    }
    let lines: [Lines; 3] = files
        .each_ref()
        .map(|d| d.split_inclusive(|&c| c == b'\n').collect());
    // Stripping a CR before LF keeps the line count, so indexes agree.
    let mine: Lines = match &mine {
        Some(data) => data.split_inclusive(|&c| c == b'\n').collect(),
        None => lines[0].clone(),
    };
    let finder = program.map(|program| Finder {
        program,
        options: [
            (text, "-a"),
            (strip, "--strip-trailing-cr"),
            (true, "--horizon-lines=100"),
        ]
        .into_iter()
        .filter_map(|(on, option)| on.then_some(OsStr::new(option)))
        .collect(),
        operands: &p.operands,
    });
    let find = |i: usize| -> io::Result<(usize, Edits)> {
        let edits = match &finder {
            Some(finder) => finder.edits(
                whole.as_ref().unwrap_or(&files),
                lines.each_ref().map(Vec::len),
                i,
                anchor,
            )?,
            None => {
                let options = bu_diff::Options {
                    // As in the call of diff above.
                    horizon: 100,
                    ..Default::default()
                };
                // The order matters where several scripts are equally short.
                let diff = bu_diff::compare(&files[i], &files[anchor], &options);
                let edits = diff.edits().map(|(a, b)| (b, a)).collect();
                edits
            }
        };
        Ok((i, edits))
    };
    let edits = [find(if anchor == 2 { 1 } else { 2 })?, find(0)?];
    let script = !merge && mode != "report";
    if script {
        // A script cannot say it. Each comparison does, for each file that it finds
        // different at the end.
        let cut = |i: usize, end: usize| {
            end == lines[i].len() && lines[i].last().is_some_and(|line| !line.ends_with(b"\n"))
        };
        for (i, edits) in &edits {
            let Some((a, b)) = edits.last() else {
                continue;
            };
            for (side, range) in [(anchor, a), (*i, b)] {
                if !range.is_empty() && cut(side, range.end) {
                    complain(&[b"diff3: No newline at end of file\n"]);
                }
            }
        }
    }
    let mut changes = hunks(edits, anchor);
    if script {
        changes.reverse()
    }
    let mut out = io::BufWriter::new(bu_diag::Labeled::new("standard output", bu_sys::Stdout));
    let mut status = 0;
    let mut cursor = 0;
    for h in changes {
        let parts: [&[&[u8]]; 3] = std::array::from_fn(|i| &lines[i][h[i].clone()]);
        // MINE and THEIRS were not compared with each other for a script, which
        // takes them for the same also if only the last newline differs.
        let same = || {
            let [a, b] = [0, 2].map(|i| parts[i].concat());
            let [a, b] = [&a, &b].map(|t| t.strip_suffix(b"\n").unwrap_or(t));
            script && a == b && parts[0].len() == parts[2].len()
        };
        let odd = if parts[1] == parts[2] {
            1
        } else if parts[0] == parts[1] {
            3
        } else if parts[0] == parts[2] || same() {
            2
        } else {
            0
        };
        if mode == "report" {
            report(&mut out, &h, parts, odd, tab)?;
            continue;
        }
        if odd == 1
            || odd == 2 && mode != "show-all"
            || mode == "easy-only" && odd != 3
            || mode == "overlap-only" && odd != 0
        {
            continue;
        }
        let r = &h[0];
        if merge {
            copy(&mut out, &mine[cursor..r.start])?;
            cursor = r.end
        }
        if odd == 3 || !matches!(mode, "show-all" | "show-overlap") {
            if script {
                let mut cmd = address(r);
                if parts[2].is_empty() {
                    cmd.pop();
                    cmd.push('d')
                }
                writeln!(out, "{cmd}")?;
                if parts[2].is_empty() {
                    continue;
                }
            }
            if script {
                ed_block(&mut out, r.start, &parts[2].concat(), false)?
            } else {
                copy(&mut out, parts[2])?;
            }
            continue;
        }
        status = 1;
        // Keep the local block in place in an ed script. Append the suffix
        // first so that all subsequent addresses still refer to original lines.
        let mut before = Vec::new();
        let mut after = Vec::new();
        if odd == 2 {
            marker(&mut before, b"<<<<<<< ", labels[1])?;
            conflict_text(&mut before, parts[1], script)?;
            before.extend(b"=======\n");
        } else {
            marker(&mut before, b"<<<<<<< ", labels[0])?;
            if mode == "show-all" {
                marker(&mut after, b"||||||| ", labels[1])?;
                conflict_text(&mut after, parts[1], script)?
            }
            after.extend(b"=======\n");
            conflict_text(&mut after, parts[2], script)?;
        }
        marker(&mut after, b">>>>>>> ", labels[2])?;
        if merge {
            out.write_all(&before)?;
            copy(&mut out, parts[0])?;
            out.write_all(&after)?
        } else {
            for (at, block) in [(r.end, after), (r.start, before)] {
                writeln!(out, "{at}a")?;
                ed_block(&mut out, at, &block, true)?
            }
        }
    }
    if merge {
        copy(&mut out, &mine[cursor..])?
    }
    if script && quit {
        out.write_all(b"w\nq\n")?;
    }
    out.flush()?;
    Ok(status)
}
