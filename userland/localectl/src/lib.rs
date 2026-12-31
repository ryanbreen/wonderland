//! localectl(1): the locale that sessions begin with, and the keymap of the consoles.
#![forbid(unsafe_code)]
mod systemd;
use bu_keyboard::map::{builtin, Map, BUILTIN};
use bu_opt::{Arg, Spec};
use bu_service::{change_settings, safe, settings as read_settings, Program, Release};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io::{self, ErrorKind, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
Usage: localectl [OPTION]... [COMMAND]
Show and set the locale that sessions begin with, and the keymap of the consoles.

  status                both of them, as without a command
  list-locales          the locales that are installed
  set-locale LOCALE     set LANG for the sessions that begin from now on
  set-locale NAME=LOCALE...  set LANG, LANGUAGE, and the LC_ variables, and no others
  list-keymaps          the keymaps for the consoles
  set-keymap MAP        set the keymap of the consoles, from now on

      --no-convert      nothing here converts a keymap
  -l, --full            nothing here is cut
      --no-pager        no pager
      --no-ask-password  nothing here asks for one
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
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", None, Arg::Flag),
    ],
    foreign: &[],
    refused: &[
        ("set-x11-keymap", X11),
        ("list-x11-keymap-models", X11),
        ("list-x11-keymap-layouts", X11),
        ("list-x11-keymap-variants", X11),
        ("list-x11-keymap-options", X11),
    ],
    verbs: &[
        ("status", 0, 0),
        ("list-locales", 0, 0),
        ("set-locale", 1, usize::MAX),
        ("list-keymaps", 0, 0),
        ("set-keymap", 1, 2),
    ],
};
const X11: &str = "Breenix has no X11";

/// Where login programs find the locale.
const FILE: &str = "/etc/default/locale";
/// vconsole.conf(5): the keymap that the start of the system loads.
const CONSOLE: &str = "/etc/vconsole.conf";
const INSTALLED: &str = "/usr/lib/locale";
const NAMES: &[&str] = &[
    "LANG",
    "LANGUAGE",
    "LC_CTYPE",
    "LC_NUMERIC",
    "LC_TIME",
    "LC_COLLATE",
    "LC_MONETARY",
    "LC_MESSAGES",
    "LC_PAPER",
    "LC_NAME",
    "LC_ADDRESS",
    "LC_TELEPHONE",
    "LC_MEASUREMENT",
    "LC_IDENTIFICATION",
];

/// The variables of the file, in the order of `NAMES`.
fn settings(text: &str) -> Vec<(&'static str, String)> {
    let set = Release::parse(text);
    let pairs = NAMES.iter().map(|name| (*name, set.get(name).to_owned()));
    pairs.filter(|(_, value)| !value.is_empty()).collect()
}

/// The common spelling of a locale: en_US.utf8 is en_US.UTF-8.
fn spelled(name: &str) -> String {
    match name.split_once('.') {
        Some((place, set)) => {
            let (set, rest) = set
                .split_once('@')
                .map_or((set, String::new()), |(set, rest)| {
                    (set, format!("@{rest}"))
                });
            let utf8 = ["utf8", "utf-8"].contains(&&*set.to_ascii_lowercase());
            format!("{place}.{}{rest}", if utf8 { "UTF-8" } else { set })
        }
        None => name.into(),
    }
}

/// The locales that programs find. C.UTF-8 is a part of each program.
fn installed(folder: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::from(["C.UTF-8".to_owned()]);
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.path().join("LC_IDENTIFICATION").is_file() {
            found.insert(spelled(&entry.file_name().to_string_lossy()));
        }
    }
    found
}

/// All variables with their new values, or why there are none. One that is not named has none then.
fn changed<'a>(
    words: &'a [String],
    known: &BTreeSet<String>,
) -> Result<Vec<(&'static str, String)>, String> {
    let mut set = Vec::new();
    for word in words {
        let (name, value) = match word.split_once('=') {
            Some((name, value)) => (name, value),
            None if words.len() == 1 => ("LANG", &**word),
            None => return Err(format!("'{}' is not NAME=LOCALE", safe(word))),
        };
        if !NAMES.contains(&name) {
            return Err(format!("'{}' is not a variable of locales", safe(name)));
        }
        let value = if name == "LANGUAGE" {
            value.to_owned()
        } else {
            spelled(value)
        };
        // LANGUAGE is a list of languages, which need no locale of their own.
        let list = name == "LANGUAGE"
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_:.@-".contains(&b));
        if !value.is_empty()
            && !list
            && !known.contains(&value)
            && !["C", "POSIX"].contains(&&*value)
        {
            return Err(format!(
                "no locale '{}' is installed; 'localectl list-locales' has those that are",
                safe(&value)
            ));
        }
        set.push((name, value));
    }
    let value = |name: &str| {
        let last = set.iter().rev().find(|(known, _)| *known == name);
        last.map_or(String::new(), |(_, value)| value.clone())
    };
    Ok(NAMES.iter().map(|name| (*name, value(name))).collect())
}

/// Keep the name of a keymap for each start, and load it now. No name is the keymap that the kernel begins with.
fn set_keymap(words: &[String]) -> Result<(), String> {
    let name = &*words[0];
    let text = builtin(if name.is_empty() { "us" } else { name }.as_bytes());
    let Some(text) = text.filter(|_| name.is_empty() || BUILTIN.contains(&name)) else {
        return Err(format!(
            "no keymap '{}' is installed; 'localectl list-keymaps' has those that are",
            safe(name)
        ));
    };
    if words.get(1).is_some_and(|toggle| !toggle.is_empty()) {
        return Err("a console of Breenix has one keymap, and none to change to".into());
    }
    change_settings(Path::new(CONSOLE), &[("KEYMAP", name)]).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => "Access denied: only root can set it".into(),
        _ => format!("{CONSOLE}: {}", bu_sys::errno::reason(&e)),
    })?;
    let load = || {
        let mut map = Map::default();
        map.parse(text)?;
        map.install(&bu_keyboard::keyboard(None)?)
    };
    load().map_err(|e| {
        let why = bu_sys::errno::reason(&e);
        format!("{CONSOLE} has it, and the consoles do not until the next start: {why}")
    })
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    if cfg!(target_os = "linux") && !bu_service::here() {
        return systemd::main(&args);
    }
    let line = match PROGRAM.read(&args) {
        Ok(line) => line,
        Err(status) => return status,
    };
    let wrong = |text: String| {
        bu_sys::eprintln!("{text}");
        ExitCode::FAILURE
    };
    if !bu_service::here() {
        return wrong(bu_service::stranger(PROGRAM.name));
    }
    let text = match line.verb {
        "set-locale" => {
            let set = match changed(&line.words, &installed(Path::new(INSTALLED))) {
                Ok(set) => set,
                Err(why) => return wrong(format!("Failed to set locale: {why}")),
            };
            let set: Vec<_> = set.iter().map(|(name, value)| (*name, &**value)).collect();
            return match change_settings(Path::new(FILE), &set) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    wrong("Failed to set locale: Access denied: only root can set it".into())
                }
                Err(e) => wrong(format!(
                    "Failed to set locale: {FILE}: {}",
                    bu_sys::errno::reason(&e)
                )),
            };
        }
        "set-keymap" => {
            return match set_keymap(&line.words) {
                Ok(()) => ExitCode::SUCCESS,
                Err(why) => wrong(format!("Failed to set keymap: {why}")),
            }
        }
        "list-keymaps" => BUILTIN.map(|name| format!("{name}\n")).concat(),
        "list-locales" => installed(Path::new(INSTALLED))
            .iter()
            .map(|name| safe(name) + "\n")
            .collect(),
        _ => match fs::read_to_string(FILE) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                return bu_sys::finish(PROGRAM.name, Err(e))
            }
            text => {
                let keys = match read_settings(Path::new(CONSOLE)) {
                    Ok(keys) => keys,
                    Err(e) => return bu_sys::finish(PROGRAM.name, Err(e)),
                };
                status(&settings(&text.unwrap_or_default()), keys.get("KEYMAP"))
            }
        },
    };
    let pager = !line.options.iter().any(|(name, _)| *name == "no-pager");
    let write = |out: &mut dyn Write| -> io::Result<()> { out.write_all(text.as_bytes()) };
    bu_sys::finish(PROGRAM.name, bu_page::show(pager, write))
}

fn status(set: &[(&str, String)], keymap: &str) -> String {
    let rows: Vec<_> = set
        .iter()
        .map(|(name, value)| format!("{name}={}", safe(value)))
        .collect();
    let rows = if rows.is_empty() {
        "(unset)".into()
    } else {
        rows.join(&format!("\n{:15}", ""))
    };
    let keymap = if keymap.is_empty() {
        "(unset)".into()
    } else {
        safe(keymap)
    };
    format!("System Locale: {rows}\n    VC Keymap: {keymap}\n")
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
    fn locales_are_set_if_they_are_installed() {
        let known = BTreeSet::from(["C.UTF-8".to_owned(), "en_US.UTF-8".into()]);
        let set = |words: &[&str]| {
            let words: Vec<_> = words.iter().map(|w| (*w).to_owned()).collect();
            let set = changed(&words, &known)?;
            let some = set.iter().filter(|(_, value)| !value.is_empty());
            let lines = some.map(|(name, value)| format!("{name}={value}\n"));
            Ok::<String, String>(lines.collect())
        };
        assert_eq!(set(&["en_US.utf8"]).unwrap(), "LANG=en_US.UTF-8\n");
        assert_eq!(
            set(&["LC_TIME=C", "LANG=C.UTF-8", "LC_NAME="]).unwrap(),
            "LANG=C.UTF-8\nLC_TIME=C\n"
        );
        assert_eq!(set(&["LANGUAGE=de:en"]).unwrap(), "LANGUAGE=de:en\n");
        for bad in [
            &["LANG=xx_XX.UTF-8"][..],
            &["PATH=C"],
            &["C", "LC_TIME=C"],
            &["LANG=C\nPATH=x"],
            &["LANGUAGE=a\nb"],
        ] {
            assert!(set(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_status_has_one_line_for_each_variable() {
        let set = settings("# text\nLC_TIME=\"C.UTF-8\"\nLANG=en_US.UTF-8\nLC_NAME=\n");
        assert_eq!(
            status(&set, "de"),
            "System Locale: LANG=en_US.UTF-8\n               LC_TIME=C.UTF-8\n    VC Keymap: de\n"
        );
        assert_eq!(
            status(&[], ""),
            "System Locale: (unset)\n    VC Keymap: (unset)\n"
        );
    }

    #[test]
    fn each_keymap_of_the_list_is_there() {
        for name in BUILTIN {
            let mut map = Map::default();
            map.parse(builtin(name.as_bytes()).unwrap()).unwrap();
            assert!(!map.keys.is_empty(), "{name}");
        }
        for (words, why) in [
            (&["xx"][..], "no keymap 'xx'"),
            (&["../us"], "no keymap"),
            (&["us", "de"], "one keymap"),
        ] {
            let words: Vec<_> = words.iter().map(|&word| word.to_owned()).collect();
            assert!(set_keymap(&words).unwrap_err().contains(why), "{words:?}");
        }
    }
}
