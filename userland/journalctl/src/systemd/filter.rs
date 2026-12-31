//! Which messages are asked for.
use super::{fail, failed, Did, Options};
use crate::safe;
use bu_sdjournal::{hex, id, unit, user_unit, Id, Journal, Match, UNIT_FIELDS, USER_UNIT_FIELDS};
use std::{
    fs,
    io::Read,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};

fn is_glob(word: &str) -> bool {
    word.contains(['*', '?', '['])
}
fn matches(pattern: &str, name: &[u8]) -> bool {
    bu_glob::Pattern::plain(pattern.as_bytes(), bu_glob::Charset::Utf8).matches(name)
}

/// The files that a pattern finds, or the one that it names.
pub fn paths(pattern: &str) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in Path::new(pattern).components() {
        let name = part.as_os_str().to_string_lossy();
        if !matches!(part, Component::Normal(_)) || !is_glob(&name) {
            found.iter_mut().for_each(|path| path.push(part));
            continue;
        }
        let mut next = Vec::new();
        for folder in &found {
            let read = if folder.as_os_str().is_empty() {
                Path::new(".")
            } else {
                folder
            };
            for entry in fs::read_dir(read).into_iter().flatten().flatten() {
                let file = entry.file_name();
                let hidden = file.as_encoded_bytes().starts_with(b".") && !name.starts_with('.');
                if !hidden && matches(&name, file.as_encoded_bytes()) {
                    next.push(folder.join(file));
                }
            }
        }
        next.sort();
        found = next;
    }
    found.retain(|path| fs::symlink_metadata(path).is_ok());
    found
}

/// The word that a person says for a unit, as its whole name.
fn named(o: &Options, word: &str) -> String {
    let meant = bu_unit::meant(word, "service");
    if let Some(escaped) = meant.escaped.filter(|_| !o.quiet) {
        let word = safe(word);
        bu_sys::eprintln!("Invalid unit name \"{word}\" escaped as \"{escaped}\".");
    }
    meant.name
}

/// The units of -u, or of --user-unit, by their names and patterns.
fn units(
    o: &Options,
    journal: &mut Journal,
    words: &[String],
    fields: &[&str],
) -> Did<Vec<String>> {
    let mut names = Vec::new();
    for word in words {
        if word.is_empty() {
            return fail("Failed to add filter for units: Invalid argument");
        }
        if !is_glob(word) {
            names.push(named(o, word));
            continue;
        }
        let typed = word.rsplit_once('.').is_some_and(|(_, kind)| {
            is_glob(kind) || bu_unit::Name::new(&format!("a.{kind}")).is_some()
        });
        let pattern = if typed || word.ends_with('*') {
            word.clone()
        } else {
            format!("{word}.service")
        };
        for field in fields {
            for value in journal.values(field.as_bytes()) {
                if matches(&pattern, &value) {
                    names.extend(String::from_utf8(value));
                }
            }
        }
    }
    names.sort();
    names.dedup();
    if names.is_empty() && !words.is_empty() {
        return fail("Failed to add filter for units: No data available");
    }
    Ok(names)
}

fn me() -> u32 {
    bu_sys::user_ids().0
}

/// The names of all units that are asked for, the system's and the user's.
fn all_units(o: &Options, journal: &mut Journal) -> Did<(Vec<String>, Vec<String>)> {
    // With --user, the units are those of the user's manager.
    let (system, own) = match o.user {
        true => (Vec::new(), [&o.units[..], &o.user_units].concat()),
        false => (o.units.clone(), o.user_units.clone()),
    };
    Ok((
        units(o, journal, &system, &UNIT_FIELDS)?,
        units(o, journal, &own, &USER_UNIT_FIELDS)?,
    ))
}

/// The starts of the system that the journal knows, with the oldest first.
pub fn boots(journal: &mut Journal) -> Vec<super::lists::Span> {
    let spans = journal.spans(b"_BOOT_ID", &Match::every());
    let mut boots: Vec<super::lists::Span> = Vec::new();
    for (value, first, last) in spans {
        if let Some(id) = std::str::from_utf8(&value).ok().and_then(id) {
            boots.push((id, first.real, last.real));
        }
    }
    boots
}

/// Which of a list a word like `-1`, `2`, or `ID-1` means: 0 is the last one, and 1 the first.
fn pick<'a>(list: &'a [super::lists::Span], word: &str) -> Option<&'a super::lists::Span> {
    let place = |from: usize, offset: i64| {
        let at = i64::try_from(from).ok()?.checked_add(offset)?;
        list.get(usize::try_from(at).ok()?)
    };
    let (name, offset) = split(word)?;
    match name {
        Some(id) => place(list.iter().position(|(known, ..)| *known == id)?, offset),
        None if offset > 0 => place(0, offset - 1),
        None => place(list.len().checked_sub(1)?, offset),
    }
}

/// An identifier, and how far from it.
fn split(word: &str) -> Option<(Option<Id>, i64)> {
    if let Some(id) = id(word) {
        return Some((Some(id), 0));
    }
    if let Ok(offset) = word.parse() {
        return Some((None, offset));
    }
    let at = word.rfind(['+', '-'])?;
    Some((Some(id(&word[..at])?), word[at..].parse().ok()?))
}

/// The word as it is said to be missing.
fn missing(word: &str) -> String {
    match split(word) {
        Some((Some(id), offset)) => format!("{}{offset:+}", hex(&id)),
        Some((None, offset)) => format!("{offset:+}"),
        None => safe(word),
    }
}

/// The start of the system that -b means. None is all of them.
pub fn boot(o: &Options, journal: &mut Journal) -> Did<Option<Id>> {
    let Some(word) = o.boot.as_deref().or(o.kernel.then_some("")) else {
        return Ok(None);
    };
    if word.is_empty() && o.here() {
        // The one that runs, also when it has no messages yet.
        let now = fs::read_to_string("/proc/sys/kernel/random/boot_id");
        if let Some(id) = now.ok().and_then(|text| id(text.trim())) {
            return Ok(Some(id));
        }
    }
    let word = if word.is_empty() { "0" } else { word };
    if id(word) == Some([0; 16]) {
        return Ok(None);
    }
    let boots = boots(journal);
    match pick(&boots, word) {
        Some((id, ..)) => Ok(Some(*id)),
        None => {
            let word = missing(word);
            fail(format!(
                "No journal boot entry found for the specified boot ({word})."
            ))
        }
    }
}

/// The runs of the one unit that is asked for, with the oldest first.
pub fn runs(o: &Options, journal: &mut Journal, option: &str) -> Did<Vec<super::lists::Span>> {
    let words = [&o.units[..], &o.user_units].concat();
    if words.is_empty() {
        return fail(format!("Using {option} requires a unit. Please specify a unit name with -u/--unit=/--user-unit=."));
    }
    if words.len() > 1 {
        let option = option.split(' ').next().unwrap_or(option);
        return fail(format!(
            "Using {option} with multiple units is not supported."
        ));
    }
    let is = Match::is;
    let own = o.user || o.units.is_empty();
    let name = named(o, &words[0]);
    let user = me().to_string();
    let boot = boot(o, journal)?.map(|id| is("_BOOT_ID", &hex(&id)));
    let sources = if own {
        [
            (
                "_SYSTEMD_INVOCATION_ID",
                vec![is("_SYSTEMD_USER_UNIT", &name), is("_UID", &user)],
            ),
            (
                "USER_INVOCATION_ID",
                vec![is("USER_UNIT", &name), is("_UID", &user)],
            ),
            (
                "OBJECT_SYSTEMD_INVOCATION_ID",
                vec![is("OBJECT_SYSTEMD_USER_UNIT", &name), is("_UID", "0")],
            ),
        ]
    } else {
        [
            ("_SYSTEMD_INVOCATION_ID", vec![is("_SYSTEMD_UNIT", &name)]),
            ("INVOCATION_ID", vec![is("UNIT", &name), is("_PID", "1")]),
            (
                "OBJECT_SYSTEMD_INVOCATION_ID",
                vec![is("OBJECT_SYSTEMD_UNIT", &name), is("_UID", "0")],
            ),
        ]
    };
    let mut runs: Vec<super::lists::Span> = Vec::new();
    for (field, mut wants) in sources {
        wants.extend(boot.clone());
        for (value, first, last) in journal.spans(field.as_bytes(), &Match::All(wants)) {
            let Some(id) = std::str::from_utf8(&value).ok().and_then(id) else {
                continue;
            };
            match runs.iter_mut().find(|(known, ..)| *known == id) {
                Some((_, start, end)) => {
                    *start = first.real.min(*start);
                    *end = last.real.max(*end);
                }
                None => runs.push((id, first.real, last.real)),
            }
        }
    }
    runs.sort_by_key(|&(_, first, _)| first);
    if runs.is_empty() && option.starts_with("--list") {
        if o.quiet {
            return Err(super::Wrong::Said(1));
        }
        return fail(format!("No invocation ID for {name} found."));
    }
    Ok(runs)
}

/// The run of a unit that -I means.
fn run(o: &Options, journal: &mut Journal, word: &str) -> Did<Match> {
    let word = if word.is_empty() { "0" } else { word };
    let fields = [
        "_SYSTEMD_INVOCATION_ID",
        "OBJECT_SYSTEMD_INVOCATION_ID",
        "INVOCATION_ID",
        "USER_INVOCATION_ID",
    ];
    let found = match split(word) {
        Some((Some(id), 0)) => {
            let text = hex(&id);
            let known = fields.iter().any(|field| {
                let values = journal.values(field.as_bytes());
                values.iter().any(|value| *value == text.as_bytes())
            });
            known.then_some(id)
        }
        _ => {
            let runs = runs(o, journal, "-I/--invocation= with an offset")?;
            pick(&runs, word).map(|(id, ..)| *id)
        }
    };
    let Some(id) = found else {
        let word = missing(word);
        return fail(format!(
            "No journal entry found for the invocation ({word})."
        ));
    };
    let id = hex(&id);
    Ok(Match::Any(
        fields.iter().map(|field| Match::is(field, &id)).collect(),
    ))
}

/// What the path of a program or a device stands for.
fn path(word: &str) -> Did<Vec<(String, String)>> {
    let whole = match fs::canonicalize(word) {
        Ok(whole) => whole,
        Err(e) => {
            let word = safe(word);
            return failed(&format!("Couldn't canonicalize path '{word}'"), &e);
        }
    };
    let text = whole.to_string_lossy().into_owned();
    let data = match fs::metadata(&whole) {
        Ok(data) => data,
        Err(e) => return failed(&format!("Couldn't stat path '{}'", safe(&text)), &e),
    };
    let kind = data.file_type();
    if kind.is_file() && data.permissions().mode() & 0o111 != 0 {
        let mut start = [0; 2];
        let script = fs::File::open(&whole)
            .and_then(|mut file| file.read_exact(&mut start))
            .is_ok_and(|()| start == *b"#!");
        if !script {
            return Ok(vec![("_EXE".into(), text)]);
        }
        // The kernel keeps 15 bytes of a program's name.
        let name = whole.file_name().unwrap_or_default().to_string_lossy();
        let name = name
            .char_indices()
            .take_while(|(at, c)| at + c.len_utf8() <= 15);
        let name = name.map(|(_, c)| c).collect();
        return Ok(vec![("_COMM".into(), name)]);
    }
    if kind.is_block_device() || kind.is_char_device() {
        return Ok(device(data.rdev(), kind.is_block_device()));
    }
    let text = safe(&text);
    fail(format!(
        "File is neither a device node nor executable: {text}"
    ))
}

/// A device and those that it is on, as the kernel names them in its messages.
fn device(number: u64, block: bool) -> Vec<(String, String)> {
    // The two parts are split in the number of a device.
    let major = number >> 8 & 0xfff | number >> 32 & 0xffff_f000;
    let minor = number & 0xff | number >> 12 & 0xffff_ff00;
    let letter = if block { 'b' } else { 'c' };
    let kind = if block { "block" } else { "char" };
    let field = |value: String| ("_KERNEL_DEVICE".to_owned(), value);
    let mut found = vec![field(format!("{letter}{major}:{minor}"))];
    let start = fs::canonicalize(format!("/sys/dev/{kind}/{major}:{minor}"));
    let start = start.unwrap_or_default();
    for folder in start.ancestors().skip(1) {
        let Ok(subsystem) = fs::read_link(folder.join("subsystem")) else {
            continue;
        };
        let subsystem = subsystem.file_name().unwrap_or_default().to_string_lossy();
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        found.push(field(match fs::read_to_string(folder.join("dev")) {
            Ok(dev) if subsystem == "block" => format!("b{}", dev.trim()),
            Ok(dev) => format!("c{}", dev.trim()),
            Err(_) => format!("+{subsystem}:{name}"),
        }));
    }
    found
}

/// The matches of the command line. Those of one field are alternatives, and + begins others.
fn words(words: &[String]) -> Did<Option<Match>> {
    if words.is_empty() {
        return Ok(None);
    }
    let mut groups: Vec<Vec<(String, String)>> = vec![Vec::new()];
    for word in words {
        let last = groups.last_mut().expect("there is always one");
        if word == "+" {
            if last.is_empty() {
                return fail("\"+\" can only be used between terms.");
            }
            groups.push(Vec::new());
        } else if word.starts_with('/') {
            last.extend(path(word)?);
        } else {
            let good = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
            let found = word
                .split_once('=')
                .filter(|(name, _)| !name.is_empty() && name.len() <= 64 && name.bytes().all(good));
            let Some((name, value)) = found else {
                let word = safe(word);
                return fail(format!("Failed to add match '{word}': Invalid argument"));
            };
            last.push((name.into(), value.into()));
        }
    }
    if groups.last().is_some_and(Vec::is_empty) {
        return fail("\"+\" can only be used between terms.");
    }
    let group = |fields: &Vec<(String, String)>| {
        let mut names: Vec<_> = fields.iter().map(|(name, _)| name).collect();
        names.sort();
        names.dedup();
        let any = |name| {
            let own = fields.iter().filter(|(known, _)| known == name);
            Match::Any(own.map(|(name, value)| Match::is(name, value)).collect())
        };
        Match::All(names.into_iter().map(any).collect())
    };
    Ok(Some(Match::Any(groups.iter().map(group).collect())))
}

/// All that the messages must have.
pub fn wants(o: &Options, journal: &mut Journal) -> Did<Match> {
    let is = Match::is;
    let mut all = Vec::new();
    if let Some(id) = boot(o, journal)? {
        all.push(is("_BOOT_ID", &hex(&id)));
    }
    if o.kernel {
        all.push(is("_TRANSPORT", "kernel"));
    }
    let (system, own) = all_units(o, journal)?;
    if !system.is_empty() || !own.is_empty() {
        let system = system.iter().map(|name| unit(name));
        let own = own.iter().map(|name| user_unit(name, me()));
        all.push(Match::Any(system.chain(own).collect()));
    }
    if let Some(word) = &o.run {
        all.push(run(o, journal, word)?);
    }
    if !o.tags.is_empty() {
        let tags = o.tags.iter().map(|tag| is("SYSLOG_IDENTIFIER", tag));
        all.push(Match::Any(tags.collect()));
    }
    if let Some((from, to)) = o.levels.filter(|&levels| levels != (0, 7)) {
        let levels = (from..=to).map(|level| is("PRIORITY", &level.to_string()));
        all.push(Match::Any(levels.collect()));
    }
    if !o.facilities.is_empty() {
        let facilities = o.facilities.iter();
        let facilities = facilities.map(|facility| is("SYSLOG_FACILITY", &facility.to_string()));
        all.push(Match::Any(facilities.collect()));
    }
    all.extend(words(&o.words)?);
    Ok(Match::All(all))
}

#[test]
fn words_make_groups() {
    let all = |text: &str| words(&text.split(' ').map(str::to_owned).collect::<Vec<_>>());
    let found = all("A=1 A=2 B=3 + C=4").ok().flatten().unwrap();
    let field =
        |text: &str| std::rc::Rc::new(bu_sdjournal::Field::new(text.as_bytes().to_vec()).unwrap());
    for (fields, good) in [
        ("A=1 B=3", true),
        ("A=2 B=3", true),
        ("A=2", false),
        ("B=3", false),
        ("C=4", true),
        ("C=5", false),
    ] {
        let fields: Vec<_> = fields.split(' ').map(field).collect();
        assert_eq!(found.takes(&fields), good, "{fields:?}");
    }
    for text in ["a=b", "=x", "A", "+", "A=1 +", "A=1 + + B=1"] {
        assert!(all(text).is_err(), "{text}");
    }
}

#[test]
fn an_offset_counts_from_one_end() {
    let list = [([1; 16], 1, 2), ([2; 16], 3, 4), ([3; 16], 5, 6)];
    let two = hex(&[2; 16]);
    for (word, found) in [
        ("0", Some(3)),
        ("-0", Some(3)),
        ("-1", Some(2)),
        ("1", Some(1)),
        ("+2", Some(2)),
        ("4", None),
        ("-3", None),
        (two.as_str(), Some(2)),
        (&format!("{two}-1"), Some(1)),
        (&format!("{two}+1"), Some(3)),
        (&format!("{two}+9223372036854775807"), None),
        ("-9223372036854775808", None),
    ] {
        assert_eq!(pick(&list, word).map(|(id, ..)| id[0]), found, "{word}");
    }
}
