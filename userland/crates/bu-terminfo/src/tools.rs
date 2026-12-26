use super::*;
use scan::{read, Source};
use source::{render, resolve, Style};
use std::{io::Read, os::unix::ffi::OsStringExt};

/// A diagnostic in the reference's words, kept as bytes so that names that
/// are not UTF-8 reach stderr unchanged. `prefix` puts the command's name
/// first; `usage` follows the message with the command's synopsis.
#[derive(Debug)]
struct Message {
    text: Vec<u8>,
    prefix: bool,
    usage: bool,
}
impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.text.escape_ascii())
    }
}
impl std::error::Error for Message {}
fn message(parts: &[&[u8]], prefix: bool, usage: bool) -> io::Error {
    io::Error::other(Message {
        text: parts.concat(),
        prefix,
        usage,
    })
}
fn compiler_usage(name: &str) -> String {
    format!("{name} [-e names] [-o dir] [-R name] [-v[n]] [-V] [-w[n]] [-1aCDcfGgIKLNrsTtUx] source-file")
}
/// The one-line synopsis the reference prints after an option error.
fn synopsis(name: &str) -> String {
    match name {
        "toe" => "usage: toe [-ahsuUV] [-v n] [file...]".into(),
        "infocmp" => "Usage: infocmp [options] [-A directory] [-B directory] [termname...]".into(),
        _ => format!("Usage: {}\n{OPTIONS}", compiler_usage(name)),
    }
}
/// What the three names of the compiler take.
const OPTIONS: &str = "
What to print:
  -C, -K       termcap, or termcap that BSD reads
  -I, -L       terminfo, or terminfo with the long names
  -c           only what is wrong with the source
  -e NAMES     only the entries with these names, with commas between them
  -r           each entry whole, with what its use= or tc= names put in
  -R SYSTEM    only what SVr1, Ultrix, HP, AIX, or BSD had
  -a, -t       with the capabilities that are commented out, or without them
  -x           also capabilities that no table names
  -N, -U       without the defaults of termcap, left out or not filled in
  -T           at any length
How to print it:
  -0, -1       on one line, or one capability on each
  -w[N], -W    N columns wide, and break strings that are longer
  -f           show the conditions of a string by indenting
  -g, -G       constants as numbers, or as characters
  -q           no comments
  -Q[N]        the compiled entry, in hexadecimal (1), base64 (2), or both (3)
What to install:
  -o DIR       put the compiled entries in DIR
  -s           say how many entries were written
About the program:
  -D           list the directories of compiled entries
  -v[N]        tell more
  -V           print the version";
/// An error that was already told.
pub(super) fn reported() -> io::Error {
    message(&[], false, false)
}

pub(super) struct Options {
    flags: Vec<u8>,
    pub width: usize,
    /// The forms of a compiled entry to print (-Q): 1 for hexadecimal, and 2 for base64.
    dump: usize,
    pub sort: u8,
    /// The older system to keep to (-R), by its first letter.
    pub subset: Option<u8>,
    /// What stands before the name of another description.
    pub uses: &'static [u8],
    dirs: [Option<PathBuf>; 2],
    output: Option<PathBuf>,
    /// The names to keep to (-e). An empty list keeps nothing.
    select: Option<Vec<Vec<u8>>>,
    files: Vec<OsString>,
}
impl Options {
    pub fn has(&self, f: u8) -> bool {
        self.flags.contains(&f)
    }
    /// Take names that no table has (-x). -a does so too.
    pub fn extended(&self) -> bool {
        self.has(b'x') || self.has(b'a')
    }
    fn read(name: &str, mut args: impl Iterator<Item = OsString>) -> io::Result<Self> {
        let mut o = Self {
            flags: match name {
                "captoinfo" => vec![b'I'],
                "infotocap" => vec![b'C'],
                _ => vec![],
            },
            width: 60,
            dump: 0,
            sort: b'i',
            subset: None,
            uses: if name == "infotocap" { b"tc=" } else { b"use=" },
            dirs: [None, None],
            output: None,
            select: None,
            files: vec![],
        };
        while let Some(a) = args.next() {
            if a == "--" {
                o.files.extend(args);
                break;
            }
            if a == "--help" {
                o.flags.push(b'?');
                continue;
            }
            if a == "--version" {
                o.flags.push(b'V');
                continue;
            }
            if a == "-" || !a.as_bytes().starts_with(b"-") {
                o.files.push(a);
                continue;
            }
            let mut rest = &a.as_bytes()[1..];
            while let Some((&f, r)) = rest.split_first() {
                rest = r;
                let required = match name {
                    "infocmp" => b"ABsw".as_slice(),
                    "toe" => b"uU",
                    _ => b"eoR",
                };
                let allowed = match name {
                    "infocmp" => b"01cCdDILnqVx".as_slice(),
                    "toe" => b"ahsV",
                    _ => b"01acCDfgGIKLNqrsTtUVWx",
                };
                let compiler = !matches!(name, "infocmp" | "toe");
                if compiler && matches!(f, b'w' | b'Q' | b'v') {
                    // The number is the digits that follow.
                    let n = rest.iter().take_while(|c| c.is_ascii_digit()).count();
                    let digits = std::str::from_utf8(&rest[..n]).unwrap_or_default();
                    rest = &rest[n..];
                    if f == b'w' {
                        o.width = digits.parse().unwrap_or(0);
                    } else if f == b'Q' {
                        o.dump = digits.parse::<usize>().unwrap_or(0) & 3;
                    } else {
                        o.flags.push(f);
                    }
                    continue;
                }
                if required.contains(&f) || f == b'w' {
                    let v = if !rest.is_empty() {
                        let s = OsStr::from_bytes(rest).to_owned();
                        rest = &[];
                        s
                    } else if !required.contains(&f) {
                        continue;
                    } else {
                        args.next().ok_or_else(|| {
                            message(
                                &[b"option requires an argument -- '", &[f], b"'"],
                                true,
                                true,
                            )
                        })?
                    };
                    match f {
                        b'A' | b'B' => o.dirs[(f - b'A') as usize] = Some(v.into()),
                        b'o' => o.output = Some(v.into()),
                        b'e' => {
                            // A name with a slash is a file with a name on each line.
                            let (names, between) = if v.as_bytes().contains(&b'/') {
                                (load_named(&v)?, b'\n')
                            } else {
                                (v.into_vec(), b',')
                            };
                            let names = names.split(|&c| c == between).map(<[u8]>::trim_ascii);
                            o.select = Some(
                                names
                                    .filter(|n| !n.is_empty())
                                    .map(<[u8]>::to_vec)
                                    .collect(),
                            )
                        }
                        b'R' => {
                            // The reference takes any other name for none.
                            o.subset = [b"SVr1".as_slice(), b"Ultrix", b"HP", b"AIX", b"BSD"]
                                .iter()
                                .find(|n| **n == v.as_bytes())
                                .map(|n| n[0]);
                        }
                        b'w' => {
                            o.width = v.to_str().and_then(|s| s.parse().ok()).ok_or_else(|| {
                                message(
                                    &[b"Expected a number, not \"", v.as_bytes(), b"\""],
                                    false,
                                    false,
                                )
                            })?
                        }
                        b's' => o.sort = *v.as_bytes().first().ok_or_else(bad)?,
                        b'u' | b'U' => o.files.push(v),
                        _ => (),
                    }
                } else if !allowed.contains(&f) {
                    return Err(message(&[b"invalid option -- '", &[f], b"'"], true, true));
                }
                if b"CIL".contains(&f) {
                    o.flags.retain(|x| !b"CIL".contains(x));
                }
                match f {
                    b'0' => {
                        o.width = usize::MAX;
                        o.flags.retain(|&x| x != b'1');
                    }
                    b'1' => {
                        o.width = 0;
                        o.flags.retain(|&x| x != b'0');
                    }
                    _ => (),
                }
                o.flags.push(f);
            }
        }
        // -K alone prints termcap too. ncurses installs the entries then, over
        // those that are there.
        if o.has(b'K') && !o.flags.iter().any(|f| b"CIL".contains(f)) {
            o.flags.push(b'C');
        }
        // infocmp keeps to what BSD's termcap had.
        if name == "infocmp" && o.has(b'C') {
            o.subset = Some(b'B');
        }
        Ok(o)
    }
}
fn path(out: &mut dyn Write, p: &Path) -> io::Result<()> {
    out.write_all(p.as_os_str().as_bytes())
}
fn load(p: &OsStr) -> io::Result<Vec<u8>> {
    if p != "-" {
        return fs::read(p);
    }
    let mut data = vec![];
    io::stdin().read_to_end(&mut data)?;
    Ok(data)
}
/// Read a file of the compiler's, and name it in the error.
fn load_named(p: &OsStr) -> io::Result<Vec<u8>> {
    load(p).map_err(|e| {
        let reason = bu_diag::file_error(&e);
        message(
            &[b"cannot open '", p.as_bytes(), b"': ", reason.as_bytes()],
            true,
            false,
        )
    })
}
fn toe(o: &Options, out: &mut dyn Write) -> io::Result<()> {
    if o.has(b'u') || o.has(b'U') {
        let mut graph = BTreeMap::<Vec<u8>, Vec<Vec<u8>>>::new();
        let source = o.files.first().ok_or_else(bad)?;
        let data =
            load(source).map_err(|_| message(&[b"can't open ", source.as_bytes()], true, false))?;
        for e in read(&data, source.as_bytes(), o, true)?.entries {
            for parent in &e.uses {
                let (key, val) = if o.has(b'u') {
                    (e.id(), parent.as_slice())
                } else {
                    (parent.as_slice(), e.id())
                };
                graph.entry(key.to_vec()).or_default().push(val.to_vec());
            }
        }
        for (key, values) in graph {
            out.write_all(&key)?;
            out.write_all(b": ")?;
            out.write_all(&values.join(&b' '))?;
            writeln!(out)?;
        }
        return Ok(());
    }
    let dirs = if o.files.is_empty() {
        roots()
    } else {
        o.files.iter().map(PathBuf::from).collect()
    };
    for dir in dirs {
        if !dir.is_dir() && o.files.is_empty() {
            continue;
        }
        // A directory that cannot be read is skipped without an error, as
        // the reference does in the suite's absent-dir case.
        let Ok(subs) = fs::read_dir(&dir) else {
            continue;
        };
        let mut rows = BTreeMap::new();
        for sub in subs {
            let sub = sub?;
            if !sub.file_type()?.is_dir() {
                continue;
            }
            for item in fs::read_dir(sub.path())? {
                let item = item?;
                if !item.file_type()?.is_file() {
                    continue;
                }
                if let Ok(e) = Entry::decode(&fs::read(item.path())?) {
                    if item.file_name().as_bytes() == e.id() {
                        rows.insert(e.id().to_vec(), e.names);
                    }
                }
            }
        }
        if o.has(b'h') {
            out.write_all(b"#\n#")?;
            path(out, &dir)?;
            out.write_all(b":\n#\n")?;
        }
        for (id, names) in &rows {
            out.write_all(id)?;
            out.write_all(&b"          "[id.len().min(10)..])?;
            out.write_all(b"\t")?;
            out.write_all(names.rsplit(|&c| c == b'|').next().unwrap())?;
            writeln!(out)?;
        }
        if !o.has(b'a') && o.files.is_empty() && !rows.is_empty() {
            break;
        }
    }
    Ok(())
}
fn describe(o: &Options, out: &mut dyn Write) -> io::Result<()> {
    let mut files = o.files.clone();
    if files.is_empty() {
        files.push(
            env::var_os("TERM")
                .ok_or_else(|| message(&[b"environment variable TERM not set"], true, false))?,
        )
    }
    let entries = files
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let d = o.dirs[i.min(1)].as_deref();
            lookup(n.as_bytes(), d)
                .or_else(|e| {
                    if d.is_none() && e.kind() == io::ErrorKind::NotFound {
                        Entry::load(n).map(|x| (x, PathBuf::from("built-in")))
                    } else {
                        Err(e)
                    }
                })
                .map_err(|e| {
                    if e.kind() == io::ErrorKind::NotFound {
                        message(
                            &[
                                b"error: no match in terminfo database for terminal type \"",
                                n.as_bytes(),
                                b"\"",
                            ],
                            true,
                            false,
                        )
                    } else {
                        e
                    }
                })
        })
        .collect::<io::Result<Vec<_>>>()?;
    let (e, from) = &entries[0];
    if entries.len() == 1 {
        if !o.has(b'q') {
            out.write_all(b"#\tReconstructed via infocmp from file: ")?;
            path(out, from)?;
            writeln!(out)?;
        }
        if o.has(b'C') {
            return termcap::render(e, o, out, true).map(|_| ());
        }
        return render(e, o, out);
    }
    for (other, _) in &entries[1..] {
        if !o.has(b'q') {
            out.write_all(b"comparing ")?;
            out.write_all(e.id())?;
            out.write_all(b" to ")?;
            out.write_all(other.id())?;
            writeln!(out, ".")?;
        }
        for (kind, title) in ["booleans", "numbers", "strings"].iter().enumerate() {
            if !o.has(b'q') {
                writeln!(out, "    comparing {title}.")?;
            }
            let mut keys: Vec<_> = catalog()
                .iter()
                .filter(|k| k.kind == kind && (o.has(b'x') || !k.short.starts_with(b"OT")))
                .map(|k| k.short)
                .collect();
            if o.has(b'x') {
                keys.extend(
                    e.caps
                        .iter()
                        .chain(&other.caps)
                        .filter(|(_, v)| v.kind() == kind)
                        .map(|(k, _)| k.as_slice()),
                );
            }
            keys.sort();
            keys.dedup();
            for k in keys {
                let (a, b) = (e.caps.get(k), other.caps.get(k));
                if if o.has(b'c') {
                    a.is_some() && a == b
                } else if o.has(b'n') {
                    a.is_none() && b.is_none()
                } else {
                    a != b
                } {
                    out.write_all(b"\t")?;
                    out.write_all(k)?;
                    for (sep, v) in [(": ", a), (if kind == 0 { ":" } else { ", " }, b)] {
                        write!(out, "{sep}")?;
                        match v {
                            Some(Value::Flag) => write!(out, "T")?,
                            Some(Value::Number(n)) => write!(out, "{n}")?,
                            Some(Value::Text(t)) => {
                                out.write_all(b"'")?;
                                out.write_all(&source::escape(t, Style::Terminfo))?;
                                out.write_all(b"'")?
                            }
                            None => out.write_all([b"F".as_slice(), b"NULL", b"NULL"][kind])?,
                        }
                    }
                    writeln!(out, ".")?;
                }
            }
        }
    }
    Ok(())
}
fn install(root: &Path, e: &Entry) -> io::Result<()> {
    let data = e.encode()?;
    for alias in e.aliases() {
        safe(alias)?;
        let dir = root.join(OsStr::from_bytes(&alias[..1]));
        fs::create_dir_all(&dir)?;
        if fs::symlink_metadata(&dir)?.file_type().is_symlink() {
            return Err(bad());
        }
        let tmp = dir.join(format!(".tic-{}", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        if let Err(err) = file
            .write_all(&data)
            .and_then(|()| fs::rename(&tmp, dir.join(OsStr::from_bytes(alias))))
        {
            let _ = fs::remove_file(tmp);
            return Err(err);
        }
    }
    Ok(())
}
fn run(name: &str, version: &str, o: Options, out: &mut dyn Write) -> io::Result<()> {
    if o.has(b'?') {
        let usage = match name {
            "toe" => "[-ahs] [directory ...] or toe -u|-U source",
            "infocmp" => "[-1CIx] [-A dir] [-B dir] [term ...]",
            _ => "[option]... source",
        };
        let purpose = match name {
            "toe" => "List terminal names or show dependencies in either direction.",
            "infocmp" => "Display a description or compare terminal capabilities.",
            _ => "Check, translate, or compile terminal descriptions.",
        };
        writeln!(out, "Usage: {name} {usage}\n{purpose}")?;
        if !matches!(name, "toe" | "infocmp") {
            writeln!(out, "{OPTIONS}")?;
        }
        return Ok(());
    }
    if o.has(b'V') {
        return writeln!(out, "{}", bu_diag::version_line(name, version));
    }
    if o.has(b'D') {
        for p in roots() {
            path(out, &p)?;
            writeln!(out)?;
        }
        return Ok(());
    }
    if name == "toe" {
        return toe(&o, out);
    }
    if name == "infocmp" {
        return describe(&o, out);
    }
    if o.files.len() > 1 {
        return Err(io::Error::other(format!(
            "Too many file names.  Usage:\n\t{}",
            compiler_usage(name)
        )));
    }
    compile(name, &o, out)
}
/// Translate, check, or install the descriptions of a source.
fn compile(name: &str, o: &Options, out: &mut dyn Write) -> io::Result<()> {
    let show = o.flags.iter().any(|f| b"ICL".contains(f));
    let termcap = o.has(b'C');
    let check = o.has(b'c');
    let mut select = o.select.clone();
    let mut from = o.files.first().cloned();
    let mut held = None;
    if from.is_none() && name == "captoinfo" {
        from = Some("/etc/termcap".into());
        // TERMCAP names a file or holds a description, and is for one terminal.
        if let (Some(value), Some(term)) = (env::var_os("TERMCAP"), env::var_os("TERM")) {
            select = Some(vec![term.into_vec()]);
            if value.as_bytes().starts_with(b"/") || Path::new(&value).exists() {
                from = Some(value);
            } else {
                from = Some("$TERMCAP".into());
                held = Some(value.into_vec());
            }
        }
    }
    let Some(from) = &from else {
        return Err(io::Error::other(format!(
            "File name needed.  Usage:\n\t{}",
            compiler_usage(name)
        )));
    };
    let data = if let Some(text) = held {
        Ok(text)
    } else if from != "-" && Path::new(from).is_dir() {
        Err(message(
            &[b"cannot open '", from.as_bytes(), b"'; it is not a file"],
            true,
            false,
        ))
    } else {
        load_named(from)
    }?;
    if let Some(names) = select.as_ref().filter(|_| o.has(b's')) {
        let mut text = b"Entries that will be compiled:\n".to_vec();
        for (i, name) in names.iter().enumerate() {
            text.extend([format!("{}:", i + 1).as_bytes(), name, b"\n"].concat());
        }
        io::stderr().lock().write_all(&text)?;
    }
    if o.has(b'v') && (show || check) {
        let (order, form) = match () {
            () if termcap => ("termcap name", 2),
            () if o.has(b'L') => ("C variable", 1),
            () => ("terminfo name", 0),
        };
        let version = match o.subset {
            None => 0,
            Some(b'H') => 2,
            Some(b'A') => 3,
            Some(b'B') => 4,
            Some(_) => 1,
        };
        bu_sys::eprintln!("{name}: sorting by {order} order");
        let width = o.width.min(65535);
        bu_sys::eprintln!("{name}: width = {width}, tversion = {version}, outform = {form}");
    }
    let file: &[u8] = if from == "-" {
        b"<stdin>"
    } else {
        from.as_bytes()
    };
    let source = read(&data, file, o, false)?;
    let root = o
        .output
        .clone()
        .or_else(|| env::var_os("TERMINFO").map(PathBuf::from))
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".terminfo")));
    let mut count = 0;
    let Source {
        entries: all,
        before,
        after,
        lines,
    } = &source;
    let length = |what: &str, e: &Entry, n: usize| {
        let text = message(
            &[
                what.as_bytes(),
                e.id(),
                format!(" entry is {n} bytes long").as_bytes(),
            ],
            true,
            false,
        );
        tell(name, &text)
    };
    let dump = show && !termcap && !check && o.dump != 0;
    let mut whole = o.has(b'r') || check || !show || dump;
    let mut resolved = Vec::new();
    if whole {
        for e in all {
            match resolve(e, all, &mut vec![]) {
                Ok(r) => resolved.push(r),
                Err(_) if show || check => {
                    let end = format!("\", line {lines}, terminal '");
                    let used = e.uses.first().map_or(b"".as_slice(), |u| u);
                    let text = [
                        b"\"",
                        file,
                        end.as_bytes(),
                        e.id(),
                        b"': resolution of use=",
                        used,
                        b" failed",
                    ];
                    tell(name, &message(&text, false, false))?;
                    if !check {
                        return Err(reported());
                    }
                    whole = false;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
    }
    for (i, e) in all.iter().enumerate() {
        // The description counts as a name here.
        let mut names = e.names.split(|&c| c == b'|');
        if let Some(wanted) = &select {
            if !names.any(|n| wanted.iter().any(|w| w == n)) {
                continue;
            }
        }
        if check {
            let Some(r) = resolved.get(i).filter(|_| whole) else {
                continue;
            };
            if !show {
                r.encode()?;
                continue;
            }
            let mut quiet = Vec::new();
            let long = if termcap {
                termcap::too_long(r, o)
            } else {
                render(r, o, &mut quiet)?;
                Some(quiet.len() - 1).filter(|n| *n > 4096)
            };
            if let Some(n) = long {
                length("resolved ", e, n)?;
            }
            if termcap {
                if let Some(n) = termcap::render(r, o, out, false)? {
                    length("", e, n)?;
                }
            }
            continue;
        }
        let item = if whole { &resolved[i] } else { e };
        if show {
            if !o.has(b'q') {
                out.write_all(&before[i])?;
            }
            if termcap {
                if let Some(n) = termcap::render(item, o, out, true)? {
                    out.flush()?;
                    length("", e, n)?;
                }
            } else if dump {
                print_compiled(item, o, out)?
            } else {
                render(item, o, out)?
            }
        } else {
            install(root.as_deref().ok_or_else(bad)?, &to_compile(item, o))?
        }
        count += 1
    }
    if show && !check && !o.has(b'q') {
        out.write_all(after)?;
    }
    if o.has(b's') && !show {
        let root = root.unwrap_or_default();
        let place = root.canonicalize().unwrap_or(root);
        match count {
            0 => bu_sys::eprintln!("No entries written"),
            n => bu_sys::eprintln!("{n} entries written to {}", place.display()),
        }
    }
    Ok(())
}
/// What a compiled entry holds: the capabilities that terminfo no longer has
/// stay out of it without -x or -a, and those commented out with -t.
fn to_compile(e: &Entry, o: &Options) -> Entry {
    let mut e = e.clone();
    let kept = |name: &[u8]| {
        !(name[0] == b'.' && o.has(b't'))
            && (o.extended()
                || !name.starts_with(b"OT") && !matches!(name, b"meml" | b"memu" | b"box1"))
    };
    e.caps.retain(|name, _| kept(name));
    e.cancel.retain(|name| kept(name));
    e
}
/// Print a compiled entry as text, which TERMINFO may hold (-Q).
fn print_compiled(e: &Entry, o: &Options, out: &mut dyn Write) -> io::Result<()> {
    let data = to_compile(e, o).encode()?;
    // A line ends before the first piece that does not fit. The end of the
    // hexadecimal form is a piece too, and base64 comes in pieces of one, one,
    // and two characters (tic -I -Q3 -w0 to -w60).
    let mut pieces: Vec<Vec<u8>> = Vec::new();
    if o.dump & 1 != 0 {
        pieces.push(b"hex:".to_vec());
        pieces.extend(data.iter().map(|b| format!("{b:02X}").into_bytes()));
    }
    if o.dump == 3 {
        pieces.push(b"\n".to_vec());
    }
    if o.dump & 2 != 0 {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        pieces.push(b"b64:".to_vec());
        for group in data.chunks(3) {
            let byte = |i: usize| usize::from(group.get(i).copied().unwrap_or(0));
            let n = byte(0) << 16 | byte(1) << 8 | byte(2);
            let mut text = [18, 12, 6, 0].map(|shift| DIGITS[n >> shift & 63]);
            text[group.len() + 1..].fill(b'=');
            pieces.extend([vec![text[0]], vec![text[1]]]);
            if group.len() == 2 {
                pieces.extend([vec![text[2]], vec![text[3]]]);
            } else {
                pieces.push(text[2..].to_vec());
            }
        }
    }
    let mut column = 0;
    for piece in pieces {
        if column > 0 && column + piece.len() > o.width {
            out.write_all(b"\n")?;
            column = 0;
        }
        out.write_all(&piece)?;
        column += piece.len();
    }
    writeln!(out)
}
/// Write a diagnostic.
fn tell(name: &str, e: &io::Error) -> io::Result<()> {
    let Some(m) = e.get_ref().and_then(|r| r.downcast_ref::<Message>()) else {
        return writeln!(io::stderr().lock(), "{name}: {}", bu_diag::file_error(e));
    };
    if m.text.is_empty() {
        return Ok(());
    }
    let mut text = if m.prefix {
        format!("{name}: ").into_bytes()
    } else {
        vec![]
    };
    text.extend_from_slice(&m.text);
    text.push(b'\n');
    if m.usage {
        text.extend_from_slice(synopsis(name).as_bytes());
        text.push(b'\n');
    }
    io::stderr().lock().write_all(&text)
}
/// Run tic, toe, infocmp, captoinfo or infotocap; `version` is the command's own.
pub fn command(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut out = bu_sys::stdout();
    match Options::read(name, argv.skip(1))
        .and_then(|o| run(name, version, o, &mut out))
        .and_then(|_| out.flush())
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = tell(name, &e);
            ExitCode::FAILURE
        }
    }
}

#[test]
fn listing_order() {
    let o = Options::read("infocmp", ["-1x".into()].into_iter()).unwrap();
    let e = &read(b"term, AX, am, OTbs, cub1=X, cub=Y, AZ=Z,", b"-", &o, true)
        .unwrap()
        .entries;
    let mut out = vec![];
    render(&e[0], &o, &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "term,\n\tOTbs,\n\tam,\n\tAX,\n\tcub=Y,\n\tcub1=X,\n\tAZ=Z,\n"
    );
}

#[test]
fn export_padding() {
    let o = Options::read("infotocap", ["-1".into()].into_iter()).unwrap();
    let source = br"term, el=\E[K$<3>, sgr=%?%p1%tX%;,";
    let e = &read(source, b"-", &o, true).unwrap().entries;
    let mut out = vec![];
    termcap::render(&e[0], &o, &mut out, true).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains(r":ce=3\E[K:") && text.contains(":..sa=%?%p1%tX%;:"),
        "{text}"
    );
}

#[test]
fn bsd_form_prints_and_never_installs() {
    for (flags, termcap) in [("-K", true), ("-cK", true), ("-KI", false), ("-LK", false)] {
        let o = Options::read("tic", [flags.into()].into_iter()).unwrap();
        assert_eq!(o.has(b'C'), termcap, "{flags}");
        assert!(o.flags.iter().any(|f| b"CIL".contains(f)), "{flags}");
    }
}

#[test]
fn an_escaped_digit_is_no_delay() {
    let o = Options::read("captoinfo", std::iter::empty()).unwrap();
    let source = br"term|A terminal:k1=\06123:k2=5\0607\E[K:k3=12\052x:k4=20\E[M:k5=1\
	2\E[M:";
    let e = &read(source, b"-", &o, true).unwrap().entries[0];
    for (key, text) in [
        ("kf1", "123"),
        ("kf2", "07\x1b[K$<5/>"),
        ("kf3", "*x$<12/>"),
        ("kf4", "\x1b[M$<20/>"),
        ("kf5", "\x1b[M$<12/>"),
    ] {
        assert_eq!(e.text(key), Some(text.as_bytes()), "{key}");
    }
}

#[test]
fn import_keys() {
    let o = Options::read("captoinfo", std::iter::empty()).unwrap();
    let source = br"term:@7=\EOF:#2=\E[1;2H:cl=50\E[H\E[J:";
    let e = &read(source, b"-", &o, true).unwrap().entries;
    assert_eq!(e[0].text("kend"), Some(&b"\x1bOF"[..]));
    assert_eq!(e[0].text("kHOM"), Some(&b"\x1b[1;2H"[..]));
    assert_eq!(e[0].text("clear"), Some(&b"\x1b[H\x1b[J$<50/>"[..]));
}
