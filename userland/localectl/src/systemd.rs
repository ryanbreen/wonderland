//! localectl over D-Bus, by org.freedesktop.locale1(5), where systemd runs.
use bu_dbus::{Error, Link, Object, Place, Properties, Value};
use bu_opt::{Arg, Spec};
use bu_service::{safe, Program};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
Usage: localectl [OPTION]... [COMMAND]
Show and set the locale and the keyboard that sessions begin with.

  status                all of it, as without a command
  set-locale LOCALE     set LANG for the sessions that begin from now on
  set-locale NAME=LOCALE...  set LANG, LANGUAGE, and the LC_ variables
  list-locales          the locales that are installed
  set-keymap MAP [TOGGLE]  set the keyboard map of the console, and a second one
  list-keymaps          the keyboard maps for the console
  set-x11-keymap LAYOUT [MODEL [VARIANT [OPTIONS]]]
                        set the keyboard of the graphical desktop
  list-x11-keymap-models, list-x11-keymap-layouts, list-x11-keymap-options
  list-x11-keymap-variants [LAYOUT]
                        what set-x11-keymap takes

      --no-convert      set the keyboard for the console or for the desktop alone
  -l, --full            nothing here is cut
      --no-pager        no pager
      --no-ask-password  do not ask for a password
  -H, --host=HOST       do it on another machine, over ssh(1)
  -M, --machine=NAME    do it in a container that systemd-machined(8) knows
  -h, --help
      --version
";

const PROGRAM: Program = Program {
    name: "localectl",
    version: env!("CARGO_PKG_VERSION"),
    help: HELP,
    options: &[
        Spec::new("full", Some('l'), Arg::Flag),
        Spec::new("no-convert", None, Arg::Flag),
        Spec::new("no-pager", None, Arg::Flag),
        Spec::new("no-ask-password", None, Arg::Flag),
        Spec::new("host", Some('H'), Arg::Required),
        Spec::new("machine", Some('M'), Arg::Required),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", None, Arg::Flag),
    ],
    foreign: &[],
    refused: &[],
    verbs: &[
        ("status", 0, 0),
        ("set-locale", 1, usize::MAX),
        ("list-locales", 0, 0),
        ("set-keymap", 1, 2),
        ("list-keymaps", 0, 0),
        ("set-x11-keymap", 1, 4),
        ("list-x11-keymap-models", 0, 0),
        ("list-x11-keymap-layouts", 0, 0),
        ("list-x11-keymap-variants", 0, 1),
        ("list-x11-keymap-options", 0, 0),
    ],
};

const LOCALE: Object = Object {
    at: "org.freedesktop.locale1",
    path: "/org/freedesktop/locale1",
    interface: "org.freedesktop.locale1",
};
/// Where the keyboard maps of the console are.
const MAPS: &str = "/usr/share/keymaps:/usr/share/kbd/keymaps:/usr/lib/kbd/keymaps";
/// The list of what the keyboards of X11 have.
const RULES: &str = "/usr/share/X11/xkb/rules/base.lst";

fn wrong<T>(text: impl AsRef<str>) -> Result<T, ExitCode> {
    bu_sys::eprintln!("{}", text.as_ref());
    Err(ExitCode::FAILURE)
}

pub fn main(args: &[OsString]) -> ExitCode {
    run(args).map_or_else(|status| status, |()| ExitCode::SUCCESS)
}

fn run(args: &[OsString]) -> Result<(), ExitCode> {
    let line = PROGRAM.read(args)?;
    let has = |name| line.options.iter().any(|(option, _)| *option == name);
    let mut place = Place::Here;
    for (name, value) in &line.options {
        match *name {
            "host" => place = Place::Host(value.to_string_lossy().into_owned()),
            "machine" => place = Place::Machine(value.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    let here = match &place {
        Place::Here => true,
        Place::Machine(name) => matches!(bu_dbus::place::machine(name), Some((_, None))),
        _ => false,
    };
    if line.verb.starts_with("list-") && !here {
        // The names come from files, and locale1 has no message that asks for them.
        return wrong(format!(
            "{}: {} reads the files of this system: run it on the other one itself",
            PROGRAM.name, line.verb
        ));
    }
    let word = |at: usize| Value::from(line.words.get(at).map_or("", String::as_str));
    let convert = Value::Bool(!has("no-convert"));
    let set = |member, what, mut body: Vec<Value>| {
        let mut link = open(&place)?;
        if !has("no-ask-password") {
            link.ask(true);
        }
        body.push(Value::Bool(link.bus.interactive));
        match link.bus.call(LOCALE, member, body) {
            Ok(_) => Ok(()),
            Err(e) => failed(what, &e),
        }
    };
    let text = match line.verb {
        "set-locale" => {
            return set(
                "SetLocale",
                "issue method call",
                vec![Value::strings(&line.words)],
            )
        }
        "set-keymap" => {
            let body = vec![word(0), word(1), convert];
            return set("SetVConsoleKeyboard", "set keymap", body);
        }
        "set-x11-keymap" => {
            let body = vec![word(0), word(1), word(2), word(3), convert];
            return set("SetX11Keyboard", "set keymap", body);
        }
        "list-locales" => lines(&locales(Path::new(crate::INSTALLED)))?,
        "list-keymaps" => {
            let mut found = BTreeSet::new();
            let own = std::env::var("SYSTEMD_KEYMAP_DIRECTORIES").ok();
            let own = own.filter(|own| !own.is_empty());
            let folders = own.as_deref().unwrap_or(MAPS).split(':');
            for folder in folders.filter(|folder| folder.starts_with('/')) {
                maps(Path::new(folder), 0, &mut found);
            }
            if found.is_empty() {
                return wrong("Failed to read list of keymaps: No such file or directory");
            }
            lines(&found)?
        }
        "status" => {
            let mut link = open(&place)?;
            match link.bus.all(LOCALE) {
                Ok(own) => status(&Properties(own)),
                Err(e) => return failed("query server", &e),
            }
        }
        list => {
            let kind = list.trim_start_matches("list-x11-keymap-");
            let text = match fs::read(RULES) {
                Ok(text) => String::from_utf8_lossy(&text).into_owned(),
                Err(e) => {
                    let why = bu_sys::errno::reason(&e);
                    return wrong(format!("Failed to open keyboard mapping list. {why}"));
                }
            };
            let layout = line.words.first().map(String::as_str);
            lines(&rules(&text, kind.trim_end_matches('s'), layout))?
        }
    };
    let write = |out: &mut dyn Write| -> io::Result<()> { out.write_all(text.as_bytes()) };
    bu_page::show(!has("no-pager"), write).map_err(|e| bu_sys::finish(PROGRAM.name, Err(e)))
}

fn failed<T>(what: &str, e: &Error) -> Result<T, ExitCode> {
    wrong(format!("Failed to {what}: {}", safe(&e.to_string())))
}

fn open(place: &Place) -> Result<Link, ExitCode> {
    Link::system(place).map_err(|why| {
        why.lines()
            .for_each(|line| bu_sys::eprintln!("{}", safe(line)));
        ExitCode::FAILURE
    })
}

fn lines(found: &BTreeSet<String>) -> Result<String, ExitCode> {
    if found.is_empty() {
        return wrong("Couldn't find any entries.");
    }
    Ok(found.iter().map(|name| safe(name) + "\n").collect())
}

/// The locales in UTF-8, in their folders and in the archive of them all.
fn locales(folder: &Path) -> BTreeSet<String> {
    let mut found = crate::installed(folder);
    if let Ok(archive) = bu_nls::archive::Archive::open(&folder.join(bu_nls::archive::NAME)) {
        let names = archive.locales.keys();
        found.extend(names.map(|name| crate::spelled(&String::from_utf8_lossy(name))));
    }
    found.retain(|name| {
        let set = name.split_once('.').map_or("", |(_, set)| set);
        set.split('@').next() == Some("UTF-8")
    });
    found
}

/// The names of the keyboard maps below a folder.
fn maps(folder: &Path, depth: u8, found: &mut BTreeSet<String>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if kind.is_dir() {
            // Links are not followed, so this only bounds how deep the calls go.
            if depth < 64 {
                maps(&entry.path(), depth + 1, found);
            }
        } else if let Some(name) = name.trim_end_matches(".gz").strip_suffix(".map") {
            found.insert(name.into());
        }
    }
}

/// The first words of a part of the list of rules, as of `! model`. The lines of variants have the
/// layout that they belong to behind the name.
fn rules(text: &str, kind: &str, layout: Option<&str>) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if let Some(part) = line.strip_prefix('!') {
            inside = part.trim() == kind;
            continue;
        }
        let mut words = line.split_ascii_whitespace();
        let Some(name) = words.next().filter(|_| inside && !line.starts_with("//")) else {
            continue;
        };
        let own = |layout| words.next().and_then(|word| word.strip_suffix(':')) == Some(layout);
        if layout.is_none_or(own) {
            found.insert(name.into());
        }
    }
    found
}

fn status(own: &Properties) -> String {
    let or = |name| match own.text(name) {
        "" => "(unset)",
        text => text,
    };
    let mut rows = Vec::new();
    let locale = own.words("Locale");
    match &locale[..] {
        [] => rows.push(("System Locale", "(unset)")),
        [first, rest @ ..] => {
            rows.push(("System Locale", *first));
            rows.extend(rest.iter().map(|word| ("", *word)));
        }
    }
    rows.push(("VC Keymap", or("VConsoleKeymap")));
    rows.push(("VC Toggle Keymap", own.text("VConsoleKeymapToggle")));
    rows.push(("X11 Layout", or("X11Layout")));
    rows.push(("X11 Model", own.text("X11Model")));
    rows.push(("X11 Variant", own.text("X11Variant")));
    rows.push(("X11 Options", own.text("X11Options")));
    rows.retain(|(_, value)| !value.is_empty());
    let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    let row = |(label, value): &(&str, &str)| {
        let colon = if label.is_empty() { ' ' } else { ':' };
        format!("{label:>width$}{colon} {}\n", safe(value))
    };
    rows.iter().map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_option() {
        assert_eq!(
            bu_opt::unlisted(PROGRAM.options, HELP),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_parts_of_the_rules_are_apart() {
        let text =
            "// c\n! model\n  m1   One\n\n! layout\n  us  English\n! variant\n  v1  us: X\n  \
                    v2  de: Y\n  v3\n v5 us:\n  v6  usa: Q\n! model\n m0 x\n";
        let names = |kind, layout| Vec::from_iter(rules(text, kind, layout));
        assert_eq!(names("model", None), ["m0", "m1"]);
        assert_eq!(names("variant", None), ["v1", "v2", "v3", "v5", "v6"]);
        assert_eq!(names("variant", Some("us")), ["v1", "v5"]);
        assert!(names("option", None).is_empty());
    }

    #[test]
    fn what_is_not_set_has_a_row_or_none() {
        let own = |rows: Vec<(&str, Value)>| {
            Properties(rows.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
        };
        assert_eq!(
            status(&own(vec![])),
            "System Locale: (unset)\n    VC Keymap: (unset)\n   X11 Layout: (unset)\n"
        );
        let set = own(vec![
            ("Locale", Value::strings(["LANG=C.UTF-8", "LC_TIME=C"])),
            ("VConsoleKeymap", "us".into()),
            ("VConsoleKeymapToggle", "de".into()),
            ("X11Layout", "us".into()),
        ]);
        assert_eq!(
            status(&set),
            "   System Locale: LANG=C.UTF-8\n                  LC_TIME=C\n       VC Keymap: us\n\
             VC Toggle Keymap: de\n      X11 Layout: us\n"
        );
    }
}
