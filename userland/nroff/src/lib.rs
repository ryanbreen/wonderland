//! nroff(1): format documents for a terminal.
#![forbid(unsafe_code)]
use bu_diag::{Diagnostics, FAILURE, TROUBLE};
use bu_groff::{
    filters::{self, Context},
    source,
};
use bu_opt::{Arg::*, Parsed, Spec};
use bu_roff::{Device, Settings, Terminal};
use std::{
    env,
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::{Command, ExitCode, Stdio},
    thread,
};

const NAME: &str = "nroff";
const SYNOPSIS: &str = "\
usage: nroff [-bcehikpqstzCERSUV] [-d STRING=TEXT] [-K ENCODING] [-m PACKAGE] [-n PAGE]
             [-o PAGES] [-P OPTION] [-r REGISTER=NUMBER] [-T DEVICE] [FILE...]
usage: nroff {-v | --version}
usage: nroff --help
";
const HELP: &str = "
Format each FILE, or standard input, for a terminal.

  -man                format manual pages that use the man macros
  -mdoc               format manual pages that use the mdoc macros
  -mandoc             format manual pages of both kinds
  -c                  overstrike instead of using terminal control sequences
  -d STRING=TEXT      define a string, whose name may have one letter without =
  -h                  use tabs for wide spaces
  -i                  read standard input after the files
  -k, -K ENCODING     read UTF-8, or the encoding a file declares, else ENCODING
  -m PACKAGE          load another package of macros, a file PACKAGE.tmac
  -M FOLDER           look for packages in FOLDER
  -n PAGE             number the first page PAGE
  -o PAGES            print only these pages, such as 1,4-6
  -P OPTION           -c, -h, or -i (slanted instead of underlined text)
  -p                  draw pictures, which .PS and .PE enclose
  -R                  run refer first, where needed
  -r REGISTER=NUMBER  set a register, whose name may have one letter without =
  -t                  lay out tables, which .TS and .TE enclose
  -T DEVICE           print utf8, latin1, or ascii
  -U                  allow a document to run commands and write files
  -V                  show the equivalent groff command and exit
  -w KIND, -W KIND    give warnings of this kind, or none; w is every kind
  -z                  report errors and print nothing
  -v, --version       show the version and exit
      --help          show this help and exit
";
const OPTIONS: &[Spec] = &[
    Spec::short_only("c", 'c'),
    Spec::short_value("d", 'd'),
    Spec::short_only("h", 'h'),
    Spec::short_only("i", 'i'),
    Spec::short_only("k", 'k'),
    Spec::short_value("K", 'K'),
    Spec::short_value("m", 'm'),
    Spec::short_value("M", 'M'),
    Spec::short_value("n", 'n'),
    Spec::short_value("o", 'o'),
    Spec::short_value("P", 'P'),
    Spec::short_only("p", 'p'),
    Spec::short_only("t", 't'),
    Spec::short_only("R", 'R'),
    Spec::short_value("r", 'r'),
    Spec::short_value("T", 'T'),
    Spec::short_only("U", 'U'),
    Spec::short_only("V", 'V'),
    Spec::short_value("w", 'w'),
    Spec::short_value("W", 'W'),
    Spec::short_only("z", 'z'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", None, Flag),
    // These choose behavior this formatter always has, or lacks nothing by
    // ignoring, such as safer mode.
    Spec::short_only("b", 'b'),
    Spec::short_only("e", 'e'),
    Spec::short_only("q", 'q'),
    Spec::short_only("s", 's'),
    Spec::short_only("C", 'C'),
    Spec::short_only("E", 'E'),
    Spec::short_only("S", 'S'),
];

/// The macros that call for refer, which is a program of its own.
const REFERENCES: [&str; 2] = [".[", ".R1"];

fn usage(reason: &str) -> ExitCode {
    let _ = writeln!(io::stderr(), "{NAME}: usage error: {reason}");
    TROUBLE.into()
}

/// Report an option error in nroff's words.
fn option_error(error: &OsStr) -> ExitCode {
    let text = error.to_string_lossy();
    if let Some(option) = text.strip_prefix("option requires an argument -- '") {
        return usage(&format!("option '-{option} requires an argument"));
    }
    let status = usage(&match text.strip_prefix("invalid option -- '") {
        Some(option) => format!("invalid option '-{option}"),
        None => text.replace("unrecognized option", "invalid option"),
    });
    let _ = io::stderr().write_all(SYNOPSIS.as_bytes());
    status
}

/// The device: -T, then GROFF_TYPESETTER, then the locale's character set.
fn device(parsed: &Parsed<'_>) -> Device {
    let named = |name: &OsStr| match name.as_bytes() {
        b"utf8" => Some(Device::Utf8),
        b"latin1" => Some(Device::Latin1),
        b"ascii" => Some(Device::Ascii),
        _ => None,
    };
    let given = parsed.options.iter().rev().find(|o| o.name == "T");
    if let Some(device) = given.and_then(|o| o.value).and_then(named) {
        return device;
    }
    if let Some(device) = env::var_os("GROFF_TYPESETTER").as_deref().and_then(named) {
        return device;
    }
    let locale = ["LC_ALL", "LC_CTYPE", "LANG", "LESSCHARSET"]
        .iter()
        .filter_map(env::var_os)
        .find(|v| !v.is_empty())
        .map(|v| v.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if locale.contains("utf-8") || locale.contains("utf8") {
        Device::Utf8
    } else if locale.contains("8859-1") || locale.contains("latin1") {
        Device::Latin1
    } else {
        Device::Ascii
    }
}

/// The groff command that does the same.
fn equivalent(parsed: &Parsed<'_>, device: Device) -> Vec<u8> {
    let mut line = format!("groff -T{} -mtty-char", device.name()).into_bytes();
    for option in &parsed.options {
        let word = match option.name {
            "V" | "T" | "e" | "q" | "s" => continue,
            "c" => " -c -P-c".to_owned(),
            "h" => " -P-h".to_owned(),
            name => format!(" -{name}"),
        };
        line.extend_from_slice(word.as_bytes());
        if let Some(value) = option.value {
            // Only the options whose value is often attached stay so.
            if !matches!(option.name, "m" | "r" | "P") {
                line.push(b' ');
            }
            line.extend_from_slice(value.as_bytes());
        }
    }
    for file in &parsed.operands {
        line.push(b' ');
        line.extend_from_slice(file.as_bytes());
    }
    line.push(b'\n');
    line
}

/// Give `text` to a preprocessor and take what it writes.
fn filter(program: &str, text: Vec<u8>) -> io::Result<Vec<u8>> {
    let mut child = Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    // The program may write before it has read everything.
    let writer = thread::spawn(move || input.write_all(&text));
    let output = child.wait_with_output()?;
    let _ = writer.join();
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(io::Error::other(output.status.to_string()))
    }
}

/// A document's characters. Without -k or -K each byte is a Latin-1 one, and
/// those that Latin-1 has no character for are left out, as the reference does.
fn decode(text: &[u8], detect: bool, fallback: Option<&str>) -> String {
    if !detect {
        return source::latin1(text);
    }
    bu_man::encoding::detect(text, fallback.unwrap_or("ISO-8859-1"))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(NAME);
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, result) = bu_opt::getopt_partial(OPTIONS, &args);
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(&format!("{SYNOPSIS}{HELP}"), 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => (),
        }
    }
    if let Err(error) = result {
        return option_error(&error);
    }
    if let Err(error) = bu_sys::outlive_reader() {
        return diag.error(error, 1);
    }
    let device = device(&parsed);
    let has = |name: &str| parsed.options.iter().any(|o| o.name == name);
    if has("V") {
        return diag.finish(bu_sys::stdout().write_all(&equivalent(&parsed, device)), 0);
    }
    let mut settings = Settings {
        device,
        terminal: Terminal {
            overstrike: has("c") || env::var_os("GROFF_NO_SGR").is_some(),
            tabs: has("h"),
            ..Terminal::default()
        },
        tables: has("t"),
        unsafer: source::is_unsafer(&parsed.options),
        ..Settings::default()
    };
    let context = Context {
        device,
        unsafer: settings.unsafer,
        ..Context::default()
    };
    let mut fine = true;
    let given = parsed.options.iter().filter(|o| o.name == "M");
    let given = given.map(|o| o.value.unwrap_or_default().into());
    let packages = source::macro_folders(given.collect());
    let mut fallback = None;
    for option in &parsed.options {
        let value = option.value.unwrap_or_default().to_string_lossy();
        match option.name {
            "K" => fallback = Some(value.into_owned()),
            "m" => {
                if let Err(reason) = source::package(&mut settings, &value, &packages) {
                    return source::fatal(&reason);
                }
            }
            "n" => match value.parse() {
                Ok(page) => settings.first_page = Some(page),
                Err(_) => return usage(&format!("invalid page number '{value}'")),
            },
            "o" => match source::pages(&value) {
                Some(list) => settings.pages.extend(list),
                None => return usage(&format!("invalid page list '{value}'")),
            },
            "P" => {
                let letters = value.strip_prefix('-').unwrap_or("").chars();
                letters.for_each(|c| _ = settings.terminal.set(c));
            }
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
    let mut files = parsed.operands.clone();
    if files.is_empty() || has("i") {
        files.push(OsStr::new("-"));
    }
    let detect = has("k") || fallback.is_some();
    let mut documents = Vec::new();
    // A file that cannot be read stops the formatter when it gets there.
    let mut missing = None;
    for file in files {
        let mut text = match source::read(file, &[]) {
            Ok(text) => text,
            Err(e) => {
                missing = Some(format!(
                    "can't open '{}': {}",
                    file.to_string_lossy(),
                    bu_diag::file_error(&e)
                ));
                break;
            }
        };
        let needed = text
            .split(|&b| b == b'\n')
            .any(|line| REFERENCES.iter().any(|m| line.starts_with(m.as_bytes())));
        if has("R") && needed {
            text = match filter("refer", text) {
                Ok(text) => text,
                Err(e) => {
                    let reason = bu_diag::file_error(&e);
                    return diag.error(format!("cannot run refer: {reason}"), FAILURE);
                }
            };
        }
        let name = source::name_of(file);
        let mut text = decode(&text, detect, fallback.as_deref());
        if has("p") {
            let (made, all) = filters::apply("p", &context, &name, &text, &mut io::stderr());
            text = made;
            fine &= all;
        }
        documents.push((name, text));
    }
    settings.truncated = missing.is_some();
    let (output, complete) = if missing.is_some() && documents.is_empty() {
        (vec![], true)
    } else if has("E") {
        bu_roff::nroff(&settings, &documents, &mut io::sink())
    } else {
        bu_roff::nroff(&settings, &documents, &mut bu_sys::messages().lock())
    };
    if !has("z") {
        if let Err(e) = bu_sys::stdout().write_all(&output) {
            return diag.finish(Err(e), FAILURE);
        }
    }
    if let Some(reason) = missing {
        return source::fatal(&reason);
    }
    if complete && fine {
        ExitCode::SUCCESS
    } else {
        FAILURE.into()
    }
}
