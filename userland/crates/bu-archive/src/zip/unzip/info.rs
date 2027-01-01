//! zipinfo(1), which is also unzip -Z. Columns, and which lines go with which
//! options, come from captures.
use super::*;
use std::fmt::Write as _;

#[derive(Clone, Copy, Default, PartialEq)]
enum Format {
    /// -1
    Names,
    /// -2: the names, and what else is asked for
    Lines,
    #[default]
    Short,
    Medium,
    Long,
    /// -v: every field
    Verbose,
}

/// What zipinfo shows.
#[derive(Default)]
pub(super) struct Info {
    format: Format,
    header: bool,
    /// All messages go to standard output with the totals.
    pub totals: bool,
    comment: bool,
    members: bool,
    decimal: bool,
}

const HELP: &str = "\
Usage: zipinfo [OPTION]... ARCHIVE [PATTERN]... [-x PATTERN...]
  or:  unzip -Z[OPTION]... ARCHIVE [PATTERN]... [-x PATTERN...]
List what a ZIP archive says about its members. Quote patterns. ARCHIVE gets
.zip added if there is no such file, and can be a pattern too.

  -1  names only                         -2  names, but heed -h, -t, and -z
  -s  permissions, sizes, and dates      -m  the same, with the ratio
  -l  the same, with the packed size     -v  every field, one on a line
  -h  show the size of the archive       -t  show totals
  -z  show the archive's comment         -T  dates as digits, with seconds
  -C  ignore case in patterns            -W  * and ? do not match a slash
  -U  escape Unicode names               -UU  ignore them
  -M  show a screenful at a time
  -x  leave out the PATTERNs behind it

A dash in front of a letter turns the option off, as in -s-t. The variable
ZIPINFO, or else ZIPINFOOPT, can hold options that go first.";

/// None if the answer is out already.
pub(super) fn parse(version: &str, args: Vec<Vec<u8>>) -> Result<Option<Options>> {
    let mut o = Options {
        mode: Mode::Info,
        ..Default::default()
    };
    let refuse = |reason: &[&[u8]]| Err(options::refuse("zipinfo", reason));
    let mut args = options::environment("ZIPINFO", "ZIPINFOOPT")
        .into_iter()
        .chain(args)
        .peekable();
    let (mut format, mut header, mut totals) = (None, None, None);
    let mut asked = false;
    let mut off = 0;
    while let Some(arg) = args.next_if(|a| a.starts_with(b"-") && a.len() > 1) {
        match &arg[1..] {
            b"-" => break,
            b"-help" => {
                bu_diag::stdout(|out| writeln!(out, "{HELP}"))?;
                return Ok(None);
            }
            b"-version" => {
                bu_diag::print_version("zipinfo", version)?;
                return Ok(None);
            }
            [b'-', b'a'..=b'z', _, ..] => {
                return refuse(&[b"unrecognized option '", &arg, b"'"]);
            }
            _ => (),
        }
        for &b in &arg[1..] {
            if b == b'-' {
                off += 1;
                continue;
            }
            let on = off == 0;
            let kind = |f| on.then_some(f);
            match b {
                b'1' => format = kind(Format::Names),
                b'2' => format = kind(Format::Lines),
                b's' => format = kind(Format::Short),
                b'm' => format = kind(Format::Medium),
                b'l' => format = kind(Format::Long),
                b'h' => (header, asked) = (Some(on), asked || on),
                b't' => (totals, asked) = (Some(on), asked || on),
                b'z' => o.info.comment = on,
                b'T' => o.info.decimal = on,
                b'C' => o.fold = on,
                b'W' => o.whole_paths = on,
                b'U' => o.unicode = if on { o.unicode + 1 } else { 0 },
                b'x' => return refuse(&[b"-x goes behind the name of the archive"]),
                b'v' => format = kind(Format::Verbose),
                b'M' => o.pages = on,
                _ => return refuse(&[b"invalid option -- '", &shown(&[b], true), b"'"]),
            }
            off = 0;
        }
    }
    let Some(archive) = args.next() else {
        bu_diag::stdout(|out| writeln!(out, "{HELP}"))?;
        return Ok(None);
    };
    o.archive = archive;
    let (mut excluding, mut dir) = (false, false);
    while let Some(arg) = args.next() {
        if arg == b"-x" && !excluding {
            excluding = true;
        } else if arg.starts_with(b"-d") && !dir {
            // It is an option of unzip, whose -Z this can be.
            dir = true;
            if arg == b"-d" && args.next().is_none() {
                return refuse(&[b"-d needs a directory behind it"]);
            }
            bu_sys::eprintln!("{}", options::NO_DIRECTORY);
            // As in the original, it ends the names, unless it is in front of them.
            if excluding || !o.patterns.is_empty() {
                break;
            }
        } else if excluding {
            o.excluded.push(arg);
        } else {
            o.patterns.push(arg);
        }
    }
    // -h and -t alone show no members, unless some are named. For the original, -d is such a
    // name here.
    let all = o.patterns.is_empty() && o.excluded.is_empty() && !dir;
    let names = matches!(format, Some(Format::Names | Format::Lines));
    let whole = all && !names && (format.is_some() || !asked);
    let info = &mut o.info;
    info.members = format.is_some() || !asked || !all;
    info.format = format.unwrap_or_default();
    info.header = header.unwrap_or(whole);
    info.totals = totals.unwrap_or(whole);
    if info.format == Format::Names {
        (info.header, info.totals, info.comment) = (false, false, false);
    }
    if info.format == Format::Verbose {
        // It has a header and a comment of its own.
        info.header = header.unwrap_or(true);
        info.totals = totals.unwrap_or(false);
    }
    Ok(Some(o))
}

pub(super) fn archive(
    o: &Options,
    talk: &mut Talk,
    r: &mut (impl Read + Seek),
    name: &[u8],
    work: &mut Work,
) -> Result<Option<u8>> {
    let info = &o.info;
    let terminal = io::stdout().is_terminal();
    let named = shown(name, terminal);
    if info.header {
        talk.say(&[b"Archive:  ", &named, b"\n"])?;
    }
    let Some(survey) = Survey::read(r, work, &talk.shown(name), Vec::new(), o)? else {
        talk.warn(&[b"[", &talk.shown(name), b"]\n", NO_END])?;
        return Ok(None);
    };
    let verbose = info.format == Format::Verbose;
    let size = r.seek(io::SeekFrom::End(0))?;
    if verbose {
        fields::head(talk, &survey, size)?;
    } else if info.comment && !survey.comment.is_empty() {
        line(&mut talk.out, &remark(&survey.comment, terminal))?;
    }
    if info.header && !verbose {
        writeln!(
            talk.out,
            "Zip file size: {size} bytes, number of entries: {}",
            survey.count
        )?;
    }
    match survey.volumes {
        (this, first) if this > first => {
            let text = format!(
                "]:
     Zipfile is disk {this} of a multi-disk archive, and this is not the disk on
     which the central zipfile directory begins (disk {first}).\n"
            );
            talk.warn(&[b"\n   [", &talk.shown(name), text.as_bytes()])?;
            return Ok(Some(11));
        }
        (this, first) if this < first => {
            let text = format!(
                "]:  end-of-central-directory record claims this
  is disk {this} but that the central directory starts on disk {first}; this is a
  contradiction.  Attempting to process anyway.\n"
            );
            let name = talk.shown(name);
            let text = [b"\nwarning [", &name[..], text.as_bytes()].concat();
            talk.note(&Note(text, 1))?;
        }
        _ => (),
    }
    if survey.empty {
        let start: &[u8] = if verbose { b"\n  " } else { b"" };
        talk.say(&[start, b"Empty zipfile.\n"])?;
        return Ok(Some(1));
    }
    for note in &survey.notes {
        talk.note(note)?;
    }
    let chosen = members::choose(o, &survey.entries);
    let mut left = &chosen.places[..];
    let (mut size, mut packed) = (0i128, 0i128);
    let mut places = fields::Places::default();
    for (i, f) in survey.entries.iter().enumerate() {
        if let Some(note) = &f.misnamed {
            talk.note(note)?;
        }
        let chosen = left.split_first().filter(|(first, _)| **first == i);
        if verbose {
            fields::member(talk, &mut places, f, chosen.is_some() && info.members)?;
        }
        let Some((_, rest)) = chosen else {
            continue;
        };
        left = rest;
        let e = &f.entry;
        size += i128::from(e.size);
        packed += stored(e);
        if info.members && !verbose {
            if !matches!(info.format, Format::Names | Format::Lines) {
                talk.say(&[columns(info, f).as_bytes()])?;
            }
            line(&mut talk.out, &shown(&e.name, terminal))?;
        }
    }
    if let Some(note) = &survey.broken {
        talk.note(note)?;
        return Ok(Some(talk.status));
    }
    let n = chosen.places.len();
    if info.totals {
        let files = if n == 1 { "file" } else { "files" };
        let ratio = listing::saving(size, packed);
        let sign = if ratio < 0 { "-" } else { "" };
        let ratio = format!("{sign}{}.{}", ratio.abs() / 10, ratio.abs() % 10);
        writeln!(
            talk.out,
            "{n} {files}, {size} bytes uncompressed, {packed} bytes compressed:  {ratio}%"
        )?;
    }
    chosen.complain(talk)?;
    if verbose {
        talk.say(&[b"\n"])?;
    }
    if let Some(note) = &survey.unfinished {
        talk.note(note)?;
    }
    Ok(Some(match talk.status {
        0 | 1 if n == 0 => 11,
        status => status,
    }))
}

/// How much of the archive the data take, without what encryption adds.
fn stored(e: &Member) -> i128 {
    let sealed = e.flags & crypt::ENCRYPTED != 0;
    i128::from(e.compressed) - if sealed { i128::from(crypt::HEADER) } else { 0 }
}

/// All that stands in front of the name.
fn columns(info: &Info, f: &Found) -> String {
    let e = &f.entry;
    let version = e.creator & 255;
    let system = match e.creator >> 8 {
        0 => "fat",
        1 => "ami",
        2 => "vms",
        3 => "unx",
        4 => "cms",
        5 => "atr",
        6 => "hpf",
        7 => "mac",
        8 => "zzz",
        9 => "cpm",
        10 => "t20",
        11 => "ntf",
        12 => "qds",
        13 => "aco",
        14 => "vft",
        15 => "mvs",
        16 => "be",
        17 => "nsk",
        18 => "ths",
        19 => "osx",
        30 => "ath",
        _ => "???",
    };
    let mut kind = if e.attr & 1 != 0 { 't' } else { 'b' };
    if e.flags & crypt::ENCRYPTED != 0 {
        kind.make_ascii_uppercase();
    }
    // A bit from before the system numbers meant that times are in a field.
    let marked = e.external & 0x8000 != 0 && matches!(e.creator >> 8, 3 | 6 | 11);
    let extended = f.extended || marked;
    let extra = match (e.flags & directory::DESCRIPTOR != 0, extended) {
        (false, false) => '-',
        (false, true) => 'x',
        (true, false) => 'l',
        (true, true) => 'X',
    };
    let mut text = format!(
        "{:<10} {:2}.{} {system:<3} {:8} {kind}{extra}",
        permissions(e),
        version / 10,
        version % 10,
        e.size,
    );
    let _ = match info.format {
        Format::Medium => {
            // It rounds the tenths, and so loses some below zero.
            write!(text, "{:3}%", (listing::saving(e.size.into(), stored(e)) + 5) / 10)
        }
        Format::Long => write!(text, " {:8}", e.compressed),
        _ => Ok(()),
    };
    let _ = write!(text, " {} {} ", method(e), date(e, info.decimal));
    text
}

fn method(e: &Member) -> String {
    let effort = ['N', 'X', 'F', 'S'][usize::from(e.flags >> 1 & 3)];
    let name = match e.method {
        0 => "stor",
        1 => "shrk",
        n @ 2..=5 => return format!("re:{}", n - 1),
        // §4.4.4: the size of the window, and the number of trees.
        6 => {
            let window = if e.flags & 2 != 0 { 8 } else { 4 };
            return format!("i{window}:{}", if e.flags & 4 != 0 { 3 } else { 2 });
        }
        7 => "tokn",
        8 => return format!("def{effort}"),
        9 => return format!("d64{effort}"),
        10 => "dcli",
        12 => "bzp2",
        14 => "lzma",
        18 => "ters",
        19 => "lz77",
        97 => "wavp",
        98 => "ppmd",
        n => return format!("u{n:03}"),
    };
    name.into()
}

/// A date that the archive has as such is shown as it is, even if there is no
/// such day.
fn date(e: &Member, decimal: bool) -> String {
    let format = if decimal { "%Y%m%d.%H%M%S" } else { "%y-%b-%d %H:%M" };
    let local = e.modified.and_then(|t| Timestamp::new(t, 0).ok());
    if let Some(text) = local.and_then(|t| zone().format(t, format).ok()) {
        return text;
    }
    let d = e.dos;
    let (year, month, day) = (1980 + (d >> 25), d >> 21 & 15, d >> 16 & 31);
    let (hour, minute, second) = (d >> 11 & 31, d >> 5 & 63, (d & 31) * 2);
    if decimal {
        return format!("{year}{month:02}{day:02}.{hour:02}{minute:02}{second:02}");
    }
    let names = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let at = (month as usize * 3).wrapping_sub(3);
    let name = names.get(at..at.wrapping_add(3)).map_or(format!("{month:03}"), str::to_string);
    format!("{:02}-{name}-{day:02} {hour:02}:{minute:02}", year % 100)
}

/// The permissions as the system of the archive has them.
pub(super) fn permissions(e: &Member) -> String {
    let mode = e.external >> 16;
    let letters = |letters: &str, first: u32| -> String {
        let bit = |(i, c)| if mode & (first >> i) != 0 { c } else { '-' };
        letters.chars().enumerate().map(bit).collect()
    };
    match e.creator >> 8 {
        1 => {
            let kind = match mode & 0o6000 {
                0o2000 => '-',
                0o4000 => 'd',
                _ => '?',
            };
            return format!("{kind}{}", letters("hsparwed", 128));
        }
        2 => {
            let class = |shift: u32| {
                let bits = mode >> shift;
                let parts = [(4, "R"), (2, "W"), (1, "E"), (2, "D")];
                parts.map(|(bit, c)| if bits & bit != 0 { c } else { "" }).concat()
            };
            return format!("{},{},{}", class(6), class(3), class(0));
        }
        0 | 4 | 6 | 11 | 13 | 14 | 15 => {
            let attr = e.external & 255;
            let (fixed, folder) = (attr & 1 != 0, attr & 16 != 0);
            // Unix permissions beside the attributes count if they agree.
            let wanted = 0o400 | if fixed { 0 } else { 0o200 } | if folder { 0o100 } else { 0 };
            if e.creator >> 8 != 0 || mode & 0o700 != wanted {
                let set = |on: bool, c: char| if on { c } else { '-' };
                let start = e.name.iter().rposition(|&b| b == b'.').map_or(e.name.len(), |i| i + 1);
                let program = [&b"exe"[..], b"com", b"bat", b"cmd", b"btm"]
                    .iter()
                    .any(|end| e.name[start..].eq_ignore_ascii_case(end));
                let kind = match attr {
                    _ if attr & 8 != 0 => 'V',
                    _ => set(folder, 'd'),
                };
                return [
                    kind,
                    'r',
                    set(!fixed, 'w'),
                    set(folder || program, 'x'),
                    set(attr & 32 != 0, 'a'),
                    set(attr & 2 != 0, 'h'),
                    set(attr & 4 != 0, 's'),
                ]
                .iter()
                .collect();
            }
        }
        _ => (),
    }
    let kind = match mode >> 12 {
        1 => 'p',
        2 => 'c',
        4 => 'd',
        6 => 'b',
        8 => '-',
        10 => 'l',
        12 => 's',
        _ => '?',
    };
    let mut text: Vec<char> = format!("{kind}{}", letters("rwxrwxrwx", 256)).chars().collect();
    for (bit, place, letter) in [(0o4000, 3, 's'), (0o2000, 6, 's'), (0o1000, 9, 't')] {
        if mode & bit != 0 {
            let plain = text[place] == '-';
            text[place] = if plain { letter.to_ascii_uppercase() } else { letter };
        }
    }
    text.into_iter().collect()
}

/// From runs of the original: only a -d in front of all names lets more of them follow.
#[test]
fn a_folder_ends_the_names_behind_it() {
    let names = |line: &str| {
        let args = line.split(' ').map(|word| word.as_bytes().to_vec()).collect();
        let o = parse("0", args).ok().unwrap().unwrap();
        let text = |list: Vec<Vec<u8>>| String::from_utf8(list.join(&b' ')).unwrap();
        (text(o.patterns), text(o.excluded))
    };
    for (line, patterns, excluded) in [
        ("z -d dir a -x b", "a", "b"),
        ("z a -d dir b", "a", ""),
        ("z -x a -d dir b -x c", "", "a"),
        ("z -x -ddir b", "", ""),
        ("z a -x b -d dir -d", "a", "b"),
    ] {
        assert_eq!(names(line), (patterns.into(), excluded.into()), "{line}");
    }
}
