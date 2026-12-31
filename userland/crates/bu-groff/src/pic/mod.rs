//! pic(1): pictures in the language of Kernighan, "PIC, A Graphics Language for
//! Typesetting", with the additions of groff, as roff or TeX.
mod draw;
mod lex;
mod roff;
mod run;
mod svg;
mod tex;

use crate::filters::{Context, Document};
use draw::View;
use run::Picture;
use std::{ffi::OsString, io::Write, process::ExitCode};

/// Why a picture is given up.
#[derive(Clone, Debug)]
pub struct Failure {
    text: String,
}
impl From<&str> for Failure {
    fn from(text: &str) -> Failure {
        String::from(text).into()
    }
}
impl From<String> for Failure {
    fn from(text: String) -> Failure {
        Failure { text }
    }
}

/// How far .PS < FILE goes, when each file names the next.
const FILES: usize = 100;
/// No file of a picture is larger.
const LARGEST: usize = 64 << 20;

/// What lasts from one picture to the next.
#[derive(Debug)]
pub struct Pic {
    variables: std::collections::HashMap<String, f64>,
    macros: lex::Macros,
    seed: u64,
    /// What print wrote.
    messages: Vec<u8>,
    /// Whether the next statement may follow without a separator.
    free: bool,
    unsafer: bool,
    /// The files that the document may name.
    reach: bu_roff::Reach,
    old: bool,
    plain: bool,
    /// For a web page.
    web: bool,
    tex: Option<Tex>,
    failed: bool,
    /// Whether a file of `.PS <` is missing.
    missing: bool,
    /// The file that the messages name.
    shown: String,
    /// How many files of `.PS <` are open.
    files: usize,
}

#[derive(Clone, Copy, Debug)]
struct Tex {
    compatible: bool,
    zero: bool,
}

/// Whether a line is one of the picture's requests, and what follows it.
fn request<'a>(line: &'a [u8], name: &str, old: bool) -> Option<&'a [u8]> {
    let rest = line.strip_prefix(b".")?.strip_prefix(name.as_bytes())?;
    (old || matches!(rest.first(), None | Some(b' '))).then_some(rest)
}

fn trimmed(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

impl Pic {
    fn new() -> Pic {
        Pic {
            variables: run::VARIABLES
                .iter()
                .map(|(name, usual, _)| ((*name).into(), *usual))
                .collect(),
            macros: lex::Macros::new(),
            seed: 0x5851_f42d_4c95_7f2d,
            messages: Vec::new(),
            free: false,
            unsafer: false,
            reach: bu_roff::Reach::Any,
            old: false,
            plain: false,
            web: false,
            tex: None,
            failed: false,
            missing: false,
            shown: String::new(),
            files: 0,
        }
    }

    /// The next random number from 0 up to 1.
    fn random(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 11) as f64 / (1u64 << 53) as f64
    }

    fn file(&self, name: &[u8]) -> Result<Vec<u8>, Failure> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::OsStr::from_bytes(name);
        let shown = String::from_utf8_lossy(name);
        let cannot =
            |e: std::io::Error| format!("can't open '{shown}': {}", bu_diag::file_error(&e));
        let text = self.reach.read(path.as_ref(), &[]).map_err(cannot)?;
        match text.len() > LARGEST {
            true => Err(format!("'{shown}' is too large").into()),
            false => Ok(text),
        }
    }

    fn shell(&mut self, body: &[u8]) -> Result<(), Failure> {
        use std::os::unix::ffi::OsStrExt;

        let body = std::ffi::OsStr::from_bytes(body);
        let result = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(body)
            .status();
        result
            .map(drop)
            .map_err(|e| format!("can't run sh: {}", bu_diag::file_error(&e)).into())
    }

    /// Set the pictures of one document.
    fn document(&mut self, name: &str, text: &[u8], err: &mut dyn Write) -> Vec<u8> {
        self.shown = if name == "-" {
            "<standard input>"
        } else {
            name
        }
        .into();
        let mut out = Vec::with_capacity(text.len());
        let whole = text;
        let lines: Vec<(usize, usize)> = spans(whole);
        let (mut at, mut number) = (0, 0);
        if self.files == 0 && self.tex.is_none() {
            // Documents may use pictures without a macro package.
            for name in ["PS", "PE", "PF", "PY"] {
                out.extend_from_slice(
                    format!(".if !d {name} \\{{\\\n.de {name}\n..\n.\\}}\n").as_bytes(),
                );
            }
            out.extend_from_slice(b".lf 1\n");
        }
        while let Some(&(from, to)) = lines.get(at) {
            let line = trimmed(&whole[from..to]);
            (at, number) = (at + 1, number + 1);
            let Some(rest) = request(line, "PS", self.old) else {
                if let Some(rest) = request(line, "lf", false) {
                    if let Some((n, name)) = crate::source::place(&String::from_utf8_lossy(rest)) {
                        number = n.saturating_sub(1);
                        self.shown = name.map_or(std::mem::take(&mut self.shown), Into::into);
                    }
                }
                out.extend_from_slice(&whole[from..to]);
                out.push(b'\n');
                continue;
            };
            let arguments = rest.trim_ascii();
            if let Some(file) = arguments.strip_prefix(b"<") {
                let text = match self.files >= FILES {
                    true => Err("too many files name one another".into()),
                    false => self.file(file.trim_ascii()),
                };
                let here = self.shown.clone();
                match text {
                    Ok(text) => {
                        self.files += 1;
                        let inner = String::from_utf8_lossy(file.trim_ascii()).into_owned();
                        out.extend_from_slice(format!(".lf 1 {inner}\n").as_bytes());
                        out.extend_from_slice(&self.document(&inner, &text, err));
                        self.files -= 1;
                        self.shown = here;
                        out.extend_from_slice(
                            format!(".lf {} {}\n", number + 1, self.name()).as_bytes(),
                        );
                    }
                    Err(failure) => {
                        self.complain(err, number, &failure);
                        self.missing = true;
                    }
                }
                continue;
            }
            let ends = |&(from, to): &(usize, usize)| {
                let line = trimmed(&whole[from..to]);
                ["PE", "PF", "PY"]
                    .iter()
                    .any(|name| request(line, name, self.old).is_some())
            };
            let (length, end) = match lines[at..].iter().position(ends) {
                Some(length) => (length, lines[at + length]),
                None => {
                    let failed = self.failed;
                    self.complain(err, number, &"end of file before .PE, .PF, or .PY".into());
                    self.failed = failed;
                    (lines.len() - at, (whole.len(), whole.len()))
                }
            };
            let body = whole[(to + 1).min(end.0)..end.0].to_vec();
            let last = trimmed(&whole[end.0..end.1]).to_vec();
            let result = self.picture(&body, number + 1, arguments, &last);
            let _ = err.write_all(&std::mem::take(&mut self.messages));
            match result {
                Ok(picture) => out.extend_from_slice(&picture),
                Err(failure) => {
                    self.complain(err, number, &failure);
                }
            }
            (at, number) = (at + length + 1, number + length + 1);
            if self.tex.is_none() {
                out.extend_from_slice(format!(".lf {}\n", number + 1).as_bytes());
            }
        }
        out
    }

    /// The name of the document for `.lf`.
    fn name(&self) -> &str {
        match &*self.shown {
            "<standard input>" => "-",
            name => name,
        }
    }

    fn complain(&mut self, err: &mut dyn Write, line: usize, failure: &Failure) {
        self.failed = true;
        let _ = writeln!(err, "pic:{}:{line}: error: {}", self.shown, failure.text);
    }

    fn picture(
        &mut self,
        body: &[u8],
        line: usize,
        arguments: &[u8],
        last: &[u8],
    ) -> Result<Vec<u8>, Failure> {
        let limits: Vec<f64> = String::from_utf8_lossy(arguments)
            .split_whitespace()
            .take(2)
            .filter_map(|n| n.trim_end_matches(['i', 'I']).parse().ok())
            .collect();
        let tex = self.tex;
        let plain = self.plain;
        self.free = false;
        let commands = tex.is_none_or(|tex| tex.compatible);
        let input = lex::Input::new(body, line, !commands, self.reach.clone());
        let run::Done {
            items,
            bounds,
            name: figure,
        } = Picture::new(self, input).run();
        let known = |name: &str| self.variables.get(name).copied().unwrap_or_default();
        let Some((low, high)) = bounds else {
            return Ok(Vec::new());
        };
        let mut factor = 1.0 / known("scale");
        let (width, height) = ((high.0 - low.0).abs(), (high.1 - low.1).abs());
        if let Some(wanted) = limits.first().filter(|n| **n > 0.0 && width > 0.0) {
            factor = wanted / width;
        }
        if let Some(most) = limits.get(1).filter(|n| **n > 0.0 && height > 0.0) {
            if limits[0] <= 0.0 || height * factor > *most {
                factor = most / height;
            }
        }
        for (size, most) in [(width, known("maxpswid")), (height, known("maxpsht"))] {
            if most > 0.0 && size * factor > most {
                factor = most / size;
            }
        }
        let (width, height) = (width * factor, height * factor);
        if !(factor.is_finite()
            && width.is_finite()
            && height.is_finite()
            && width.max(height) < 1e4)
        {
            return Err("the picture has no size that can be drawn".into());
        }
        let view = View {
            left: low.0,
            top: high.1,
            factor,
        };
        if let Some(tex) = tex {
            let mut paper = tex::Tex::new(tex.compatible, tex.zero);
            paper.begin(&figure, width);
            draw::items(&mut paper, &items, view);
            paper.end(height);
            return Ok(paper.out);
        }
        let mut paper = roff::Roff::new(plain);
        let mut out = format!(".PS {height:.3}i {width:.3}i").into_bytes();
        if !arguments.is_empty() {
            out.push(b' ');
            out.extend_from_slice(arguments);
        }
        out.push(b'\n');
        if self.web {
            let mut paper = svg::Svg::new();
            paper.begin(width, height);
            draw::items(&mut paper, &items, view);
            paper.end();
            out.extend_from_slice(&paper.out);
        } else {
            paper.begin(width);
            draw::items(&mut paper, &items, view);
            paper.end(request(last, "PE", self.old).map(|_| height));
            out.extend_from_slice(&paper.out);
        }
        if request(last, "PE", false).is_none() && last.starts_with(b".PE") {
            // The name of the macro may touch what follows, as -C allows.
            out.extend_from_slice(b".PE ");
            out.extend_from_slice(&last[3..]);
        } else {
            out.extend_from_slice(last);
        }
        out.push(b'\n');
        Ok(out)
    }
}

/// Where each line is.
fn spans(text: &[u8]) -> Vec<(usize, usize)> {
    let mut all = Vec::new();
    let mut from = 0;
    // The last line counts also when it has no end.
    for line in text.split_inclusive(|c| *c == b'\n') {
        let end = from + line.len();
        all.push((from, end - usize::from(line.ends_with(b"\n"))));
        from = end;
    }
    all
}

/// Set the pictures of documents, as groff's -p does.
pub fn filter(context: &Context, documents: &mut Vec<Document>, err: &mut dyn Write) -> bool {
    let mut pic = Pic::new();
    pic.old = context.old;
    pic.unsafer = context.unsafer;
    pic.reach = context.reach.clone();
    pic.web = context.device == bu_roff::Device::Html;
    run_all(pic, documents, err) == 0
}

/// Draw the pictures of documents, and say what the status is.
fn run_all(mut pic: Pic, documents: &mut [Document], err: &mut dyn Write) -> u8 {
    for document in documents {
        let has = document
            .text
            .split(|c| *c == b'\n')
            .any(|l| request(l, "PS", pic.old).is_some());
        if has {
            document.text = pic.document(&document.name, &document.text, err);
        }
        if pic.tex.is_some() {
            document.name.clear();
        }
    }
    match (pic.missing, pic.failed) {
        (true, _) => crate::filters::FATAL,
        (_, failed) => u8::from(failed),
    }
}

const SYNOPSIS: &str = "\
usage: pic [-CnSU] [FILE...]
usage: pic -t [-cCSUz] [FILE...]
usage: pic {-v | --version}
usage: pic --help
";
const HELP: &str = "
Turn the pictures between .PS and .PE in each FILE, or standard input, into roff or TeX.

  -c                  write for TeX as tpic does, where .ps sets the thickness of lines
  -C                  know .PS and .PE whatever character follows them
  -n                  use no drawing commands that only groff has
  -S                  run no commands of the document; this is usual
  -t                  write for TeX
  -U                  run the commands that the document gives to sh
  -z                  with -t, make dots of lines without a length
  -v, --version       show the version and exit
      --help          show this help and exit
";

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    use bu_opt::{Arg::*, Spec};
    const OPTIONS: &[Spec] = &[
        Spec::short_only("c", 'c'),
        Spec::short_only("C", 'C'),
        Spec::short_only("D", 'D'),
        Spec::short_only("n", 'n'),
        Spec::short_only("S", 'S'),
        Spec::short_only("t", 't'),
        Spec::short_value("T", 'T'),
        Spec::short_only("U", 'U'),
        Spec::short_only("z", 'z'),
        Spec::new("version", Some('v'), Flag),
        Spec::new("help", None, Flag),
    ];
    crate::filters::command(
        "pic",
        SYNOPSIS,
        HELP,
        OPTIONS,
        argv,
        version,
        |parsed, documents| {
            let has = |name: &str| parsed.options.iter().any(|o| o.name == name);
            let mut pic = Pic::new();
            pic.old = has("C");
            pic.plain = has("n");
            pic.unsafer = crate::source::is_unsafer(&parsed.options);
            if has("t") || has("c") {
                pic.tex = Some(Tex {
                    compatible: has("c"),
                    zero: has("z"),
                });
            }
            let mut err = std::io::stderr();
            Ok(run_all(pic, documents, &mut bu_roff::Messages(&mut err)))
        },
    )
}
