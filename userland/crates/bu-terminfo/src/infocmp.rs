//! What infocmp does with entries of the database: print one, compare two, and
//! describe one by others.
use super::*;
use source::{escape, place, render, Style};
use tools::{message, path, print_compiled, tell_form, Options};

const KINDS: [&str; 3] = ["booleans", "numbers", "strings"];

pub(super) fn describe(o: &Options, out: &mut dyn Write) -> io::Result<()> {
    if o.has(b'F') {
        return sources::compare(o, out);
    }
    let mut names = o.files.clone();
    let source = o.has(b'e') || o.has(b'E');
    let explain = !source && o.has(b'i');
    let compare = !source
        && !explain
        && (b"cdn".iter().any(|f| o.has(*f)) || names.len() > 1 && !o.has(b'u'));
    if names.is_empty() || names.len() == 1 && (compare || o.has(b'u')) {
        // A comparison is with the terminal of the user.
        names.push(
            env::var_os("TERM")
                .ok_or_else(|| message(&[b"environment variable TERM not set"], true, false))?,
        );
    }
    if names.len() == 1 && (compare || o.has(b'u')) {
        names.push(names[0].clone());
    }
    let verbose = o.has(b'v');
    if verbose {
        tell_form("infocmp", o);
    }
    let mut entries = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let dir = o.dirs[i.min(1)].as_deref();
        let (mut e, from) = load(name, dir)?;
        if verbose {
            let place = dir.map_or("database".into(), |_| format!("file {}", from.display()));
            bu_sys::eprintln!("infocmp: reading entry {} from {place}", name.display());
        }
        known(&mut e, o);
        entries.push((e, from));
    }
    let (e, from) = &entries[0];
    if source {
        if o.has(b'e') {
            initializer(e, o, out)?;
        }
        return if o.has(b'E') {
            tables(e, o, out)
        } else {
            Ok(())
        };
    }
    if explain {
        return explain::explain(e, out);
    }
    if compare {
        if entries.len() > 2 && !b"cdn".iter().any(|f| o.has(*f)) {
            return Err(message(&[b"too many names to compare"], true, false));
        }
        if verbose {
            let what = if o.has(b'c') {
                "common capabilities"
            } else {
                "differences"
            };
            bu_sys::eprintln!("infocmp: dumping {what}");
        }
        let others: Vec<_> = names[1..].iter().map(|n| n.as_bytes()).collect();
        let others = others.join(b", ".as_slice());
        out.write_all(&[b"comparing ", names[0].as_bytes(), b" to ", &others, b".\n"].concat())?;
        let others: Vec<_> = entries[1..].iter().map(|(b, _)| b).collect();
        return differences(e, &others, o, false, out);
    }
    // A compiled entry is always whole: it names no other.
    let part = o.has(b'u') && o.dump == 0;
    let relative = part.then(|| by_others(&entries, &names[1..], o));
    if verbose && o.has(b'u') {
        bu_sys::eprintln!("infocmp: dumping use entry");
    } else if verbose {
        bu_sys::eprintln!("infocmp: about to dump {}", names[0].display());
    }
    let e = relative.as_ref().unwrap_or(e);
    let mut text = Vec::new();
    if o.dump != 0 {
        print_compiled(e, o, &mut text)?;
    } else if o.has(b'C') {
        if let Some(n) = termcap::render(e, o, &mut text, true)? {
            let id = e.id().escape_ascii();
            bu_sys::eprintln!("infocmp: {id} entry is {n} bytes long");
        }
    } else {
        render(e, o, &mut text)?;
    }
    if verbose {
        // The comments before the description do not count.
        let lines = text.split_inclusive(|&c| c == b'\n');
        let length: usize = lines
            .skip_while(|l| l.starts_with(b"# "))
            .map(<[u8]>::len)
            .sum();
        bu_sys::eprintln!("infocmp: length {}", length - 1);
    }
    if !o.has(b'q') && !o.has(b'u') {
        out.write_all(b"#\tReconstructed via infocmp from file: ")?;
        path(out, from)?;
        writeln!(out)?;
    }
    out.write_all(&text)
}

/// Keep to the names that a table has, unless -x or -a asks for all, and put
/// the characters for lines in their order.
pub(super) fn known(e: &mut Entry, o: &Options) {
    if !o.extended() {
        e.named.clear();
        e.caps.retain(|k, _| find(k).is_some());
        e.cancel.retain(|k| find(k).is_some());
    }
    if let Some(Value::Text(map)) = e.caps.get_mut(b"acsc".as_slice()) {
        *map = source::sorted_map(map);
    }
}

fn load(name: &OsStr, dir: Option<&Path>) -> io::Result<(Entry, PathBuf)> {
    let unknown = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    lookup(name.as_bytes(), dir)
        .or_else(|e| {
            if dir.is_none() && unknown(&e) {
                Entry::load(name).map(|x| (x, PathBuf::from("built-in")))
            } else {
                Err(e)
            }
        })
        .map_err(|e| {
            if !unknown(&e) {
                return e;
            }
            let start = b"error: no match in terminfo database for terminal type \"";
            message(&[start, name.as_bytes(), b"\""], true, false)
        })
}

/// The entry's capabilities that no table names, by kind and name.
pub(super) fn own(e: &Entry) -> impl Iterator<Item = (usize, &[u8])> {
    let caps = e.caps.iter().map(|(k, v)| (v.kind(), k.as_slice()));
    let named = e
        .named
        .keys()
        .chain(&e.cancel)
        .map(|k| (e.kind_of(k), k.as_slice()));
    let mut all: Vec<_> = caps
        .chain(named)
        .filter(|(_, k)| find(k).is_none())
        .collect();
    all.sort();
    all.dedup();
    all.into_iter()
}
pub(super) fn canceled(e: &Entry, name: &[u8]) -> bool {
    e.cancel.iter().any(|c| c == name)
}

/// The capabilities that the first of the others has with another value (-d), that
/// all have with one value (-c), or that none has (-n). `source` is for
/// descriptions in source form, which tell more: what they build on, and
/// which flags they cancel.
pub(super) fn differences(
    a: &Entry,
    others: &[&Entry],
    o: &Options,
    source: bool,
    out: &mut dyn Write,
) -> io::Result<()> {
    let b = others[0];
    let brief = o.has(b'q');
    let long = o.has(b'L') || o.has(b'C');
    let order = if source {
        b'i'
    } else if o.has(b'C') {
        o.sort.unwrap_or(b'c')
    } else {
        o.order()
    };
    let quoted = |t: &[u8]| {
        let t = if o.has(b'g') || o.has(b'G') {
            source::constants(t, o.has(b'g'))
        } else {
            t.to_vec()
        };
        if !long {
            return escape(&t, Style::Terminfo);
        }
        // With the long names a backslash stands for itself.
        let parts = t.split(|&c| c == b'\\').map(|t| escape(t, Style::Long));
        parts.collect::<Vec<_>>().join(&b'\\')
    };
    for (kind, title) in KINDS.iter().enumerate() {
        if !brief {
            writeln!(out, "    comparing {title}.")?;
        }
        // Three of termcap's own names show without -x where the names or
        // their order are not terminfo's, and the others do not.
        let shown = |k: &&Name| {
            k.kind == kind
                && match k.short {
                    b"OTbs" | b"OTug" | b"OTi2" => o.extended() || source || long || order == b'l',
                    b"meml" | b"memu" => o.extended(),
                    n => o.extended() || !n.starts_with(b"OT") && n != b"box1",
                }
        };
        let mut keys: Vec<(_, &[u8], &[u8])> = Vec::new();
        for k in catalog().iter().filter(shown) {
            let name = match () {
                () if source => k.short,
                () if o.has(b'C') => k.termcap(),
                () if o.has(b'L') => k.long,
                () => k.short,
            };
            keys.push((place(order, k.short, Some(k)), k.short, name));
        }
        if o.extended() {
            let theirs = others.iter().flat_map(|e| own(e));
            for (_, k) in own(a).chain(theirs).filter(|(n, _)| *n == kind) {
                keys.push((place(order, k, None), k, k));
            }
        }
        keys.sort();
        keys.dedup();
        for (_, key, name) in keys {
            let x = a.caps.get(key);
            let same = |e: &Entry| match (x, e.caps.get(key)) {
                (Some(Value::Text(x)), Some(Value::Text(y))) if o.has(b'p') => {
                    unpadded(x) == unpadded(y)
                }
                (x, y) => x == y,
            };
            // What a terminal cancels is something else than what it does not name,
            // where the output can tell them apart.
            let alike = |e: &Entry| same(e) && canceled(a, key) == canceled(e, key);
            let absent = |e: &Entry| !e.caps.contains_key(key) && !canceled(e, key);
            let value = |e: &Entry| match e.caps.get(key) {
                Some(Value::Flag) => b"T".to_vec(),
                Some(Value::Number(n)) => n.to_string().into_bytes(),
                Some(Value::Text(t)) => [b"'", quoted(t).as_slice(), b"'"].concat(),
                None if source && kind == 0 && canceled(e, key) => b"?".to_vec(),
                None if kind == 0 => b"F".to_vec(),
                None if brief && canceled(e, key) => b"@".to_vec(),
                None if brief => b"-".to_vec(),
                None => b"NULL".to_vec(),
            };
            let exact = brief || source && kind == 0;
            let equal = if exact { alike(b) } else { same(b) };
            let line = if o.has(b'c') {
                if !others.iter().all(|e| alike(e)) || absent(a) && kind > 0 {
                    continue;
                }
                let empty = x.is_none() && kind == 2;
                let shown = if empty { b"''".to_vec() } else { value(a) };
                [name, b"= ", &shown].concat()
            } else if o.has(b'n') {
                if kind == 0 || !absent(a) || !others.iter().all(|e| absent(e)) {
                    continue;
                }
                [b"!", name].concat()
            } else if equal {
                continue;
            } else {
                let between: &[u8] = if kind == 0 && !brief { b":" } else { b", " };
                [name, b": ", &value(a), between, &value(b)].concat()
            };
            out.write_all(&[b"\t", line.as_slice(), b".\n"].concat())?;
        }
        if kind != 2 {
            continue;
        }
        // Compiled descriptions build on no other.
        let used = [a, b].map(sources::uses);
        let names = |i: usize| match &used[i][..] {
            [] => b"NULL".to_vec(),
            names => names.join(&b' '),
        };
        let line = match used[0] == used[1] {
            true if o.has(b'n') && used[0].is_empty() => b"!use".to_vec(),
            true if o.has(b'c') && !used[0].is_empty() => [b"use: ", &names(0)[..]].concat(),
            false if !o.has(b'n') && !o.has(b'c') => {
                [b"use: ", &names(0)[..], b", ", &names(1)].concat()
            }
            _ => continue,
        };
        out.write_all(&[b"\t", line.as_slice(), b".\n"].concat())?;
    }
    Ok(())
}

/// The first entry as what it adds to the others, or takes from them (-u).
fn by_others(entries: &[(Entry, PathBuf)], names: &[OsString], o: &Options) -> Entry {
    let (first, others) = (&entries[0].0, &entries[1..]);
    let mut e = Entry {
        names: first.names.clone(),
        uses: names.iter().map(|n| n.as_bytes().to_vec()).collect(),
        cancel: first.cancel.clone(),
        named: first.named.clone(),
        ..Entry::default()
    };
    let has = |k: &str| first.text(k).is_some();
    // What use= brings in: the first value, unless one before it cancels the
    // name. A flag comes in all the same.
    let given = |name: &[u8]| {
        let mut before = others.iter().take_while(|(o, _)| !canceled(o, name));
        let first = before.find_map(|(o, _)| o.caps.get(name));
        first.or_else(|| {
            let mut values = others.iter().filter_map(|(o, _)| o.caps.get(name));
            values.find(|v| **v == Value::Flag)
        })
    };
    for (name, v) in &first.caps {
        // A termcap description says again what resets the terminal.
        let reset = o.has(b'C') && name == b"rs2" && !has("rs1") && !has("rs3");
        let same = match (given(name), v) {
            _ if reset => false,
            (Some(Value::Text(x)), Value::Text(y)) if o.has(b'p') => unpadded(x) == unpadded(y),
            (x, y) => x == Some(y),
        };
        if same {
            e.named.insert(name.clone(), v.kind());
        } else {
            e.caps.insert(name.clone(), v.clone());
        }
    }
    for (name, v) in others.iter().flat_map(|(o, _)| &o.caps) {
        // The reference also cancels a number that is canceled already.
        let brought = v.kind() == 1 || given(name).is_some();
        if brought && !first.caps.contains_key(name) && !e.cancel.contains(name) {
            e.cancel.push(name.clone());
            e.named.insert(name.clone(), v.kind());
        }
    }
    e
}

/// The name of a terminal as the start of a name in C, which is no digit.
fn identifier(e: &Entry) -> String {
    let part = |&c: &u8| {
        if c.is_ascii_alphanumeric() {
            c as char
        } else {
            '_'
        }
    };
    let digit = e.id().first().is_some_and(u8::is_ascii_digit);
    let start = if digit { "_" } else { "" };
    start.chars().chain(e.id().iter().map(part)).collect()
}

/// The capabilities of a kind as the compiled form numbers them: those of the
/// table, and with -x the entry's own after them.
fn numbered<'a>(e: &'a Entry, o: &Options, kind: usize) -> Vec<&'a [u8]> {
    let mut table: Vec<_> = catalog().iter().filter(|k| k.kind == kind).collect();
    table.sort_by_key(|k| k.index);
    let mut names: Vec<_> = table.iter().map(|k| k.short).collect();
    if o.has(b'x') {
        names.extend(own(e).filter(|(n, _)| *n == kind).map(|(_, k)| k));
    }
    names
}

/// The entry as the initializer of a structure in C (-e), of the tables of -E.
fn initializer(e: &Entry, o: &Options, out: &mut dyn Write) -> io::Result<()> {
    let name = identifier(e);
    let all = [0, 1, 2].map(|kind| numbered(e, o, kind).len());
    let extra = [0, 1, 2].map(|kind| {
        let own = own(e).filter(|(n, _)| *n == kind).count();
        if o.has(b'x') {
            own
        } else {
            0
        }
    });
    writeln!(out, "\t{{\n\t\t{name}_alias_data,")?;
    writeln!(out, "\t\t(char *)0,\t/* pointer to string table */")?;
    for table in ["bool", "number", "string"] {
        writeln!(out, "\t\t{name}_{table}_data,")?;
    }
    writeln!(out, "#if NCURSES_XNAMES")?;
    writeln!(
        out,
        "\t\t(char *)0,\t/* pointer to extended string table */"
    )?;
    let names = if extra == [0; 3] {
        "(char **)0".into()
    } else {
        format!("{name}_string_ext_data")
    };
    writeln!(out, "\t\t{names},\t/* ...corresponding names */")?;
    for (what, counts) in [("total", all), ("extensions to", extra)] {
        for (kind, n) in ["Booleans", "Numbers", "Strings"].iter().zip(counts) {
            writeln!(out, "\t\t{n},\t\t/* count {what} {kind} */")?;
        }
    }
    writeln!(out, "#endif /* NCURSES_XNAMES */\n\t}}")
}

/// The capabilities as tables in C (-E).
fn tables(e: &Entry, o: &Options, out: &mut dyn Write) -> io::Result<()> {
    let id = identifier(e);
    let text = |t: &[u8]| -> String {
        let one = |&c: &u8| match c {
            b' '..=b'~' if !b"\"\\".contains(&c) => char::from(c).to_string(),
            _ => format!("\\{c:03o}"),
        };
        t.iter().map(one).collect()
    };
    writeln!(
        out,
        "\nstatic char {id}_alias_data[] = \"{}\";\n",
        text(&e.names)
    )?;
    let kinds = [0, 1, 2].map(|kind| numbered(e, o, kind));
    let shown = |name: &[u8]| String::from_utf8_lossy(name).into_owned();
    for name in &kinds[2] {
        if let Some(Value::Text(t)) = e.caps.get(*name) {
            let variable = format!("{id}_s_{}", shown(name));
            writeln!(out, "static char {variable:20}[] = \"{}\";", text(t))?;
        }
    }
    // A short holds no more than 32767, and a compiler would cut a larger number.
    let wide = |name: &&[u8]| matches!(e.caps.get(*name), Some(Value::Number(n)) if *n > 32767);
    let number = if kinds[1].iter().any(wide) {
        "int"
    } else {
        "short"
    };
    let types = [("char", "bool"), (number, "number"), ("char *", "string")];
    for ((kind, names), (c_type, table)) in kinds.iter().enumerate().zip(types) {
        let start = if kind == 0 { "\n" } else { "" };
        writeln!(out, "{start}static {c_type} {id}_{table}_data[] = {{")?;
        for (i, name) in names.iter().enumerate() {
            let value = match e.caps.get(*name) {
                Some(Value::Flag) => "TRUE".into(),
                Some(Value::Number(n)) => n.to_string(),
                Some(Value::Text(_)) => format!("{id}_s_{}", shown(name)),
                None if kind == 0 => "FALSE".into(),
                None => {
                    let what = if canceled(e, name) {
                        "CANCELLED"
                    } else {
                        "ABSENT"
                    };
                    format!("{what}_{}", ["", "NUMERIC", "STRING"][kind])
                }
            };
            writeln!(out, "\t/* {i:3}: {:8} */\t{value},", shown(name))?;
        }
        writeln!(out, "}};")?;
    }
    if o.has(b'x') && own(e).next().is_some() {
        writeln!(out, "static char * {id}_string_ext_data[] = {{")?;
        for (kind, what) in ["bool", "num", "str"].iter().enumerate() {
            for (i, name) in kinds[kind].iter().enumerate() {
                if find(name).is_none() {
                    writeln!(out, "\t/* {i:3}: {what} */\t\"{}\",", text(name))?;
                }
            }
        }
        writeln!(out, "}};")?;
    }
    Ok(())
}

/// Where the reference leaves out what a compiler needs: a number that one
/// terminal cancels and the next one has, and a type that holds a large one.
#[test]
fn no_number_is_lost() {
    let entry = |names: &str, pairs: Option<i32>| {
        let name = b"pairs".to_vec();
        let mut e = Entry {
            names: names.into(),
            ..Entry::default()
        };
        match pairs {
            Some(n) => drop(e.caps.insert(name, Value::Number(n))),
            None => e.cancel.push(name),
        }
        (e, PathBuf::new())
    };
    let o = Options::read("infocmp", std::iter::empty()).unwrap();
    let all = [
        entry("3b1|A", Some(70000)),
        entry("one|B", None),
        entry("two|C", Some(70000)),
    ];
    let names = ["one".into(), "two".into()];
    assert_eq!(by_others(&all, &names, &o).caps, all[0].0.caps);
    let numbers = |n| {
        let mut out = Vec::new();
        tables(&entry("3b1|A", Some(n)).0, &o, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let line = text.lines().find(|l| l.contains("_number_data"));
        line.unwrap().to_owned()
    };
    assert_eq!(numbers(70000), "static int _3b1_number_data[] = {");
    assert_eq!(numbers(32767), "static short _3b1_number_data[] = {");
}
