//! The command line.
use crate::input::Form;
use crate::modules::{values, whole};
use crate::object::Object;
use crate::print::{Colors, Style};
use crate::read;
use crate::trials::Trials;
use crate::value::Value;
use std::ffi::{OsStr, OsString};
use std::io::IsTerminal;
use std::path::Path;

const HELP: &str = "\
Usage: jq [OPTION]... FILTER [FILE]...
       jq [OPTION]... --args FILTER [STRING]...
       jq [OPTION]... --jsonargs FILTER [JSON]...
Give each JSON value of the files, or of standard input, to a filter, and write
the results. The filter . gives each value as it is. jq(1) describes all others.

Input:
  -n, --null-input          run the filter once, with null as its input
  -R, --raw-input           take each line as a string
  -s, --slurp               make one array of all inputs; with -R, one string
      --stream              take values apart into paths and leaves
      --stream-errors       the same, and an error in the text is a value too
      --seq                 read and write a record separator before each value
Output:
  -c, --compact-output      write each result on one line
  -r, --raw-output          write strings as they are, without quotes
  -j, --join-output         the same, without a newline after each result
      --raw-output0         the same, with a NUL after each result
  -a, --ascii-output        write only ASCII, and escapes for the rest
  -S, --sort-keys           sort the names in each object
      --tab                 indent with tabs
      --indent N            indent with N spaces, up to 7
  -C, --color-output        color the results; JQ_COLORS sets the colors
  -M, --monochrome-output   never color them
      --unbuffered          write each result at once
Filter:
  -f, --from-file           FILTER is the name of a file that holds it
  -L DIRECTORY              look for modules there
      --arg NAME VALUE      set $NAME to a string
      --argjson NAME JSON   set $NAME to a JSON value
      --slurpfile NAME FILE set $NAME to an array of the values in a file
      --rawfile NAME FILE   set $NAME to the text of a file
      --args                all that follows are strings for $ARGS.positional
      --jsonargs            the same, as JSON values
Other:
  -e, --exit-status         end with 1 if the last result is false or null,
                            and with 4 if there is none
  -h, --help                show this help and end
  -V, --version             show the version and end
      --build-configuration show what this jq was built for, and end
      --run-tests [FILE] [--skip N] [--take N]
                            run the tests in a file: each is a filter, its
                            input, and its results, a line each
  --                        all that follows are no options
";

/// What this program was built for, which is also in $JQ_BUILD_CONFIGURATION.
pub fn build() -> String {
    use std::env::consts::{ARCH, OS};
    format!("Wonderland {}, {ARCH}-{OS}", env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Newline,
    Nul,
    Nothing,
}
/// What the words after the filter are.
#[derive(Clone, Copy)]
enum Words {
    Files,
    Strings,
    Values,
}

pub struct Options {
    pub program: Option<OsString>,
    pub from_file: bool,
    pub files: Vec<OsString>,
    pub null: bool,
    pub form: Form,
    pub slurp: bool,
    pub records: bool,
    pub stream_errors: bool,
    pub raw: bool,
    pub ending: Ending,
    pub style: Style,
    pub unbuffered: bool,
    pub exit_status: bool,
    pub search: Vec<String>,
    pub named: Object,
    pub positional: Value,
    pub trials: Option<Trials>,
}

/// Tell what is wrong with the command line.
fn wrong(message: &str) -> u8 {
    bu_sys::eprintln!("jq: {message}\nTry 'jq --help' or 'man jq' for more information.");
    2
}

fn json(word: &OsStr, option: &str) -> Result<Value, u8> {
    let message = || wrong(&format!("invalid JSON text passed to --{option}"));
    let text = word.to_string_lossy();
    // The parser of the language takes some words that are not JSON, as the original does.
    read::parse(&text).map_err(|_| message())
}

/// The parameters of an option, which are whole words.
fn two(
    words: &mut impl Iterator<Item = OsString>,
    option: &str,
    what: &str,
) -> Result<(String, OsString), u8> {
    match (words.next(), words.next()) {
        (Some(name), Some(value)) => Ok((name.to_string_lossy().into_owned(), value)),
        _ => Err(wrong(&format!(
            "--{option} takes two parameters (e.g. --{option} varname {what})"
        ))),
    }
}

/// The number that a word begins with, as in C.
fn number(word: &OsStr) -> i64 {
    let word = word.to_string_lossy();
    let word = word.trim_start();
    let digits = word.strip_prefix(['-', '+']).unwrap_or(word);
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    let number = digits[..end].parse().unwrap_or(if end > 0 { i64::MAX } else { 0 });
    if word.starts_with('-') {
        -number
    } else {
        number
    }
}

/// Read the command line. If the program is not to go on, this gives its status.
pub fn read(arguments: Vec<OsString>) -> Result<Options, u8> {
    let mut options = Options {
        program: None,
        from_file: false,
        files: Vec::new(),
        null: false,
        form: Form::Json,
        slurp: false,
        records: false,
        stream_errors: false,
        raw: false,
        ending: Ending::Newline,
        style: Style { indent: Some(b"  ".to_vec()), ..Default::default() },
        unbuffered: false,
        exit_status: false,
        search: Vec::new(),
        named: Object::default(),
        positional: Value::Null,
        trials: None,
    };
    let mut lines = false;
    let mut events = false;
    let mut colors = None;
    let mut positional = Vec::new();
    let mut after = Words::Files;
    let mut ended = false;
    let mut words = arguments.into_iter();
    while let Some(word) = words.next() {
        let bytes = word.as_encoded_bytes();
        // A filter can begin with a minus sign, but not with one before a letter.
        let option = matches!(bytes, [b'-', next, ..] if *next == b'-' || next.is_ascii_alphabetic());
        if ended || !option {
            match after {
                _ if options.program.is_none() => options.program = Some(word),
                Words::Files => options.files.push(word),
                Words::Strings => positional.push(word.as_encoded_bytes().into()),
                Words::Values => positional.push(json(&word, "jsonargs")?),
            }
            continue;
        }
        let text = word.to_string_lossy();
        let Some(long) = text.strip_prefix("--") else {
            for (at, letter) in text.char_indices().skip(1) {
                // No letter counts twice in one word.
                if text[1..at].contains(letter) {
                    return Err(wrong(&format!("Unknown option {text}")));
                }
                match letter {
                    'n' => options.null = true,
                    'R' => lines = true,
                    's' => options.slurp = true,
                    'c' => options.style.indent = None,
                    'r' => options.raw = true,
                    'j' => (options.raw, options.ending) = (true, Ending::Nothing),
                    'a' => options.style.ascii = true,
                    'S' => options.style.sorted = true,
                    'C' => colors = Some(true),
                    'M' => colors = Some(false),
                    'e' => options.exit_status = true,
                    'f' => options.from_file = true,
                    'h' => return help(),
                    'V' => return version(),
                    'L' if at == 1 => {
                        let rest = &bytes[at + 1..];
                        let path = match rest.is_empty() {
                            false => String::from_utf8_lossy(rest).into_owned(),
                            true => match words.next() {
                                Some(path) => path.to_string_lossy().into_owned(),
                                None => {
                                    return Err(wrong(
                                        "-L takes a parameter: (e.g. -L /search/path or \
                                         -L/search/path)",
                                    ));
                                }
                            },
                        };
                        options.search.push(match path.as_str() {
                            path if path.starts_with("~/") || path.starts_with("$ORIGIN/") => {
                                path.into()
                            }
                            path => whole(Path::new(path)).to_string_lossy().into_owned(),
                        });
                        break;
                    }
                    _ => return Err(wrong(&format!("Unknown option {text}"))),
                }
            }
            continue;
        };
        match long {
            "" => ended = true,
            "null-input" => options.null = true,
            "raw-input" => lines = true,
            "slurp" => options.slurp = true,
            "stream" => events = true,
            "stream-errors" => (events, options.stream_errors) = (true, true),
            "seq" => options.records = true,
            "compact-output" => options.style.indent = None,
            "raw-output" => options.raw = true,
            "join-output" => (options.raw, options.ending) = (true, Ending::Nothing),
            "raw-output0" => (options.raw, options.ending) = (true, Ending::Nul),
            "ascii-output" => options.style.ascii = true,
            "sort-keys" => options.style.sorted = true,
            "tab" => options.style.indent = Some(b"\t".to_vec()),
            "indent" => {
                let Some(count) = words.next() else {
                    return Err(wrong("--indent takes one parameter"));
                };
                let count = number(&count);
                if !(-1..=7).contains(&count) {
                    return Err(wrong("--indent takes a number between -1 and 7"));
                }
                let count = usize::try_from(count).unwrap_or(0);
                options.style.indent = (count > 0).then(|| vec![b' '; count]);
            }
            "color-output" => colors = Some(true),
            "monochrome-output" => colors = Some(false),
            "unbuffered" => options.unbuffered = true,
            "exit-status" => options.exit_status = true,
            "from-file" => options.from_file = true,
            "arg" => {
                let (name, value) = two(&mut words, long, "value")?;
                set(&mut options.named, name, value.as_encoded_bytes().into());
            }
            "argjson" => {
                let (name, value) = two(&mut words, long, "text")?;
                set(&mut options.named, name, json(&value, long)?);
            }
            "slurpfile" | "rawfile" => {
                let (name, path) = two(&mut words, long, "filename")?;
                let shown = path.to_string_lossy();
                let failed = |reason: String| {
                    bu_sys::eprintln!("jq: Bad JSON in --{long} {name} {shown}: {reason}");
                    2
                };
                let text = std::fs::read(&path).map_err(|error| {
                    let reason = bu_sys::errno::reason(&error);
                    failed(format!("Could not open {shown}: {reason}"))
                })?;
                let value = match long {
                    "rawfile" => text[..].into(),
                    _ => values(&text).map_err(failed)?,
                };
                set(&mut options.named, name, value);
            }
            "args" => after = Words::Strings,
            "jsonargs" => after = Words::Values,
            "help" => return help(),
            "version" => return version(),
            "run-tests" => {
                // All that follows is for the tests.
                let trials = options.trials.insert(Trials::default());
                while let Some(word) = words.next() {
                    let limit = match word.to_str() {
                        Some(limit @ ("--skip" | "--take")) => limit,
                        _ => {
                            trials.file = Some(word);
                            continue;
                        }
                    };
                    let Some(count) = words.next() else {
                        return Err(wrong(&format!("{limit} takes one parameter")));
                    };
                    // One below 0 is as none.
                    let count = usize::try_from(number(&count)).ok();
                    match limit {
                        "--skip" => trials.skip = count.unwrap_or(0),
                        _ => trials.take = count,
                    }
                }
            }
            "build-configuration" => {
                bu_sys::println!("{}", build());
                return Err(0);
            }
            _ => return Err(wrong(&format!("Unknown option {text}"))),
        }
    }
    if options.program.is_none() && options.trials.is_none() && (options.from_file || std::io::stdin().is_terminal()) {
        return Err(wrong("a filter is needed"));
    }
    if options.search.is_empty() {
        let usual = ["~/.jq", "$ORIGIN/../lib/jq", "$ORIGIN/../lib"];
        options.search = usual.map(String::from).to_vec();
    }
    options.positional = positional.into();
    options.form = match (lines, events) {
        (true, _) => Form::Lines,
        (_, true) => Form::Events,
        _ => Form::Json,
    };
    let own = std::env::var_os("JQ_COLORS").map(|text| Colors::read(text.as_encoded_bytes()));
    if let Some(None) = own {
        bu_sys::eprintln!("Failed to set $JQ_COLORS");
    }
    let plain = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    if colors.unwrap_or_else(|| !plain && std::io::stdout().is_terminal()) {
        options.style.colors = Some(own.flatten().unwrap_or_default());
    }
    Ok(options)
}

/// The first value of a name stays.
fn set(named: &mut Object, name: String, value: Value) {
    if named.get(name.as_bytes()).is_none() {
        named.insert(name.into(), value);
    }
}

fn help() -> Result<Options, u8> {
    let version = env!("CARGO_PKG_VERSION");
    bu_sys::print!("{HELP}\njq (Wonderland) {version}\n");
    Err(0)
}
fn version() -> Result<Options, u8> {
    // Scripts take the number out of this line. Our name and version are at the end of the help.
    bu_sys::println!("jq-1.7");
    Err(0)
}
