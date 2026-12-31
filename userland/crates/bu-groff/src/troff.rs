//! troff(1): format documents into the language of groff_out(5).
use crate::source;
use bu_diag::{Diagnostics, FAILURE};
use bu_opt::{Arg::*, Parsed, Spec};
use bu_roff::{Device, Settings};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

const NAME: &str = "troff";
const SYNOPSIS: &str = "\
usage: troff [-acCEiRUz] [-d STRING=TEXT] [-f FAMILY] [-I FOLDER] [-m PACKAGE] [-M FOLDER]
             [-n PAGE] [-o PAGES] [-r REGISTER=NUMBER] [-T DEVICE] [-w KIND] [-W KIND]
             [FILE...]
usage: troff {-v | --version}
usage: troff {-h | --help}
";
const HELP: &str = "
Format each FILE, or standard input, and write what the driver of a device reads.

  -a                  write a plain text approximation of the pages
  -c                  use no colors
  -d STRING=TEXT      define a string, whose name may have one letter without =
  -E                  give no messages of the formatter's own
  -f FAMILY           set text in this family of fonts, such as H
  -i                  read standard input after the files
  -I FOLDER           look for files in FOLDER before the current one
  -m PACKAGE          load a package of macros, such as man
  -M FOLDER           look for packages in FOLDER
  -n PAGE             number the first page PAGE
  -o PAGES            print only these pages, such as 1,4-6
  -r REGISTER=NUMBER  set a register, whose name may have one letter without =
  -T DEVICE           format for ps, pdf, html, utf8, latin1, or ascii
  -U                  allow a document to run commands and write files
  -w KIND, -W KIND    give warnings of this kind, or none; w is every kind
  -z                  report errors and print nothing
  -v, --version       show the version and exit
  -h, --help          show this help and exit
";
/// The formatter's own options, which groff(1) has too.
pub(crate) const OPTIONS: &[Spec] = &[
    Spec::short_only("a", 'a'),
    Spec::short_only("c", 'c'),
    Spec::short_only("E", 'E'),
    Spec::short_only("i", 'i'),
    Spec::short_only("U", 'U'),
    Spec::short_only("z", 'z'),
    Spec::short_value("d", 'd'),
    Spec::short_value("f", 'f'),
    Spec::short_value("I", 'I'),
    Spec::short_value("m", 'm'),
    Spec::short_value("M", 'M'),
    Spec::short_value("n", 'n'),
    Spec::short_value("o", 'o'),
    Spec::short_value("r", 'r'),
    Spec::short_value("T", 'T'),
    Spec::short_value("w", 'w'),
    Spec::short_value("W", 'W'),
    // These name what this formatter does without, or always does.
    Spec::short_only("b", 'b'),
    Spec::short_only("C", 'C'),
    Spec::short_only("R", 'R'),
    Spec::short_value("F", 'F'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", Some('h'), Flag),
];

/// What the options say of the formatter, and what is left to do with it.
#[derive(Default)]
pub(crate) struct Plan {
    pub settings: Settings,
    pub folders: Vec<PathBuf>,
    pub stdin_last: bool,
    pub quiet: bool,
    pub silent: bool,
}

impl Plan {
    /// Take over the options. An error is ready to be the exit status.
    pub fn new(parsed: &Parsed<'_>, device: Device) -> Result<Self, ExitCode> {
        bu_roff::clock::Clock::read().map_err(|why| source::fatal(&why))?;
        let mut plan = Self {
            settings: Settings {
                device,
                macros: crate::macros::of(device),
                ..Settings::default()
            },
            ..Self::default()
        };
        let folders = |name: &str| {
            let of = parsed.options.iter().filter(|o| o.name == name);
            of.map(|o| PathBuf::from(o.value.unwrap_or_default()))
                .collect::<Vec<_>>()
        };
        plan.folders = folders("I");
        let packages = source::macro_folders(folders("M"));
        for option in &parsed.options {
            let value = option.value.unwrap_or_default().to_string_lossy();
            let settings = &mut plan.settings;
            match option.name {
                "a" => settings.approximate = true,
                "c" | "C" => settings.colorless = true,
                "E" => plan.quiet = true,
                "i" => plan.stdin_last = true,
                "z" => plan.silent = true,
                "f" => settings.family = Some(value.into_owned()),
                "m" => source::package(settings, &value, &packages)
                    .map_err(|reason| source::fatal(&reason))?,
                "n" => match value.parse() {
                    Ok(page) => settings.first_page = Some(page),
                    Err(_) => return Err(bad("invalid page number", &value)),
                },
                "o" => match source::pages(&value) {
                    Some(list) => settings.pages.extend(list),
                    None => return Err(bad("invalid page list", &value)),
                },
                "w" | "W" => {
                    if !settings.warnings.choose(&value, option.name == "w") {
                        bu_sys::eprintln!("troff: error: unrecognized warning category '{value}'");
                    }
                }
                "d" => settings.strings.push(source::assignment(&value)),
                "r" => settings.registers.push(source::assignment(&value)),
                _ => (),
            }
        }
        plan.settings.unsafer = source::is_unsafer(&parsed.options);
        plan.settings.folders.clone_from(&plan.folders);
        Ok(plan)
    }

    /// Format documents.
    pub fn format(&self, documents: &[(String, String)]) -> (Vec<u8>, bool) {
        if self.quiet {
            bu_roff::nroff(&self.settings, documents, &mut io::sink())
        } else {
            bu_roff::nroff(&self.settings, documents, &mut bu_sys::messages().lock())
        }
    }
}

fn bad(what: &str, value: &str) -> ExitCode {
    let _ = writeln!(io::stderr(), "troff: error: {what} '{value}'");
    FAILURE.into()
}

/// The device of the last -T. The error is its name.
pub(crate) fn device(parsed: &Parsed<'_>) -> Result<Device, String> {
    let given = parsed.options.iter().rev().find(|o| o.name == "T");
    let name = given
        .and_then(|o| o.value.map(OsStr::to_os_string))
        .or_else(|| std::env::var_os("GROFF_TYPESETTER"))
        .unwrap_or_else(|| "ps".into());
    let name = name.to_string_lossy().into_owned();
    Device::named(&name).ok_or(name)
}

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(NAME);
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, result) = bu_opt::getopt_partial(OPTIONS, &args);
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(&format!("{SYNOPSIS}{HELP}"), 0),
            "version" => return diag.version(version, 0),
            _ => (),
        }
    }
    if let Err(error) = result {
        source::option_error(NAME, SYNOPSIS, &error);
        return FAILURE.into();
    }
    let device = match device(&parsed) {
        Ok(device) => device,
        Err(name) => {
            return source::fatal(&format!(
                "cannot load 'DESC' description file for device '{name}'"
            ))
        }
    };
    let mut plan = match Plan::new(&parsed, device) {
        Ok(plan) => plan,
        Err(status) => return status,
    };
    plan.settings.intermediate = !plan.settings.approximate;
    let mut files = parsed.operands.clone();
    if files.is_empty() || plan.stdin_last {
        files.push(OsStr::new("-"));
    }
    let mut documents = Vec::new();
    // A file that cannot be read stops the formatter when it gets there.
    let mut missing = None;
    for file in files {
        match source::read(file, &plan.folders) {
            Ok(text) => documents.push((source::name_of(file), source::latin1(&text))),
            Err(e) => {
                let (name, reason) = (file.to_string_lossy(), bu_diag::file_error(&e));
                missing = Some(format!("can't open '{name}': {reason}"));
                break;
            }
        }
    }
    plan.settings.truncated = missing.is_some();
    let (output, complete) = plan.format(&documents);
    if !plan.silent {
        if let Err(e) = bu_sys::stdout().write_all(&output) {
            return diag.finish(Err(e), FAILURE);
        }
    }
    if let Some(reason) = missing {
        return source::fatal(&reason);
    }
    if complete {
        ExitCode::SUCCESS
    } else {
        FAILURE.into()
    }
}
