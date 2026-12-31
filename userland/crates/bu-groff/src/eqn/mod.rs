//! eqn(1): equations in the language of Kernighan and Cherry, "Typesetting
//! Mathematics: User's Guide", with the additions of groff, as roff or MathML.
//! The layout follows the rules of appendix G of Knuth's "The TeXbook".
pub(crate) mod mathml;
mod parse;
mod typeset;

use crate::filters::{Context, Document};
use bu_roff::Device;
use parse::{Kind, Parser};
use std::{collections::HashMap, ffi::OsString, io::Write, process::ExitCode, rc::Rc};

/// What eqn's `set` changes, mostly in hundredths of an em, with its usual value.
const PARAMETERS: &[(&str, i64)] = &[
    ("minimum_size", 5),
    ("fat_offset", 4),
    ("over_hang", 0),
    ("accent_width", 31),
    ("delimiter_factor", 900),
    ("delimiter_shortfall", 50),
    ("null_delimiter_space", 12),
    ("script_space", 5),
    ("thin_space", 17),
    ("medium_space", 22),
    ("thick_space", 28),
    ("x_height", 45),
    ("axis_height", 26),
    ("default_rule_thickness", 4),
    ("num1", 70),
    ("num2", 40),
    ("denom1", 70),
    ("denom2", 36),
    ("sup1", 42),
    ("sup2", 37),
    ("sup3", 28),
    ("sub1", 20),
    ("sub2", 23),
    ("sup_drop", 38),
    ("sub_drop", 5),
    ("big_op_spacing1", 11),
    ("big_op_spacing2", 17),
    ("big_op_spacing3", 20),
    ("big_op_spacing4", 60),
    ("big_op_spacing5", 10),
    ("baseline_sep", 140),
    ("shift_down", 26),
    ("column_sep", 100),
    ("matrix_side_sep", 17),
    ("draw_lines", 0),
    ("body_height", 85),
    ("body_depth", 35),
    ("nroff", 0),
];

/// Words that stand for other input from the start.
const WORDS: &[(&str, &str)] = &[
    ("+-", r"\[+-]"),
    ("->", r"\[->]"),
    ("<-", r"\[<-]"),
    ("<<", r"\[<<]"),
    (">>", r"\[>>]"),
    ("!=", r"\[!=]"),
    ("==", r"\[==]"),
    ("approx", r#"type "relation" "\[~=]""#),
    ("inf", r"\[if]"),
    ("partial", r"\[pd]"),
    ("half", "{ 1 smallover 2 }"),
    ("prime", r"\[fm]"),
    ("times", r"\[mu]"),
    ("del", r"\[gr]"),
    ("grad", r"\[gr]"),
    ("cdot", r#"type "binary" \[md]"#),
    ("cdots", r"{ \[md] \[md] \[md] }"),
    ("ldots", "{ . . . }"),
    ("...", "{ . . . }"),
    ("dollar", "$"),
    ("nothing", r#""""#),
    ("sum", r#"{ type "operator" vcenter size +5 \[*S] }"#),
    ("prod", r#"{ type "operator" vcenter size +5 \[*P] }"#),
    ("union", r#"{ type "operator" vcenter size +5 \[cu] }"#),
    ("inter", r#"{ type "operator" vcenter size +5 \[ca] }"#),
    ("int", r#"{ type "operator" vcenter size +8 \[is] }"#),
    ("dot", r#"accent { "\fR\[a.]\fP" }"#),
    ("dotdot", r#"accent { "\fR\[ad]\fP" }"#),
    ("hat", r#"accent { roman "^" }"#),
    ("tilde", r#"accent { "~" }"#),
    ("vec", r#"accent { up 52 "\s[\En[.ps]u/2u]\[->]\s0" }"#),
    ("dyad", r#"accent { up 52 "\s[\En[.ps]u/2u]\[<>]\s0" }"#),
    ("utilde", r#"uaccent { down 75 "~" }"#),
];

const OPERATORS: &str = "sin cos tan sinh cosh tanh arc log ln exp det max min lim Re Im";

const GREEK: &str = "alpha a beta b chi x delta d epsilon e eta y gamma g iota i kappa k \
                     lambda l mu m nu n omega w omicron o phi f pi p psi q rho r sigma s \
                     tau t theta h upsilon u xi c zeta z";

/// A word that stands for other input.
#[derive(Clone, Debug)]
struct Macro {
    body: Rc<str>,
    /// It may be called with arguments.
    called: bool,
}

/// What the language has at some place of the input.
#[derive(Clone, Debug)]
pub struct State {
    parameters: HashMap<&'static str, i64>,
    macros: HashMap<String, Macro>,
    /// Keywords that the document took the meaning from.
    undefined: Vec<String>,
    kinds: HashMap<String, Kind>,
    /// Characters that are set as letters, or as the rest, unlike the usual ones.
    letters: HashMap<String, bool>,
    /// The fonts for letters, for the rest, and for `bold`.
    fonts: [String; 3],
    size: Option<String>,
    script_change: Option<i64>,
    once: bool,
    delimiters: Option<(char, char)>,
    delimited: bool,
    /// Whether the option -d gave the delimiters.
    fixed: bool,
    markup: bool,
    /// It goes into a web page by way of the formatter.
    web: bool,
    single: bool,
    old: bool,
    /// The files that the document may name.
    reach: bu_roff::Reach,
}

impl State {
    fn new(device: &str) -> Self {
        let mut macros = HashMap::new();
        let mut add = |name: &str, body: &str| {
            let body = body.into();
            macros.insert(name.to_owned(), Macro { body, called: true });
        };
        WORDS.iter().for_each(|(name, body)| add(name, body));
        for name in OPERATORS.split(' ') {
            add(name, &format!("{{ type \"operator\" roman \"{name}\" }}"));
        }
        for name in ["and", "for", "if"] {
            add(name, &format!("roman \"{name}\""));
        }
        let greek: Vec<_> = GREEK.split_whitespace().collect();
        for pair in greek.chunks(2) {
            let (name, letter) = (pair[0], pair[1]);
            add(name, &format!(r"\[*{letter}]"));
            let capital = format!(r"\[*{}]", letter.to_uppercase());
            let (first, rest) = name.split_at(1);
            add(&format!("{}{rest}", first.to_uppercase()), &capital);
            add(&name.to_uppercase(), &capital);
        }
        let mut kinds = HashMap::new();
        for (kind, members) in [
            (Kind::Binary, r"* \[pl] \[mi] \[mu] \[+-]"),
            (
                Kind::Relation,
                r"< > \[eq] \[<=] \[>=] \[->] \[<-] \[<<] \[>>] \[==] \[!=] \[~=]",
            ),
            (Kind::Opening, "{ ( ["),
            (Kind::Closing, "} ) ]"),
            (Kind::Punctuation, ", ; : ."),
            (Kind::Suppress, "^ ~"),
        ] {
            kinds.extend(members.split(' ').map(|c| (c.to_owned(), kind)));
        }

        let mut parameters: HashMap<_, _> = PARAMETERS.iter().copied().collect();
        let markup = device == "MathML";
        let tty = matches!(device, "utf8" | "latin1" | "ascii" | "cp1047");

        parameters.insert("nroff", tty.into());
        parameters.insert("draw_lines", (!tty).into());
        if !markup {
            let body = r#""\s[\En[.ps]u*13u/10u]\v'12M'\[if]\v'-12M'\s0""#;
            if !tty {
                let body = body.into();
                macros.insert("inf".into(), Macro { body, called: true });
            }
        }
        Self {
            parameters,
            macros,
            undefined: Vec::new(),
            kinds,
            letters: HashMap::new(),
            fonts: ["I".into(), "R".into(), "B".into()],
            size: None,
            script_change: None,
            once: false,
            delimiters: None,
            delimited: false,
            fixed: false,
            markup,
            web: false,
            single: false,
            old: false,
            reach: bu_roff::Reach::Any,
        }
    }

    fn get(&self, name: &str) -> i64 {
        self.parameters.get(name).copied().unwrap_or(0)
    }
}

/// Whether a line is a request with this name, and what follows it.
fn request<'a>(line: &'a str, name: &str, old: bool) -> Option<&'a str> {
    let rest = line.strip_prefix('.')?.strip_prefix(name)?;
    (old || rest.is_empty() || rest.starts_with(' ')).then_some(rest)
}

/// An equation on a line of its own in a web page. The arguments of `.EQ` say where it
/// stands and what its number is.
fn displayed(markup: &str, arguments: &str) -> String {
    let (kind, label) = match arguments.trim().split_once(' ') {
        Some((kind @ ("L" | "I" | "C"), label)) => (kind, label.trim()),
        None if matches!(arguments.trim(), "L" | "I" | "C") => (arguments.trim(), ""),
        _ => ("C", arguments.trim()),
    };
    let align = match kind {
        "L" => "",
        "I" => "margin-left:9%;",
        _ => "text-align:center;",
    };
    let markup = markup.replacen("<math>", "<math display=\"block\">", 1);
    let mut label = label
        .trim_matches('"')
        .replace('&', "&amp;")
        .replace('<', "&lt;");
    if !label.is_empty() {
        label = format!(
            "<span style=\"float:right\">{}</span>",
            label.replace('\\', "&#92;")
        );
    }
    format!(
        ".br\n.output x X devtag:.block <div style=\"{align}margin:.5em 0\">{label}{markup}</div>"
    )
}

/// One run of eqn over its files.
struct Eqn<'a> {
    state: State,
    err: &'a mut dyn Write,
    /// Whether an equation was wrong.
    failed: bool,
    /// Whether one had no end.
    open: bool,
}

impl Eqn<'_> {
    fn complain(&mut self, file: &str, line: usize, what: &str) {
        self.failed = true;
        let file = if file == "-" {
            "<standard input>"
        } else {
            file
        };
        let _ = writeln!(self.err, "eqn:{file}:{line}: error: {what}");
    }

    /// The roff or the markup of an equation, and whether there is one.
    fn equation(
        &mut self,
        text: &str,
        file: &str,
        line: usize,
        first: usize,
    ) -> Option<typeset::Set> {
        let mut parser = Parser::new(&mut self.state, text);
        let parsed = parser.parse();
        let at = line + parser.line();
        for note in std::mem::take(&mut parser.notes) {
            self.complain(file, at, &note);
        }
        match parsed {
            Err(what) => {
                self.complain(file, at, &what);
                None
            }
            Ok(None) => None,
            Ok(Some(tree)) if self.state.markup => Some(typeset::Set {
                before: String::new(),
                text: match self.state.web {
                    // The formatter hands it to the driver as it is.
                    true => mathml::write(&self.state, &tree)
                        .replace('\\', "&#92;")
                        .replace('\n', " "),
                    false => mathml::write(&self.state, &tree),
                },
                next: first,
            }),
            Ok(Some(tree)) => Some(typeset::set(&self.state, &tree, first)),
        }
    }

    fn document(&mut self, name: &str, text: &str) -> String {
        let mut out = String::new();
        let mut lines = text.split('\n').enumerate().peekable();
        let ended = text.ends_with('\n') || text.is_empty();
        let mut set = false;
        let mut name = name.to_owned();
        // What there is to add to an index for the number of its line.
        let mut shift = 1;
        while let Some((at, line)) = lines.next() {
            if lines.peek().is_none() && ended && line.is_empty() {
                break;
            }
            if let Some((number, file)) = request(line, "lf", false).and_then(crate::source::place)
            {
                shift = number.wrapping_sub(at + 1);
                name = file.map_or(name, str::to_owned);
            }
            let here = at.wrapping_add(shift);
            if let Some(arguments) = request(line, "EQ", self.state.old) {
                out += line;
                out.push('\n');
                let mut body = String::new();
                let mut end = None;
                for (_, line) in lines.by_ref() {
                    if request(line, "EN", self.state.old).is_some() {
                        end = Some(line);
                        break;
                    }
                    if request(line, "EQ", self.state.old).is_some() {
                        self.complain(
                            &name,
                            here + 1,
                            "'.EQ' stands before the end of an equation",
                        );
                        continue;
                    }
                    body += line;
                    body.push('\n');
                }
                if end.is_none() {
                    self.complain(&name, here, "the equation has no '.EN'");
                    self.open = true;
                }
                let count = body.matches('\n').count();
                let equation = self.equation(&body, &name, here + 1, 0);
                if !self.state.markup {
                    let next = here + count + usize::from(equation.is_none());
                    if let Some(equation) = &equation {
                        out += &equation.before;
                    }
                    out += &format!(".lf {next}\n");
                }
                if let Some(equation) = equation {
                    set = true;
                    if self.state.web {
                        out += &displayed(&equation.text, arguments);
                    } else {
                        out += &equation.text;
                    }
                    out.push('\n');
                }
                out += end.unwrap_or(".EN");
                out.push('\n');
                continue;
            }
            let delimited = self.state.delimiters.filter(|_| self.state.delimited);
            let Some((left, right)) = delimited.filter(|(left, _)| line.contains(*left)) else {
                out += line;
                out.push('\n');
                continue;
            };
            // A line with equations inside, which may go on in the next lines.
            let mut whole = line.to_owned();
            let mut done = String::new();
            let mut before = String::new();
            let mut used = 0;
            let mut rest = 0;
            let mut end = at;
            while let Some(open) = whole[rest..].find(left).map(|i| i + rest) {
                done += &whole[rest..open];
                let start = open + left.len_utf8();
                let mut close = whole[start..].find(right);
                while close.is_none() && !self.state.single {
                    match lines.next_if(|(_, l)| request(l, "EQ", false).is_none()) {
                        Some((at, more)) => {
                            end = at;
                            whole.push('\n');
                            whole += more;
                        }
                        None => break,
                    }
                    close = whole[start..].find(right);
                }
                let Some(close) = close.map(|i| i + start) else {
                    self.complain(&name, here, &format!("'{left}' has no '{right}' after it"));
                    self.open = true;
                    rest = open;
                    break;
                };
                let text = whole[start..close].to_owned();
                if let Some(equation) = self.equation(&text, &name, here, used) {
                    used = equation.next;
                    before += &equation.before;
                    if self.state.web {
                        done += &format!("\\X\u{1}html:{}\u{1}", equation.text);
                    } else {
                        done += &equation.text;
                    }
                }
                rest = close + right.len_utf8();
                set = true;
            }

            done += &whole[rest..];
            out += &before;
            if !self.state.markup {
                out += &format!(".lf {here}\n");
            }
            out += &done;
            out.push('\n');
            if end > at && !self.state.markup {
                out += &format!(".lf {}\n", here + (end - at) + 1);
            }
        }
        if !ended {
            out.pop();
        }
        if set && !self.state.markup {
            let start = format!("{}.lf 1\n", typeset::MACROS);
            out.insert_str(0, &start);
        }
        out
    }
}

/// Set the equations of documents, as groff's -e does.
pub fn filter(context: &Context, documents: &mut Vec<Document>, err: &mut dyn Write) -> bool {
    let device = match context.device {
        Device::Html => "MathML",
        device => device.name(),
    };
    let mut state = State::new(device);
    state.web = state.markup;
    state.single = context.single;
    state.old = context.old;
    state.reach = context.reach.clone();
    // As for the command, an equation that is only wrong is no failure.
    let (_, ended) = run(state, documents, err);
    ended
}

/// Whether all was well, and whether each equation had an end.
fn run(state: State, documents: &mut [Document], err: &mut dyn Write) -> (bool, bool) {
    let mut eqn = Eqn {
        state,
        err,
        failed: false,
        open: false,
    };
    for document in documents {
        let text = crate::source::characters(&document.text);
        let has = text
            .lines()
            .any(|line| request(line, "EQ", eqn.state.old).is_some());
        if has || eqn.state.delimited {
            document.text = crate::source::bytes(&eqn.document(&document.name, &text));
        }
    }
    (!eqn.failed, !eqn.open)
}

mod command {
    use super::*;
    use bu_opt::{Arg::*, Spec};

    const SYNOPSIS: &str = "\
usage: eqn [-CNrR] [-d XY] [-f FONT] [-m SIZE] [-M FOLDER] [-p SMALLER] [-s SIZE] [-T DEVICE]
           [FILE...]
usage: eqn {-v | --version}
usage: eqn --help
";
    const NEQN: &str = "\
usage: neqn [-CNrR] [-d XY] [-f FONT] [-m SIZE] [-M FOLDER] [-p SMALLER] [-s SIZE] [-T DEVICE]
            [FILE...]
usage: neqn {-v | --version}
usage: neqn --help
";
    const HELP: &str = "
Set the equations between .EQ and .EN in each FILE, or standard input, as roff.

  -C                  know .EQ and .EN whatever character follows them
  -d XY               also set what stands between the characters X and Y
  -f FONT             set letters in FONT
  -m SIZE             never use type smaller than SIZE
  -M FOLDER           ignored: the definitions to begin with are built in
  -N                  let no equation between X and Y go past the end of its line
  -p SMALLER          make each script this many points smaller, and not 70% as large
  -r                  make only the first of the scripts of scripts smaller
  -R                  use nothing that depends on the device
  -s SIZE             set equations at SIZE
  -T DEVICE           write for this device, such as ps or utf8, or MathML
  -v, --version       show the version and exit
      --help          show this help and exit
";
    const OPTIONS: &[Spec] = &[
        Spec::short_only("C", 'C'),
        Spec::short_value("d", 'd'),
        Spec::short_value("D", 'D'),
        Spec::short_value("f", 'f'),
        Spec::short_value("m", 'm'),
        Spec::short_value("M", 'M'),
        Spec::short_only("N", 'N'),
        Spec::short_value("p", 'p'),
        Spec::short_only("r", 'r'),
        Spec::short_only("R", 'R'),
        Spec::short_value("s", 's'),
        Spec::short_value("T", 'T'),
        Spec::new("version", Some('v'), Flag),
        Spec::new("help", None, Flag),
    ];

    pub fn main(
        name: &'static str,
        argv: impl Iterator<Item = OsString>,
        version: &str,
    ) -> ExitCode {
        let (usual, synopsis) = if name == "neqn" {
            ("ascii", NEQN)
        } else {
            ("ps", SYNOPSIS)
        };
        crate::filters::command(
            name,
            synopsis,
            HELP,
            OPTIONS,
            argv,
            version,
            |parsed, documents| {
                let last = |name: &str| {
                    let mut options = parsed.options.iter().rev();
                    let option = options.find(|o| o.name == name)?;
                    Some(
                        option
                            .value
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned(),
                    )
                };
                let mut state = State::new(&last("T").unwrap_or_else(|| usual.into()));
                state.old = last("C").is_some();
                state.single = last("N").is_some();
                state.once = last("r").is_some();
                if let Some(font) = last("f") {
                    state.fonts[0] = font;
                }
                if let Some(pair) = last("d") {
                    let mut chars = pair.chars();
                    let (Some(left), Some(right), None) =
                        (chars.next(), chars.next(), chars.next())
                    else {
                        return Err("-d needs two characters".into());
                    };
                    state.delimiters = Some((left, right));
                    (state.delimited, state.fixed) = (true, true);
                }
                let number = |name: &str| match last(name).map(|n| n.parse::<i64>()) {
                    None => Ok(None),
                    Some(Ok(n)) if (0..=10_000).contains(&n) => Ok(Some(n)),
                    Some(_) => Err(format!("-{name} needs a number")),
                };
                if let Some(size) = number("m")? {
                    state.parameters.insert("minimum_size", size);
                }
                state.script_change = number("p")?;
                state.size = number("s")?.map(|size| size.to_string());
                // An equation that is only wrong is left out, and the others go on.
                let (_, closed) = run(state, documents, &mut std::io::stderr());
                Ok(if closed { 0 } else { crate::filters::FATAL })
            },
        )
    }
}

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    command::main("eqn", argv, version)
}

pub fn neqn(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    command::main("neqn", argv, version)
}
