//! The preprocessors as groff(1) and its kin run them: one after the other, each on
//! every document, in this process.
use crate::source;
use bu_diag::{Diagnostics, FAILURE};
use bu_opt::{Parsed, Spec};
use bu_roff::{Device, Messages, Reach};
use std::{
    collections::{BTreeSet, HashSet},
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

/// A document on its way to the formatter.
#[derive(Clone, Debug)]
pub struct Document {
    pub name: String,
    pub text: Vec<u8>,
}

/// What the preprocessors need to know.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub device: Device,
    /// Where to look for files.
    pub folders: Vec<PathBuf>,
    /// Allow no new line inside the delimiters of an equation.
    pub single: bool,
    /// Know the old macros whatever follows their names, as -C says.
    pub old: bool,
    /// Commands of a document may run.
    pub unsafer: bool,
    /// The files that a document may name.
    pub reach: Reach,
    /// The encoding that is given, and the one to fall back to.
    pub encoding: Option<String>,
    pub fallback: Option<String>,
}

/// Change the documents. False means that the status of the command would tell of what is
/// wrong with them. The messages do so in any case.
pub type Filter = fn(&Context, &mut Vec<Document>, &mut dyn Write) -> bool;

/// The preprocessors in the order in which they run, each with the options of groff(1)
/// that call for it.
pub const ORDER: &[(&str, Filter)] = &[
    ("kKD", crate::preconv::filter),
    ("sI", crate::soelim::filter),
    ("p", crate::pic::filter),
    ("t", crate::tbl::filter),
    ("e", crate::eqn::filter),
];

/// Run the preprocessors that `letters` names, each with a letter of groff(1), on text for
/// the formatter. The second value is false when one of them has failed.
pub fn apply(
    letters: &str,
    context: &Context,
    name: &str,
    text: &str,
    err: &mut dyn Write,
) -> (String, bool) {
    let mut ascii = Vec::with_capacity(text.len());
    let mut others = BTreeSet::new();
    for c in text.chars() {
        if c.is_ascii() {
            ascii.push(c as u8);
        } else {
            let _ = write!(ascii, "\\[u{:04X}]", u32::from(c));
            others.insert(c);
        }
    }
    let mut documents = vec![Document {
        name: name.to_owned(),
        text: ascii,
    }];
    let mut fine = true;
    for (_, filter) in ORDER
        .iter()
        .filter(|(own, _)| own.contains(|c| letters.contains(c)))
    {
        fine &= filter(context, &mut documents, &mut Messages(&mut *err));
    }
    let made: String = documents.iter().map(|d| source::latin1(&d.text)).collect();
    if others.is_empty() {
        return (made, fine);
    }
    // The characters come back, since a document can have changed what `\` means. What the
    // document itself wrote in this way stays.
    let written = |text: &str| text.split_once(']').map(|(name, _)| name.to_owned());
    let own: HashSet<String> = text.split("\\[u").skip(1).filter_map(written).collect();
    let mut out = String::with_capacity(made.len());
    let mut rest = made.as_str();
    while let Some(at) = rest.find("\\[u") {
        let name = rest[at + 3..].split_once(']').map(|(name, _)| name);
        let code = name.and_then(|name| u32::from_str_radix(name, 16).ok());
        let back = code.and_then(char::from_u32).filter(|c| others.contains(c));
        out += &rest[..at];
        rest = &rest[at..];
        let length = match (back, name) {
            (Some(c), Some(name)) if !own.contains(name) => {
                out.push(c);
                name.len() + 4
            }
            _ => {
                out += "\\[u";
                3
            }
        };
        rest = &rest[length..];
    }
    (out + rest, fine)
}

/// The status when a preprocessor cannot go on, as the reference has it.
pub const FATAL: u8 = 3;

/// Run a preprocessor as a command. `change` gets the options and the documents, and
/// says what its status is, or why nothing can be done.
pub fn command(
    name: &'static str,
    synopsis: &str,
    help: &str,
    options: &[Spec],
    argv: impl Iterator<Item = OsString>,
    version: &str,
    change: impl FnOnce(&Parsed<'_>, &mut Vec<Document>) -> Result<u8, String>,
) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(name);
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, result) = bu_opt::getopt_partial(options, &args);
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(&format!("{synopsis}{help}"), 0),
            "version" => return diag.version(version, 0),
            _ => (),
        }
    }
    if let Err(error) = result {
        source::option_error(name, synopsis, &error);
        return FAILURE.into();
    }
    let input = [OsStr::new("-")];
    let files = match &parsed.operands[..] {
        [] => &input,
        files => files,
    };
    let mut documents = Vec::new();
    let mut missing = None;
    for file in files {
        match source::read(file, &[]) {
            Ok(text) => documents.push(Document {
                name: if *file == "-" {
                    "-".into()
                } else {
                    source::name_of(file)
                },
                text,
            }),
            Err(e) => {
                let (file, reason) = (file.to_string_lossy(), bu_diag::file_error(&e));
                missing = Some(format!("can't open '{file}': {reason}"));
                break;
            }
        }
    }
    let status = match change(&parsed, &mut documents) {
        Ok(status) => status,
        Err(reason) => {
            let _ = writeln!(io::stderr(), "{name}: error: {reason}");
            return FAILURE.into();
        }
    };
    let mut out = Vec::new();
    for document in documents {
        // What is not for the formatter has no name.
        if !document.name.is_empty() {
            out.extend_from_slice(format!(".lf 1 {}\n", document.name).as_bytes());
        }
        out.extend_from_slice(&document.text);
    }
    let sent = crate::output::send(&out);
    if let Some(reason) = missing {
        let _ = writeln!(io::stderr(), "{name}: fatal error: {reason}");
        return FATAL.into();
    }
    diag.finish(sent, status)
}
