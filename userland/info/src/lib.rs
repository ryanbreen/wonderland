//! info(1): read documentation in the Info format. `manual` reads the format,
//! `library` finds manuals and nodes, and `reader` shows them on a terminal.
//! This file has the command line, and the output for a file or a pipe.
#![forbid(unsafe_code)]
mod keys;
mod library;
mod manual;
mod pages;
mod reader;
mod settings;
mod view;

use bu_opt::{Arg, Spec};
use library::{matching, split, Library, Place, Source};
use manual::Manual;
use reader::Habits;
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
};

const HELP: &str = "Usage: info [OPTION]... [WORD]...
Read manuals in the Info format. The first WORD is a manual, as the menu in
the \"dir\" file names it. Each other WORD is an entry in the menu of the node
before it. Without WORD, show the menu of manuals. When standard output is not
a terminal, print the nodes and the nodes in their menus. On a terminal, a WORD
that is no manual shows its manual pages, as man prints them.

Choosing a manual and a node:
  -f, --file=MANUAL        read MANUAL, a name or a file, and not the menu
  -n, --node=NODE          go to NODE; more than one can be printed
  -O, --show-options, --usage  go to the node on how to run the program
      --index-search=TEXT  on a terminal, go to the index entry for TEXT
  -a, --all                use every manual with the name
  -d, --directory=DIR      look in DIR before the directories in INFOPATH
Output:
  -o, --output=FILE        write the nodes to FILE, or - for standard output
      --subnodes           with -o, also write the nodes in their menus
  -w, --where, --location  print the names of the manuals' files
  -k, --apropos=TEXT       print the entries that have TEXT in every index
Other:
      --vi-keys            use keys like those of vi and less
  -v, --variable=NAME=VALUE  give a variable of the reader a value
      --init-file=FILE     read keys and variables from FILE, not ~/.infokey
      --strict-node-location  accepted; pointers are always used as they are
  -h, --help               show this help
      --version            show the version
Type H in the reader for a list of its keys.";

const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("apropos", Some('k'), Arg::Required),
    Spec::new("directory", Some('d'), Arg::Required),
    Spec::new("file", Some('f'), Arg::Required),
    Spec::new("index-search", None, Arg::Required),
    Spec::new("node", Some('n'), Arg::Required),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("subnodes", None, Arg::Flag),
    Spec::new("show-options", Some('O'), Arg::Flag),
    Spec::new("usage", None, Arg::Flag),
    Spec::new("where", Some('w'), Arg::Flag),
    Spec::new("location", None, Arg::Flag),
    Spec::new("vi-keys", None, Arg::Flag),
    Spec::new("variable", Some('v'), Arg::Required),
    Spec::new("init-file", None, Arg::Required),
    Spec::new("strict-node-location", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

fn say(message: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "info: {message}");
}

#[derive(Default)]
struct Settings<'a> {
    all: bool,
    file: Option<&'a OsStr>,
    index: Option<String>,
    nodes: Vec<String>,
    output: Option<&'a OsStr>,
    subnodes: bool,
    usage: bool,
    paths: bool,
    /// Whether a reader shows the nodes. Only it has the manual pages.
    reads: bool,
}

/// Where to start reading, and what went wrong on the way there.
#[derive(Default)]
struct Start {
    places: Vec<Place>,
    error: Option<String>,
    status: u8,
    /// What the reader has yet to look up in the index of the one place.
    index: Option<String>,
}

fn word(value: &OsStr) -> String {
    value.to_string_lossy().into_owned()
}

fn no_item(word: &str, at: &str) -> String {
    format!("No menu item '{word}' in node '{at}'")
}

fn no_node(name: &str) -> String {
    format!("Cannot find node '{name}'")
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(message) => {
            say(message.to_string_lossy());
            let _ = writeln!(io::stderr(), "Try 'info --help' for more information.");
            return ExitCode::FAILURE;
        }
    };
    let mut settings = Settings::default();
    let mut directories = Vec::new();
    let mut apropos = None;
    let mut habits = Habits::default();
    let mut variables = Vec::new();
    let mut init = None;
    for given in &parsed.options {
        let value = given.value.unwrap_or_default();
        match given.name {
            "help" => return finish(bu_diag::stdout(|out| writeln!(out, "{HELP}")), 0),
            "version" => {
                return finish(bu_diag::print_version("info", env!("CARGO_PKG_VERSION")), 0)
            }
            "all" => settings.all = true,
            "apropos" => apropos = Some(word(value)),
            "directory" => directories.push(value),
            "file" => settings.file = Some(value),
            "index-search" => settings.index = Some(word(value)),
            "node" => settings.nodes.push(word(value)),
            "output" => settings.output = Some(value),
            "subnodes" => settings.subnodes = true,
            "show-options" | "usage" => settings.usage = true,
            "where" | "location" => settings.paths = true,
            "vi-keys" => habits.vi = true,
            "variable" => variables.push(word(value)),
            "init-file" => init = Some(value),
            _ => {}
        }
    }
    let words: Vec<String> = parsed.operands.iter().map(|w| word(w)).collect();
    customize(&mut habits, init);
    // The options count more than the file.
    for variable in variables {
        if let Err(why) = habits.settings.assign(&variable) {
            say(why);
            if settings::Settings::is_needed(&variable) {
                return ExitCode::FAILURE;
            }
        }
    }
    let variable = std::env::var_os("INFOPATH");
    let library = if habits.settings.on("infopath-no-defaults") {
        Library::with(&directories, variable.as_deref(), &[])
    } else {
        Library::new(&directories, variable.as_deref())
    };
    // The first node counts, too.
    library.by_path.set(habits.settings.by_path());
    if let Some(text) = apropos {
        return search_indices(&library, &text);
    }
    let reads = settings.output.is_none() && bu_sys::isatty_fd(1);
    settings.reads = reads;
    if !reads {
        // The reference looks the text up only for its reader.
        settings.index = None;
    }
    if settings.usage && words.is_empty() && settings.file.is_none() {
        say("No program name given");
        return ExitCode::FAILURE;
    }
    if settings.paths {
        return finish(paths(&library, &settings, &words), 0);
    }

    let start = begin(&library, &settings, &words);
    if reads {
        if start.places.is_empty() {
            say(start.error.as_deref().unwrap_or_default());
            return ExitCode::from(start.status);
        }
        let index = start.index.as_deref();
        let all = settings.all;
        return reader::run(&library, start.places, start.error, habits, index, all);
    }
    print(&library, &settings, start)
}

/// The most that a file of keys can have. Any file can be named.
const MOST_KEYS: u64 = 1 << 20;

/// Read the keys and variables of the user: from the file that was named, or else from the one
/// in the home directory, if it is there.
fn customize(habits: &mut Habits, named: Option<&OsStr>) {
    let usual = || std::env::var_os("HOME").map(|home| Path::new(&home).join(".infokey"));
    let Some(path) = named.map(PathBuf::from).or_else(usual) else {
        return;
    };
    let mut text = Vec::new();
    let read = File::open(&path).and_then(|file| file.take(MOST_KEYS).read_to_end(&mut text));
    if read.is_err() {
        if named.is_some() {
            say(format_args!("could not open init file {}", path.display()));
        }
        return;
    }
    for wrong in settings::read(&text, &mut habits.keys, &mut habits.settings) {
        say(format_args!("\"{}\", {wrong}", path.display()));
    }
}

fn finish(result: io::Result<()>, status: u8) -> ExitCode {
    match result {
        Ok(()) => ExitCode::from(status),
        Err(e) => {
            say(e);
            ExitCode::FAILURE
        }
    }
}

/// Find the manual, or with --all each of them, and then the nodes in it that
/// the options and words name.
fn begin(library: &Library, settings: &Settings, words: &[String]) -> Start {
    let failed = |error: String, status: u8| Start {
        places: Vec::new(),
        error: Some(error),
        status,
        index: None,
    };
    let directory = Place {
        source: Source::Directory,
        point: 0,
    };
    let mut rest = words;
    let mut firsts: Vec<Place> = Vec::new();
    if let Some(file) = settings.file {
        let name = word(file);
        if name != "dir" {
            match open(library, &name) {
                Ok(place) => firsts.push(place),
                Err(reason) => return failed(format!("{name}: {reason}"), 1),
            }
        }
    } else if let Some((first, after)) = words.split_first() {
        rest = after;
        let (file, node) = split(first);
        if let (Some(_), Some(place)) = (file, library.go(first, None)) {
            firsts.push(place);
        } else if file.is_some_and(|f| library.manual(f, None).is_some()) {
            return failed(no_node(node), 0);
        } else if first.contains('/') && file.is_none() {
            match open(library, first) {
                Ok(place) => firsts.push(place),
                Err(reason) => return failed(format!("{first}: {reason}"), 1),
            }
        } else if first != "dir" {
            if settings.all {
                let manuals = library.find(first).into_iter();
                let manuals = manuals.filter_map(|path| library.load(&path).ok());
                firsts.extend(manuals.map(|m| Place::node(&m, m.top())));
                if settings.reads {
                    firsts.extend(library.pages(first));
                }
            }
            if firsts.is_empty() {
                firsts.extend(choose(library, first));
            }
            if firsts.is_empty() {
                if let Some(path) = library.find(first).first() {
                    if let Err(e) = library.load(path) {
                        return failed(format!("{first}: {}", bu_diag::file_error(&e)), 1);
                    }
                }
                let mut start = failed(no_item(first, "(dir)Top"), 1);
                if settings.reads {
                    start.places.extend(library.pages(first));
                }
                return start;
            }
        }
    }
    if firsts.is_empty() {
        firsts.push(directory);
    }
    if settings.usage && settings.index.is_none() && settings.nodes.is_empty() {
        // The words go on from the node on how to run the program, so a manual
        // without one counts only when none has one.
        let has = |place: &Place| usage(library, place, words).is_some();
        if firsts.iter().any(has) {
            firsts.retain(has);
        }
    }
    let starts = firsts.into_iter();
    let mut starts: Vec<Start> = starts
        .map(|first| proceed(library, settings, words, rest, first))
        .collect();
    // A manual without the node matters only when no other has it.
    if starts.iter().all(|start| start.error.is_some()) {
        return starts.swap_remove(0);
    }
    starts.retain(|start| start.error.is_none());
    let mut index = None;
    if starts.len() == 1 && starts[0].places.len() == 1 {
        index = starts[0].index.take();
    }
    for start in &mut starts {
        // Of several manuals, the menu has the place that each one's index names.
        for place in &mut start.places {
            let text = start.index.as_ref();
            let found = text.and_then(|text| library.look_up(place.manual()?, text));
            *place = found.unwrap_or_else(|| place.clone());
        }
    }
    let mut places: Vec<Place> = Vec::new();
    for place in starts.into_iter().flat_map(|start| start.places) {
        // Two manuals can lead to one place in a third.
        if !settings.all || !places.iter().any(|p| p.same_node(&place)) {
            places.push(place);
        }
    }
    Start {
        places,
        index,
        ..Start::default()
    }
}

/// From the first place in a manual, find the nodes that the options and the
/// words after the manual's name.
fn proceed(
    library: &Library,
    settings: &Settings,
    words: &[String],
    rest: &[String],
    first: Place,
) -> Start {
    if let (Some(text), Some(manual)) = (&settings.index, first.manual()) {
        // The reader looks it up, so that a comma goes on from there. The
        // other ways to name a node do not count, as in the reference.
        let none = matching(manual, text).is_empty();
        return Start {
            error: none.then(|| format!("No index entries containing '{text}'")),
            status: u8::from(none),
            places: vec![first],
            index: Some(text.clone()),
        };
    }
    // From the menu of manuals, the search is in the one that the node or the words lead to.
    let index = settings.index.clone();
    let mut firsts = vec![first.clone()];
    if !settings.nodes.is_empty() {
        let mut places = Vec::new();
        for name in &settings.nodes {
            // No node refers to it, so another manual is one in the directories first.
            let other = split(name).0.and_then(|_| library.go(name, None));
            match other.or_else(|| library.go(name, first.manual())) {
                Some(place) => places.push(place),
                None => {
                    return Start {
                        places: vec![first],
                        error: Some(no_node(name)),
                        status: 1,
                        index: None,
                    }
                }
            }
        }
        firsts = places;
    }
    for place in firsts.iter_mut().filter(|_| settings.usage) {
        if let Some(found) = usage(library, place, words) {
            *place = found;
        }
    }
    if !rest.is_empty() {
        let from = firsts.swap_remove(0);
        return match library.walk(from, rest) {
            Ok(place) => Start {
                places: vec![place],
                index,
                ..Start::default()
            },
            Err((place, word)) => Start {
                error: Some(no_item(&word, &place.name())),
                places: vec![place],
                status: 1,
                index: None,
            },
        };
    }
    Start {
        places: firsts,
        index,
        ..Start::default()
    }
}

/// The node on the options of the program that the last word names.
fn usage(library: &Library, first: &Place, words: &[String]) -> Option<Place> {
    let manual = first.manual()?;
    let program = match split(words.last().map_or("", String::as_str)) {
        (Some(file), _) => file,
        (None, "") => manual.short_name(),
        (None, name) => name,
    };
    library.usage(first, program)
}

/// A manual by the name of its file, as --file and a path name it.
fn open(library: &Library, name: &str) -> Result<Place, String> {
    let Some(path) = library.find(name).into_iter().next() else {
        return Err("No such file or directory".into());
    };
    let manual = library.load(&path).map_err(|e| bu_diag::file_error(&e))?;
    Ok(Place::node(&manual, manual.top()))
}

/// A manual by its entry in the menu, or by the name of its file.
fn choose(library: &Library, name: &str) -> Option<Place> {
    let directory = library.directory();
    let entries: Vec<_> = directory.menu().collect();
    let found = library::entry(entries.into_iter(), name);
    found.and_then(|r| library.follow(r, None)).or_else(|| {
        let manual = library.manual(name, None)?;
        Some(Place::node(&manual, manual.top()))
    })
}

/// --where. A manual that is not found prints nothing.
fn paths(library: &Library, settings: &Settings, words: &[String]) -> io::Result<()> {
    let name = settings.file.map(word).or_else(|| words.first().cloned());
    let mut found = match &name {
        None => vec!["dir".into()],
        Some(name) if settings.all => library.find(name),
        Some(_) => {
            let start = begin(library, settings, words);
            let manual = start.places.first().and_then(Place::manual);
            manual.map(|m| m.path.clone()).into_iter().collect()
        }
    };
    if let Some(name) = name.filter(|_| settings.file.is_none()) {
        if (settings.all || found.is_empty()) && pages::has(&name) {
            found.push(pages::PAGES.into());
        }
    }
    bu_diag::stdout(|out| {
        for path in &found {
            out.write_all(path.as_os_str().as_encoded_bytes())?;
            out.write_all(b"\n")?;
        }
        Ok(())
    })
}

/// --apropos.
fn search_indices(library: &Library, text: &str) -> ExitCode {
    let found = library.apropos(text).into_iter();
    let lines: String = found
        .map(|(target, label)| format!("\"{target}\" -- {label}\n"))
        .collect();
    if lines.is_empty() {
        say(format_args!(
            "No available info files have '{text}' in their indices"
        ));
    }
    finish(bu_diag::stdout(|out| out.write_all(lines.as_bytes())), 0)
}

/// Write the nodes, and then the nodes in the menu of each.
fn print(library: &Library, settings: &Settings, start: Start) -> ExitCode {
    let subnodes = settings.subnodes || settings.output.is_none();
    let mut text = Vec::new();
    let mut seen = HashSet::new();
    let mut status = start.status;
    for place in &start.places {
        match &place.source {
            Source::Directory => match library.first_directory() {
                Some(directory) => text.extend(directory),
                None => {
                    say("No 'dir' file with a menu of manuals was found");
                    status = 1;
                }
            },
            Source::Node(manual, node) => {
                collect(manual, *node, subnodes, &mut seen, &mut text);
            }
        }
    }
    let written = match settings.output {
        Some(name) if name != "-" => {
            let written = File::create(name).and_then(|mut file| file.write_all(&text));
            if written.is_err() {
                say(format_args!(
                    "Could not create output file '{}'",
                    name.to_string_lossy()
                ));
            }
            Ok(())
        }
        _ => bu_diag::stdout(|out| out.write_all(&text)),
    };
    if let Some(error) = start.error {
        say(error);
    }
    finish(written, status)
}

/// A node and, each once, those below it. An index's menu goes elsewhere.
fn collect(
    manual: &Rc<Manual>,
    first: usize,
    subnodes: bool,
    seen: &mut HashSet<(std::path::PathBuf, usize)>,
    text: &mut Vec<u8>,
) {
    let mut waiting = vec![first];
    while let Some(node) = waiting.pop() {
        if !seen.insert((manual.path.clone(), node)) {
            continue;
        }
        text.extend(manual.printed(node));
        let page = manual.page(node);
        if subnodes && !page.index {
            let inside = page.menu().filter(|r| split(&r.target).0.is_none());
            let mut below: Vec<usize> = inside
                .filter_map(|r| manual.locate(&r.target).map(|(node, _)| node))
                .collect();
            below.reverse();
            waiting.extend(below);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_in_several_manuals_has_the_place_in_each() {
        let folder = std::env::temp_dir().join(format!("info-several-{}", std::process::id()));
        for (name, entry) in [("a", "kettle"), ("b", "big kettle"), ("c", "pan")] {
            std::fs::create_dir_all(folder.join(name)).unwrap();
            let text = format!(
                "\x1f\nNode: Top\n\nTea\n\x1f\nNode: {name}\n\nBoil it.\n\
                 \x1f\nNode: Index\n\n\0\x08[index\0\x08]\n* Menu:\n\n* {entry}: {name}.\n"
            );
            std::fs::write(folder.join(name).join("tea.info"), text).unwrap();
        }
        let found = |text: &str| {
            let [a, b, c] = ["a", "b", "c"].map(|name| folder.join(name));
            let library = Library::new(&[a.as_ref(), b.as_ref(), c.as_ref()], Some("/-".as_ref()));
            let settings = Settings {
                all: true,
                index: Some(text.into()),
                ..Settings::default()
            };
            let start = begin(&library, &settings, &["tea".into()]);
            let names = start.places.iter().map(Place::name).collect::<Vec<_>>();
            (names.join(" "), start.index)
        };
        let several = "(tea.info)a (tea.info)b".to_string();
        assert_eq!(found("kettle"), (several, None));
        // In one manual the reader looks it up.
        assert_eq!(found("pan"), ("(tea.info)Top".into(), Some("pan".into())));
        // So it does in the manual of a node, and of several the menu has the places.
        let library = Library::new(&[folder.join("a").as_ref()], Some("/-".as_ref()));
        let of_nodes = |nodes: &[&str]| {
            let settings = Settings {
                index: Some("kettle".into()),
                nodes: nodes.iter().map(|node| node.to_string()).collect(),
                ..Settings::default()
            };
            let start = begin(&library, &settings, &[]);
            let names = start.places.iter().map(Place::name).collect::<Vec<_>>();
            (names.join(" "), start.index)
        };
        let one = ("(tea.info)Top".into(), Some("kettle".into()));
        assert_eq!(of_nodes(&["(tea)Top"]), one);
        let two = ("(tea.info)a (tea.info)a".into(), None);
        assert_eq!(of_nodes(&["(tea)Top", "(tea)Index"]), two);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
