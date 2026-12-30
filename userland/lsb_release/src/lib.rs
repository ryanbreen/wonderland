//! lsb_release(1) from os-release(5).
#![forbid(unsafe_code)]
use bu_opt::{Arg, Spec};
use bu_service::{safe, Release};
use std::{ffi::OsString, io::Write, process::ExitCode};

const NAME: &str = "lsb_release";
const HELP: &str = "\
Usage: lsb_release [OPTION]...
Show which system this is, from /etc/os-release or /usr/lib/os-release.

  -i, --id           the name of the distributor
  -d, --description  the name of the system
  -r, --release      its version
  -c, --codename     the name of the version
  -a, --all          all of them
  -s, --short        the values alone
  -v                 the LSB modules of the system: it has none
  -h, --help
      --version
";
const OPTIONS: &[Spec] = &[
    Spec::new("id", Some('i'), Arg::Flag),
    Spec::new("description", Some('d'), Arg::Flag),
    Spec::new("release", Some('r'), Arg::Flag),
    Spec::new("codename", Some('c'), Arg::Flag),
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("short", Some('s'), Arg::Flag),
    Spec::short_only("modules", 'v'),
    Spec::new("version", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
];

/// What the options ask for, in the order of the output, with the variable that has it.
const ROWS: [(&str, &str, &str); 4] = [
    ("id", "Distributor ID", "ID"),
    ("description", "Description", "PRETTY_NAME"),
    ("release", "Release", "VERSION_ID"),
    ("codename", "Codename", "VERSION_CODENAME"),
];

fn text(release: &Release, asked: &[&str]) -> String {
    let has = |name| asked.contains(&name);
    let mut out = String::new();
    for (option, label, variable) in ROWS {
        if !has(option) && !has("all") {
            continue;
        }
        let mut value = release.get(variable).to_owned();
        if option == "id" {
            value = value
                .chars()
                .take(1)
                .flat_map(char::to_uppercase)
                .chain(value.chars().skip(1))
                .collect();
        }
        if value.is_empty() {
            value = "n/a".into();
        }
        let label = if has("short") {
            String::new()
        } else {
            format!("{label}:\t")
        };
        out += &format!("{label}{}\n", safe(&value));
    }
    out
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => {
            bu_sys::eprintln!("{NAME}: {}", safe(&e.to_string_lossy()));
            return ExitCode::from(2);
        }
    };
    let asked: Vec<_> = parsed.options.iter().map(|option| option.name).collect();
    if asked.contains(&"help") {
        return bu_diag::Diagnostics(NAME).help(HELP, 0);
    }
    if asked.contains(&"version") {
        return bu_diag::Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0);
    }
    if !parsed.operands.is_empty() {
        bu_sys::eprint!("{HELP}\n{NAME}: error: No arguments are permitted\n");
        return ExitCode::from(2);
    }
    let mut out = bu_sys::stdout();
    let text = text(&Release::read(), &asked);
    bu_sys::finish(
        NAME,
        out.write_all(text.as_bytes()).and_then(|()| out.flush()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_option() {
        assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
    }

    // As lsb_release 12.1 of Debian does with each of these files.
    #[test]
    fn what_the_file_lacks_is_not_available() {
        for (file, words) in [
            (
                "ID=breenix\nPRETTY_NAME=\"Breenix\"\n",
                "Breenix\nBreenix\nn/a\nn/a\n",
            ),
            (
                "ID=\"open-suse\"\nNAME=X\nVERSION_ID=\"4.2\"\n",
                "Open-suse\nn/a\n4.2\nn/a\n",
            ),
            (
                "ID='a b'\nPRETTY_NAME='it is'\nVERSION_ID=3\nVERSION_CODENAME='x y'\n",
                "A b\nit is\n3\nx y\n",
            ),
            ("", "n/a\nn/a\nn/a\nn/a\n"),
        ] {
            assert_eq!(text(&Release::parse(file), &["short", "all"]), words);
        }
        let named = text(&Release::parse("ID=x\nVERSION_ID=3\n"), &["release", "id"]);
        assert_eq!(named, "Distributor ID:\tX\nRelease:\t3\n");
    }
}
