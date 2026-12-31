//! localectl(1): the locale that sessions begin with.
#![forbid(unsafe_code)]
mod systemd;
use bu_opt::{Arg, Spec};
use bu_service::{publish, safe, Program};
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
Show and set the locale that sessions begin with.

  status                the locale of the system, as without a command
  list-locales          the locales that are installed
  set-locale LOCALE     set LANG for the sessions that begin from now on
  set-locale NAME=LOCALE...  set LANG, LANGUAGE, and the LC_ variables, and no others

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
        Spec::new("no-pager", None, Arg::Flag),
        Spec::new("no-ask-password", None, Arg::Flag),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", None, Arg::Flag),
    ],
    foreign: &[(Spec::new("no-convert", None, Arg::Flag), KEYS)],
    refused: &[
        ("set-keymap", KEYS),
        ("list-keymaps", KEYS),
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
    ],
};
const KEYS: &str =
    "Breenix has no setting for a keyboard map; loadkeys(1) loads one into the consoles";
const X11: &str = "Breenix has no X11";

/// Where login programs find the locale.
const FILE: &str = "/etc/default/locale";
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
    let value = |name: &str| {
        let lines = text
            .lines()
            .rev()
            .map(|line| line.trim().trim_start_matches("export "));
        let value = lines
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| *key == name)?
            .1;
        Some(value.trim_matches(['"', '\'']).to_owned()).filter(|value| !value.is_empty())
    };
    NAMES
        .iter()
        .filter_map(|name| Some((*name, value(name)?)))
        .collect()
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

/// The new text of the file, or why there is none.
fn changed(words: &[String], known: &BTreeSet<String>) -> Result<String, String> {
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
        set.push(format!("{name}={value}"));
    }
    let set = settings(&set.join("\n"));
    Ok(set
        .iter()
        .map(|(name, value)| format!("{name}={value}\n"))
        .collect())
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
            let text = match changed(&line.words, &installed(Path::new(INSTALLED))) {
                Ok(text) => text,
                Err(why) => return wrong(format!("Failed to set locale: {why}")),
            };
            return match publish(Path::new(FILE), text.as_bytes()) {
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
        "list-locales" => installed(Path::new(INSTALLED))
            .iter()
            .map(|name| safe(name) + "\n")
            .collect(),
        _ => match fs::read_to_string(FILE) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                return bu_sys::finish(PROGRAM.name, Err(e))
            }
            text => status(&settings(&text.unwrap_or_default())),
        },
    };
    let pager = !line.options.iter().any(|(name, _)| *name == "no-pager");
    let write = |out: &mut dyn Write| -> io::Result<()> { out.write_all(text.as_bytes()) };
    bu_sys::finish(PROGRAM.name, bu_page::show(pager, write))
}

fn status(set: &[(&str, String)]) -> String {
    let rows: Vec<_> = set
        .iter()
        .map(|(name, value)| format!("{name}={}", safe(value)))
        .collect();
    let rows = if rows.is_empty() {
        "(unset)".into()
    } else {
        rows.join(&format!("\n{:15}", ""))
    };
    format!("System Locale: {rows}\n")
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
            changed(
                &words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>(),
                &known,
            )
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
            status(&set),
            "System Locale: LANG=en_US.UTF-8\n               LC_TIME=C.UTF-8\n"
        );
        assert_eq!(status(&[]), "System Locale: (unset)\n");
    }
}
