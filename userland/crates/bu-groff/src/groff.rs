//! groff(1): the front end, which runs the preprocessors, the formatter, and a
//! device's driver on documents. All of them run in this one process.
use crate::{
    filters::{self, Context, Document},
    grohtml, gropdf, grops, grotty,
    output::{self, Converted, FATAL},
    source,
    troff::{self, Plan},
};
use bu_diag::{Diagnostics, FAILURE};
use bu_opt::{Arg::*, OptionValue, Parsed, Spec};
use bu_roff::{Device, Messages, Reach};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    process::{Command, ExitCode, Stdio},
};

const NAME: &str = "groff";
const SYNOPSIS: &str = "\
usage: groff [-abcCeEgGijklNpRsStUVXzZ] [-d STRING=TEXT] [-D ENCODING] [-f FAMILY] [-F FOLDER]
             [-I FOLDER] [-K ENCODING] [-L ARGUMENT] [-m PACKAGE] [-M FOLDER] [-n PAGE]
             [-o PAGES] [-P ARGUMENT] [-r REGISTER=NUMBER] [-T DEVICE] [-w KIND] [-W KIND]
             [FILE...]
usage: groff {-v | --version}
usage: groff {-h | --help}
";
const HELP: &str = "
Format each FILE, or standard input, for a printer, a terminal, or a browser.

  -a                  write a plain text approximation of the pages
  -c                  use no colors
  -d STRING=TEXT      define a string, whose name may have one letter without =
  -D ENCODING         read a file that does not say what it is in this encoding; as -k
  -e                  set equations first, which .EQ and .EN enclose (eqn)
  -E                  give no messages of the formatter's own
  -f FAMILY           set text in this family of fonts, such as H
  -i                  read standard input after the files
  -I FOLDER           look for files in FOLDER before the current one
  -k                  read UTF-8, or the encoding that a file declares (preconv)
  -K ENCODING         read files in this encoding; as -k
  -l                  send the output to the printer
  -L ARGUMENT         give this argument to lpr with -l
  -m PACKAGE          load a package of macros, such as man or mdoc
  -M FOLDER           look for packages in FOLDER
  -n PAGE             number the first page PAGE
  -N                  allow no new line inside the delimiters of an equation
  -o PAGES            print only these pages, such as 1,4-6
  -p                  draw pictures first, which .PS and .PE enclose (pic)
  -P ARGUMENT         give this argument to the driver of the device
  -r REGISTER=NUMBER  set a register, whose name may have one letter without =
  -R                  look references up first (refer)
  -s                  read the files that .so names first (soelim)
  -S                  run no commands and write no files, as is usual
  -t                  lay out tables first, which .TS and .TE enclose (tbl)
  -T DEVICE           format for ps, pdf, html, utf8, latin1, or ascii
  -U                  allow a document to run commands and write files
  -V                  show the commands that do the same, and run nothing
  -w KIND, -W KIND    give warnings of this kind, or none; w is every kind
  -z                  report errors and print nothing
  -Z                  write what the driver would read
  -v, --version       show the version and exit
  -h, --help          show this help and exit
";
const OPTIONS: &[Spec] = &[
    Spec::short_only("a", 'a'),
    Spec::short_only("b", 'b'),
    Spec::short_only("c", 'c'),
    Spec::short_only("C", 'C'),
    Spec::short_only("e", 'e'),
    Spec::short_only("E", 'E'),
    Spec::short_only("g", 'g'),
    Spec::short_only("G", 'G'),
    Spec::short_only("i", 'i'),
    Spec::short_only("j", 'j'),
    Spec::short_only("k", 'k'),
    Spec::short_only("l", 'l'),
    Spec::short_only("N", 'N'),
    Spec::short_only("p", 'p'),
    Spec::short_only("R", 'R'),
    Spec::short_only("s", 's'),
    Spec::short_only("S", 'S'),
    Spec::short_only("t", 't'),
    Spec::short_only("U", 'U'),
    Spec::short_only("V", 'V'),
    Spec::short_only("X", 'X'),
    Spec::short_only("z", 'z'),
    Spec::short_only("Z", 'Z'),
    Spec::short_value("d", 'd'),
    Spec::short_value("D", 'D'),
    Spec::short_value("f", 'f'),
    Spec::short_value("F", 'F'),
    Spec::short_value("I", 'I'),
    Spec::short_value("K", 'K'),
    Spec::short_value("L", 'L'),
    Spec::short_value("m", 'm'),
    Spec::short_value("M", 'M'),
    Spec::short_value("n", 'n'),
    Spec::short_value("o", 'o'),
    Spec::short_value("P", 'P'),
    Spec::short_value("r", 'r'),
    Spec::short_value("T", 'T'),
    Spec::short_value("w", 'w'),
    Spec::short_value("W", 'W'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", Some('h'), Flag),
];

/// A word as a shell would read it.
fn shown(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:=,+@%".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// What the device's driver is called.
fn driver(device: Device) -> &'static str {
    match device {
        Device::Ps => "grops",
        Device::Pdf => "gropdf",
        Device::Html => "post-grohtml",
        _ => "grotty",
    }
}

struct Options<'a> {
    parsed: &'a Parsed<'a>,
}

impl<'a> Options<'a> {
    fn has(&self, names: &str) -> bool {
        let mut options = self.parsed.options.iter();
        options.any(|o| o.name.len() == 1 && names.contains(o.name))
    }

    fn values(&self, name: &'a str) -> impl Iterator<Item = &'a OsStr> + '_ {
        let options = self.parsed.options.iter().filter(move |o| o.name == name);
        options.filter_map(|o| o.value)
    }

    fn texts(&self, name: &'a str) -> Vec<String> {
        self.values(name)
            .map(|v| v.to_string_lossy().into_owned())
            .collect()
    }
}

/// The commands that do the same, as -V shows them.
fn pipeline(options: &Options<'_>, device: Device) -> String {
    let mut stages: Vec<Vec<String>> = Vec::new();
    let has = |names: &str| options.has(names);
    let mut stage = |name: &str, words: Vec<String>| {
        stages.push([vec![name.to_owned()], words].concat());
    };
    let with = |letter: &str, values: Vec<String>| -> Vec<String> {
        values
            .into_iter()
            .map(|v| format!("-{letter}{v}"))
            .collect()
    };
    let old = || {
        if has("C") {
            vec!["-C".to_owned()]
        } else {
            vec![]
        }
    };
    let folders = with("I", options.texts("I"));
    let packages = with("M", options.texts("M"));
    if has("kKD") {
        stage(
            "preconv",
            [with("e", options.texts("K")), with("D", options.texts("D"))].concat(),
        );
    }
    if has("sI") {
        stage("soelim", [folders.clone(), old()].concat());
    }
    if has("R") {
        stage("refer", old());
    }
    if has("G") {
        stage("grap", [packages.clone(), old()].concat());
    }
    if has("j") {
        stage("chem", vec![]);
    }
    let leave = if source::is_unsafer(&options.parsed.options) {
        vec!["-U".to_owned()]
    } else {
        vec![]
    };
    if has("pGj") {
        stage("pic", [old(), leave.clone()].concat());
    }
    if has("t") {
        stage("tbl", old());
    }
    if has("e") {
        let single = if has("N") { vec!["-N".into()] } else { vec![] };
        let name = format!("-T{}", device.name());
        stage(
            "eqn",
            [packages.clone(), single, old(), vec![name]].concat(),
        );
    }
    let mut words = leave;
    for option in &options.parsed.options {
        let value = option.value.unwrap_or_default().to_string_lossy();
        if matches!(
            option.name,
            "a" | "b"
                | "c"
                | "C"
                | "d"
                | "E"
                | "f"
                | "I"
                | "m"
                | "M"
                | "n"
                | "o"
                | "r"
                | "w"
                | "W"
                | "z"
        ) {
            words.push(format!("-{}{value}", option.name));
        }
    }
    words.push(format!("-T{}", device.name()));
    stage("troff", words);
    let mut files: Vec<String> = options
        .parsed
        .operands
        .iter()
        .map(|f| f.to_string_lossy().into_owned())
        .collect();
    if has("i") {
        files.push("-".into());
    }
    if let Some(first) = stages.first_mut() {
        first.append(&mut files);
    }
    if !has("azZ") {
        let mut words = vec![driver(device).to_owned()];
        if device == Device::Ps || device == Device::Pdf {
            words.extend(folders);
        }
        words.extend(options.texts("P"));
        stages.push(words);
        if has("lL") && has("l") {
            stages.push([vec!["lpr".to_owned()], options.texts("L")].concat());
        }
    }
    let show = |words: Vec<String>| {
        let words: Vec<String> = words.iter().map(|w| shown(w)).collect();
        words.join(" ")
    };
    stages.into_iter().map(show).collect::<Vec<_>>().join(" | ")
}

/// Give the output of the formatter to the device's driver.
fn drive(
    context: &Context,
    output: Vec<u8>,
    arguments: &[OsString],
    send: impl FnOnce(&[u8]) -> ExitCode,
) -> ExitCode {
    let name = driver(context.device);
    let (options, synopsis) = match context.device {
        Device::Ps => (grops::OPTIONS, grops::SYNOPSIS),
        Device::Pdf => (gropdf::OPTIONS, gropdf::SYNOPSIS),
        Device::Html => (grohtml::OPTIONS, grohtml::SYNOPSIS),
        _ => (grotty::OPTIONS, grotty::SYNOPSIS),
    };
    let (parsed, result) = bu_opt::getopt_partial(options, arguments);
    if let Err(error) = result {
        source::option_error(name, synopsis, &error);
        return FAILURE.into();
    }
    if output.is_empty() {
        return send(&output);
    }
    output::finish(name, convert(context, &parsed.options, output), send)
}

/// What the device's driver makes of the output of the formatter.
pub fn convert(
    context: &Context,
    options: &[OptionValue<'_>],
    output: Vec<u8>,
) -> Result<Converted, String> {
    let input = [("<standard input>".to_owned(), output)];
    match context.device {
        Device::Ps => {
            let mut plan = grops::plan(options)?;
            plan.reach = context.reach.clone();
            grops::convert(plan, &input)
        }
        Device::Pdf => {
            let mut plan = gropdf::plan(options)?;
            plan.reach = context.reach.clone();
            plan.unsafer = context.unsafer;
            gropdf::convert(plan, &input)
        }
        Device::Html => {
            let mut plan = grohtml::plan(options)?;
            plan.stranger = context.reach.is_strict();
            grohtml::convert(plan, &input)
        }
        _ => grotty::convert(grotty::plan(options), &input),
    }
}

/// The same for man(1): a document for the device that -T calls `name`, or nothing after
/// an error, which `err` gets.
pub fn document(
    name: &str,
    output: Vec<u8>,
    reach: &Reach,
    err: &mut dyn Write,
) -> Option<Vec<u8>> {
    let device = Device::named(name)?;
    let context = Context {
        device,
        reach: reach.clone(),
        ..Context::default()
    };
    let strict = || OptionValue {
        name: "x",
        value: None,
    };
    let options = if name == "xhtml" {
        vec![strict(), strict()]
    } else {
        Vec::new()
    };
    let (document, errors) = match convert(&context, &options, output) {
        Ok((document, errors)) => (Some(document), errors),
        Err(reason) => (None, vec![reason]),
    };
    for error in errors {
        let _ = writeln!(Messages(&mut *err), "{}:{error}", driver(device));
    }
    document
}

/// Give a document to a program, such as lpr for the printer.
fn give(program: &str, document: &[u8], arguments: &[&OsStr]) -> io::Result<()> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::piped())
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(document)?;
    }
    if child.wait()?.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{program} failed")))
    }
}

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(NAME);
    let mut args: Vec<_> = argv.skip(1).collect();
    // Options of every run come from here.
    if let Ok(more) = std::env::var("GROFF_OPTIONS") {
        args.splice(0..0, more.split_whitespace().map(OsString::from));
    }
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
    if let Err(error) = bu_sys::outlive_reader() {
        return diag.error(error, 1);
    }
    let fatal = |reason: &str| {
        let _ = writeln!(io::stderr(), "{NAME}: fatal error: {reason}");
        ExitCode::from(FATAL)
    };
    let device = match troff::device(&parsed) {
        Ok(device) => device,
        Err(name) => {
            return fatal(&format!(
                "cannot load 'DESC' description file for device '{name}'"
            ))
        }
    };
    let options = Options { parsed: &parsed };
    if options.has("V") {
        let line = pipeline(&options, device) + "\n";
        return diag.finish(bu_sys::stdout().write_all(line.as_bytes()), 0);
    }
    for (option, program) in [("G", "grap"), ("g", "grn"), ("j", "chem")] {
        if options.has(option) {
            return fatal(&format!(
                "couldn't exec {program}: No such file or directory"
            ));
        }
    }
    let mut plan = match Plan::new(&parsed, device) {
        Ok(plan) => plan,
        Err(status) => return status,
    };
    let shown = options.has("X");
    let driven = !options.has("aZX");
    plan.settings.intermediate = !plan.settings.approximate;
    let mut files = parsed.operands.clone();
    if files.is_empty() || plan.stdin_last {
        files.push(OsStr::new("-"));
    }
    let mut documents = Vec::new();
    let mut missing = None;
    for file in files {
        match source::read(file, &plan.folders) {
            Ok(text) => documents.push(Document {
                name: source::name_of(file),
                text,
            }),
            Err(e) => {
                let (name, reason) = (file.to_string_lossy(), bu_diag::file_error(&e));
                missing = Some(format!("can't open '{name}': {reason}"));
                break;
            }
        }
    }
    let context = Context {
        device,
        folders: plan.folders.clone(),
        single: options.has("N"),
        old: options.has("C"),
        unsafer: plan.settings.unsafer,
        encoding: options.texts("K").pop(),
        fallback: options.texts("D").pop(),
        reach: Reach::Any,
    };
    // The formatter sets the tables of a terminal itself, but not from before their equations.
    plan.settings.tables = options.has("t") && device.is_terminal() && !options.has("e");
    let tables = plan.settings.tables;
    let stages = filters::ORDER
        .iter()
        .filter(|(letters, _)| options.has(letters) && !(tables && *letters == "t"));
    let mut complete = true;
    for (_, filter) in stages {
        complete &= filter(&context, &mut documents, &mut Messages(&mut io::stderr()));
    }
    plan.settings.truncated = missing.is_some();
    let documents: Vec<(String, String)> = documents
        .into_iter()
        .map(|d| (d.name, source::latin1(&d.text)))
        .collect();
    let (output, formatted) = plan.format(&documents);
    complete &= formatted && missing.is_none();
    let status = if complete { 0 } else { FAILURE };
    let status = if plan.silent {
        status.into()
    } else if shown {
        match give("gxditview", &output, &[OsStr::new("-")]) {
            Ok(()) => status.into(),
            Err(e) => fatal(&format!(
                "couldn't exec gxditview: {}",
                bu_diag::file_error(&e)
            )),
        }
    } else if !driven {
        diag.finish(output::send(&output), status)
    } else {
        let arguments: Vec<OsString> = options
            .values("I")
            .filter(|_| matches!(device, Device::Ps | Device::Pdf))
            .flat_map(|v| [OsString::from("-I"), v.to_owned()])
            .chain(
                options
                    .values("T")
                    .last()
                    .filter(|name| *name == "xhtml")
                    .map(|_| "-xx".into()),
            )
            .chain(options.values("P").map(OsStr::to_owned))
            .collect();
        drive(&context, output, &arguments, |document| {
            let sent = if options.has("l") {
                give("lpr", document, &options.values("L").collect::<Vec<_>>())
            } else {
                output::send(document)
            };
            diag.finish(sent, status)
        })
    };
    if let Some(reason) = missing {
        return source::fatal(&reason);
    }
    status
}
