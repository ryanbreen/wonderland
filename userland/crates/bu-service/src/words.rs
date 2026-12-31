//! The command lines of timedatectl, hostnamectl, and localectl, which have one form.
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    process::ExitCode,
};

/// Options of systemd's commands that have no meaning here, and what to use.
const ELSEWHERE: &[(Spec, &str)] = &[
    (
        Spec::new("host", Some('H'), Arg::Required),
        "use ssh(1) to run it on another machine",
    ),
    (
        Spec::new("machine", Some('M'), Arg::Required),
        "Breenix has no containers",
    ),
];

/// What a program takes.
pub struct Program {
    pub name: &'static str,
    pub version: &'static str,
    pub help: &'static str,
    pub options: &'static [Spec],
    /// Options and commands of systemd's program that have no meaning here, and what to use.
    pub foreign: &'static [(Spec, &'static str)],
    pub refused: &'static [(&'static str, &'static str)],
    /// The commands, each with how many words it takes. The first is the one of no command.
    pub verbs: &'static [(&'static str, usize, usize)],
}

/// What a command line asks for.
pub struct Words<'a> {
    pub options: Vec<(&'static str, &'a OsStr)>,
    pub verb: &'static str,
    pub words: Vec<String>,
}

impl Program {
    /// The command line, or the status to end with after the help or a message.
    pub fn read<'a>(&self, args: &'a [OsString]) -> Result<Words<'a>, ExitCode> {
        let diag = bu_diag::Diagnostics(self.name);
        let wrong = |text: String| {
            bu_sys::eprintln!("{text}");
            Err(ExitCode::FAILURE)
        };
        // One that a program takes itself, or has its own reason for, is none of these.
        let own = |name| {
            let mut specs = self
                .options
                .iter()
                .chain(self.foreign.iter().map(|(spec, _)| spec));
            specs.any(|spec| spec.name() == name)
        };
        let foreign = || {
            let others = ELSEWHERE.iter().filter(|(spec, _)| !own(spec.name()));
            self.foreign.iter().chain(others)
        };
        let table: Vec<_> = self
            .options
            .iter()
            .copied()
            .chain(foreign().map(|(spec, _)| *spec))
            .collect();
        let parsed = match bu_opt::getopt_native(&table, args) {
            Ok(parsed) => parsed,
            Err(e) => return wrong(format!("{}: {}", self.name, safe(&e.to_string_lossy()))),
        };
        let mut options = Vec::new();
        for option in &parsed.options {
            match option.name {
                "help" => return Err(diag.help(self.help, 0)),
                "version" => return Err(diag.version(self.version, 0)),
                name => match foreign().find(|(spec, _)| spec.name() == name) {
                    Some((_, why)) => return wrong(format!("{}: no --{name}: {why}", self.name)),
                    None => options.push((name, option.value.unwrap_or_default())),
                },
            }
        }
        let mut words = parsed
            .operands
            .iter()
            .map(|word| word.to_string_lossy().into_owned());
        let verb = words.next().unwrap_or_else(|| self.verbs[0].0.into());
        let words: Vec<_> = words.collect();
        if let Some((_, why)) = self.refused.iter().find(|(name, _)| *name == verb) {
            return wrong(format!("{}: no {verb}: {why}", self.name));
        }
        let Some((verb, least, most)) = self.verbs.iter().find(|(name, ..)| *name == verb) else {
            return wrong(format!("Unknown command verb '{}'.", safe(&verb)));
        };
        if words.len() < *least {
            return wrong("Too few arguments.".into());
        }
        if words.len() > *most {
            return wrong("Too many arguments.".into());
        }
        Ok(Words {
            options,
            verb,
            words,
        })
    }
}

/// A word of the user's or of a file, for a message.
pub fn safe(text: &str) -> String {
    String::from_utf8_lossy(&bu_quote::shown(text.as_bytes(), true)).into_owned()
}
