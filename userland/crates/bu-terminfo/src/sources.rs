//! How two files of descriptions in source form differ (infocmp -F).
use super::*;
use infocmp::{canceled, differences, known, own};
use std::collections::HashMap;
use tools::{load_named, message, reported, tell, tell_form, Options};

/// Where each name is. The description at the end of the names is none.
fn index(entries: &[Entry]) -> HashMap<&[u8], Vec<usize>> {
    let mut places: HashMap<&[u8], Vec<usize>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        for name in e.aliases() {
            let list = places.entry(name).or_default();
            if list.last() != Some(&i) {
                list.push(i);
            }
        }
    }
    places
}

/// Read a file, and see that all that its descriptions build on is there.
fn read(file: &OsStr, o: &Options) -> io::Result<Vec<Entry>> {
    let name = file.as_bytes();
    if o.has(b'v') {
        bu_sys::eprintln!("infocmp: reading the source {}", file.display());
    }
    let source = scan::read(&load_named(file)?, name, o, false)?;
    let mut entries = source.entries;
    let places = index(&entries);
    let mut missing = false;
    for (i, (e, lines)) in entries.iter().zip(&source.uses).enumerate() {
        let complain = |line: usize, what: &[&[u8]]| {
            let line = format!("\", line {line}, terminal '");
            let start: [&[u8]; 5] = [b"\"", name, line.as_bytes(), e.id(), b"': "];
            tell("infocmp", &message(&[&start, what].concat(), false, false))
        };
        for (n, (used, line)) in e.uses.iter().zip(lines).enumerate() {
            let other = places.get(used.as_slice());
            let there = other.is_some_and(|all| all.iter().any(|&k| k != i));
            if !there && lookup(used, None).is_err() {
                missing = true;
                complain(*line, &[b"resolution of use=", used, b" failed"])?;
            } else if e.uses[..n].contains(used) {
                complain(*line, &[b"duplicate use=", used])?;
            }
        }
    }
    if missing {
        let text = [b"There are unresolved use entries in ", name, b":"];
        tell("infocmp", &message(&text, false, false))?;
        return Err(reported());
    }
    for e in &mut entries {
        known(e, o);
    }
    Ok(entries)
}

/// Whether two descriptions say the same, whatever their names are.
fn same(a: &Entry, b: &Entry, o: &Options) -> bool {
    let value = |e: &Entry, k: &[u8]| match e.caps.get(k) {
        Some(Value::Text(t)) if o.has(b'p') => Some(Value::Text(unpadded(t))),
        v => v.cloned(),
    };
    let covered = |a: &Entry, b: &Entry| {
        let mut names = a.caps.keys().chain(&a.cancel);
        names.all(|k| value(a, k) == value(b, k) && canceled(a, k) == canceled(b, k))
    };
    covered(a, b) && covered(b, a) && own(a).eq(own(b)) && uses(a) == uses(b)
}

/// The descriptions that one builds on. Their order does not count.
pub(super) fn uses(e: &Entry) -> Vec<&[u8]> {
    let mut all: Vec<_> = e.uses.iter().map(Vec::as_slice).collect();
    all.sort();
    all
}

/// For each description of a file, those of the other with one of its names.
fn matches(all: &[Entry], others: &[Entry]) -> Vec<Vec<usize>> {
    let places = index(others);
    let found = |e: &Entry| {
        let lists = e.aliases().filter_map(|name| places.get(name));
        let mut list: Vec<usize> = lists.flatten().copied().collect();
        list.sort();
        list.dedup();
        list
    };
    all.iter().map(found).collect()
}

pub(super) fn compare(o: &Options, out: &mut dyn Write) -> io::Result<()> {
    let error = |text: &str| message(&[text.as_bytes()], true, false);
    if o.has(b'u') {
        return Err(error("-u compares entries of the database, and -F files"));
    }
    let [first, second] = o.files.as_slice() else {
        return Err(error(if o.files.len() < 2 {
            "-F compares two files of descriptions"
        } else {
            "too many names to compare"
        }));
    };
    if o.has(b'v') {
        tell_form("infocmp", o);
    }
    let files = [first.as_bytes(), second.as_bytes()];
    let entries = [read(first, o)?, read(second, o)?];
    report(files, [&entries[0], &entries[1]], o, out, &mut io::stderr())
}

fn report(
    files: [&[u8]; 2],
    entries: [&[Entry]; 2],
    o: &Options,
    out: &mut dyn Write,
    errors: &mut dyn Write,
) -> io::Result<()> {
    let found = [
        matches(entries[0], entries[1]),
        matches(entries[1], entries[0]),
    ];
    for (i, k) in [(0, 1), (1, 0)] {
        for (e, list) in entries[i]
            .iter()
            .zip(&found[i])
            .filter(|(_, l)| l.len() > 1)
        {
            let start = format!(" in file {} (", i + 1);
            let many = format!(") has {} matches in file {} (", list.len(), k + 1);
            let (start, many) = (start.as_bytes(), many.as_bytes());
            errors.write_all(&[e.id(), start, files[i], many, files[k], b"):\n"].concat())?;
            for &n in list {
                errors.write_all(&[b"\t", entries[k][n].id(), b"\n"].concat())?;
            }
        }
    }
    let mut tell = |parts: &[&[u8]]| out.write_all(&parts.concat());
    for i in [0, 1] {
        let start = format!("In file {} (", i + 1);
        tell(&[start.as_bytes(), files[i], b") only:\n"])?;
        for (e, _) in entries[i]
            .iter()
            .zip(&found[i])
            .filter(|(_, l)| l.is_empty())
        {
            tell(&[b"\t", e.id(), b"\n"])?;
        }
    }
    let pair = |(a, list): (_, &Vec<usize>)| match list[..] {
        [n] => Some((a, &entries[1][n])),
        _ => None,
    };
    let pairs = entries[0].iter().zip(&found[0]).filter_map(pair);
    let (equal, differing): (Vec<_>, Vec<_>) = pairs.partition(|(a, b)| same(a, b, o));
    tell(&[b"The following entries are equivalent:\n"])?;
    for (a, b) in equal {
        tell(&[a.id(), b" = ", b.id(), b"\n"])?;
    }
    tell(&[b"Differing entries:\n"])?;
    for (a, b) in differing {
        out.write_all(&[b"comparing ", a.id(), b" to ", b.id(), b".\n"].concat())?;
        differences(a, &[b], o, true, out)?;
    }
    Ok(())
}

#[test]
fn damaged_descriptions_are_compared() {
    let good = b"one|first, am, cols#80, bel=^G$<5>, is1=\\E[1m\\E[?7h, use=two,\n\
        two|x|second, am@, xt#1,\n\trs1=\\Ec, use=one, use=three,\nthree|x|third:co#8:\n";
    let options = ["-F", "-x", "-p"].map(OsString::from);
    let o = Options::read("infocmp", options.into_iter()).unwrap();
    let whole = scan::read(good, b"b", &o, true).unwrap().entries;
    bu_damage::run(
        "infocmp-source",
        20_000,
        16 << 20,
        &[good.to_vec()],
        |bytes| {
            let Ok(source) = scan::read(bytes, b"a", &o, true) else {
                return;
            };
            let entries = [&source.entries[..], &whole];
            let mut out = Vec::new();
            report([b"a", b"b"], entries, &o, &mut out, &mut io::sink()).unwrap();
            for e in &source.entries {
                explain::explain(e, &mut out).unwrap();
            }
        },
    );
}
