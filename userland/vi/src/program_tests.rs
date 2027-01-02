//! Programs made from a seed out of pieces whose right indents are known: blocks, strings of each
//! kind that a language has, comments, patterns, shifts, texts up to a word, and other languages
//! within. Without the indents of its code, and with every byte of its texts, each of them has to
//! come back from = as it was made. PROGRAMS says how many each language gets, KIND names one
//! language, SEED is the number of one program, and PROGRAMS_KEPT a folder where they stay.
use crate::tests::{edit, press};

const KINDS: &[&str] = &[
    "awk",
    "c",
    "cmake",
    "cpp",
    "cs",
    "css",
    "dart",
    "go",
    "groovy",
    "html",
    "java",
    "javascript",
    "json",
    "kotlin",
    "less",
    "lisp",
    "lua",
    "make",
    "nginx",
    "perl",
    "php",
    "python",
    "rust",
    "scala",
    "scss",
    "sh",
    "sql",
    "svg",
    "swift",
    "terraform",
    "toml",
    "typescript",
    "vim",
    "xml",
    "yaml",
    "zig",
];

/// The same numbers in each run.
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Self {
        let mut dice = Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        for _ in 0..4 {
            dice.below(2);
        }
        dice
    }
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % most
    }
    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
    fn is(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}

/// A line of a program: how deep code is, or None where its blanks are data.
struct Line(Option<usize>, String);

/// Marks at the start of a line: its blanks are data although it is the first of its statement,
/// or it is code although it is not.
const DATA: char = '\u{1}';
const CODE: char = '\u{2}';
/// The same for each step that it is deeper than the statement.
const STEP: char = '\u{3}';

struct Maker {
    kind: &'static str,
    dice: Dice,
    lines: Vec<Line>,
    /// Backslashes take marks in the strings of this text of SQL.
    escapes: bool,
}

/// What can be in any text, as it looks like code.
const NOISE: &[&str] = &[
    "a",
    "b c",
    "{",
    "}",
    "(",
    ")",
    "[",
    "]",
    "\"",
    "'",
    "`",
    "if",
    "then",
    "else",
    "end",
    "begin",
    "do",
    "fi",
    "done",
    "case",
    "esac",
    "//",
    "/*",
    "*/",
    "#",
    "--",
    ";",
    ",",
    ":",
    "EOF",
    "<<EOF",
    "<<<X",
    "$",
    "${",
    "$(",
    "\"\"\"",
    "'''",
    "don't",
    "</div>",
    "<p>",
    "<!--",
    "]]",
    "[[",
    "é",
    "=",
    "<?",
    "?>",
    "function f() {",
    "/",
    "|",
    "&",
    "@",
    "endif",
    "r#\"",
    "+",
    "{{",
    "%",
    "~",
    "!",
    "q{",
];
const WORDS: &[&str] = &["a", "b", "count", "x1", "value"];

impl Maker {
    /// Some noise, and the same with a _ for each part that only looks like an end.
    fn parts(&mut self, extra: &[&str], not: &[&str]) -> (String, String) {
        for _ in 0..8 {
            let (mut text, mut bare) = (String::new(), String::new());
            for _ in 0..self.dice.below(5) {
                let own = !extra.is_empty() && self.dice.below(3) == 0;
                let part = self.dice.pick(if own { extra } else { NOISE });
                let blank = if self.dice.is(2) { " " } else { "" };
                text += &format!("{part}{blank}");
                bare += &format!("{}{blank}", if own { "_" } else { part });
            }
            if !not.iter().any(|not| bare.contains(not)) {
                return (text, bare);
            }
        }
        ("x".into(), "x".into())
    }
    /// Whether a text ends with this mark, and not before it.
    fn ends(bare: &str, end: &str) -> bool {
        format!("{bare}{end}").find(end) == Some(bare.len())
    }
    /// A line of noise without some texts, also not together with the end after it.
    fn noise(&mut self, extra: &[&str], not: &[&str], end: &str) -> String {
        let (text, bare) = self.parts(extra, not);
        if Self::ends(&bare, end) {
            text
        } else {
            text + " x"
        }
    }
    fn blanks(&mut self) -> &'static str {
        self.dice
            .pick(&["", " ", "  ", "   ", "\t", "      ", "        ", " \t "])
    }
    /// The same with more than one line at times, each with its own blanks.
    fn lines_of(&mut self, extra: &[&str], not: &[&str], end: &str) -> String {
        let (mut text, mut bare) = self.parts(extra, not);
        for _ in 0..[0, 0, 1, 2, 3][self.dice.below(5)] {
            let blanks = self.blanks();
            let (more, more_bare) = self.parts(extra, not);
            text += &format!("\n{blanks}{more}");
            bare += &format!("\n{blanks}{more_bare}");
        }
        if Self::ends(&bare, end) {
            text
        } else {
            text + " x"
        }
    }
    /// A text between two marks, with code in it: what starts that, and what ends it.
    fn holds(
        &mut self,
        marks: (&str, &str),
        code: (&str, &str),
        extra: &[&str],
        not: &[&str],
        lines: bool,
        deep: usize,
    ) -> String {
        let (start, end) = marks;
        let mut text = start.to_owned();
        for _ in 0..1 + self.dice.below(2) {
            text += &match lines {
                true => self.lines_of(extra, not, end),
                false => self.noise(extra, not, end),
            };
            if deep > 0 && self.dice.is(2) {
                let value = self.value(deep - 1);
                // The lines of a string can only be in one that has lines.
                let fits = lines || !value.contains('\n');
                let value = if fits { value } else { "a".into() };
                text += &format!("{}{value}{}", code.0, code.1);
            }
        }
        // Nothing before the end may look like it.
        let last = text.chars().last().unwrap();
        if text.len() > start.len() && end.starts_with(last) || "$%#@{\\".contains(last) {
            text += "_";
        }
        text + end
    }

    /// A value of the language.
    fn value(&mut self, deep: usize) -> String {
        let plain = self.dice.pick(WORDS).to_owned();
        let kind = self.dice.below(10);
        let short = &["\\\"", "\\\\", "\\n"][..];
        let single = &["\\'", "\\\\", "\\n"][..];
        match (self.kind, kind) {
            ("javascript" | "typescript", 0) => {
                format!("\"{}\"", self.noise(short, &["\""], "\""))
            }
            ("javascript" | "typescript", 1) => match deep {
                0 => plain,
                _ => {
                    let text = self.noise(single, &["'"], "");
                    format!(
                        "'{text}\\\n{}{}'",
                        self.blanks(),
                        self.noise(single, &["'"], "'")
                    )
                }
            },
            ("javascript" | "typescript", 2..=4) => {
                let tag = self.dice.pick(&["", "sql", "a.html", "css", "f()"]);
                let extra = &["\\`", "\\${", "\\\\", "$$ "];
                let text = self.holds(
                    ("`", "`"),
                    ("${", "}"),
                    extra,
                    &["`", "${", "$"],
                    true,
                    deep,
                );
                format!("{tag}{text}")
            }
            ("javascript" | "typescript", 5) => {
                let pattern = self.dice.pick(&[
                    "/[{]/g",
                    "/[\"'`]/",
                    "/\\//",
                    "/[/]{2}/i",
                    "/a\"b/",
                    "/\\{(/",
                    "/`/",
                ]);
                match deep {
                    0 => format!("s.replace({pattern}, '')"),
                    _ => format!("s.replace({pattern}, {})", self.value(deep - 1)),
                }
            }
            ("javascript" | "typescript", 6) => "(a + b) / 2 / c[1] / 3".into(),

            ("go", 0) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("go", 1..=3) => format!("`{}`", self.lines_of(&["\\"], &["`"], "`")),
            ("go", 4) => self.dice.pick(&["'\"'", "'`'", "'{'", "'\\''"]).into(),

            ("kotlin", 0 | 1) => {
                let extra = &["\\\"", "\\\\", "\\$"];
                self.holds(("\"", "\""), ("${", "}"), extra, &["\"", "$"], false, deep)
            }
            ("kotlin", 2 | 3) => {
                let end = self.dice.pick(&["\"\"\"", "\"\"\"\"", "\"\"\"\"\""]);
                let extra = &["\\", "\"b", "\"\"b"];
                let text = self.holds(
                    ("\"\"\"", "_\"\"\""),
                    ("${", "}"),
                    extra,
                    &["\"", "$"],
                    true,
                    deep,
                );
                text.strip_suffix("\"\"\"").unwrap().to_owned() + end
            }
            ("kotlin", 4) => {
                let extra = &["${a}", "$a", "\"b"];
                self.holds(
                    ("$$\"\"\"", "_\"\"\""),
                    ("$${", "}"),
                    extra,
                    &["\"", "$"],
                    true,
                    deep,
                )
            }
            ("scala", 0) => format!("\"{}\"", self.noise(&["\\\"", "${"], &["\""], "\"")),
            ("scala", 1) => {
                let id = self.dice.pick(&["s", "f", "raw"]);
                let text = self.holds(
                    ("\"", "\""),
                    ("${", "}"),
                    &["$$", "\\\\"],
                    &["\"", "$"],
                    false,
                    deep,
                );
                format!("{id}{text}")
            }
            ("scala", 2) => {
                let text = self.lines_of(&["\\", "${", "\"b"], &["\""], "_");
                format!("\"\"\"{text}_\"\"\"{}", self.dice.pick(&["", "\"", "\"\""]))
            }
            ("scala", 3) => {
                let extra = &["$$", "\\", "\"b"];
                let text = self.holds(
                    ("\"\"\"", "_\"\"\""),
                    ("${", "}"),
                    extra,
                    &["\"", "$"],
                    true,
                    deep,
                );
                format!("s{text}")
            }
            ("kotlin" | "scala", 5) => self.dice.pick(&["'\"'", "'{'", "'\\''", "'\\\"'"]).into(),

            ("swift", 0 | 1) => self.holds(("\"", "\""), ("\\(", ")"), short, &["\""], false, deep),
            ("swift", 2) => {
                let extra = &["\\\"", "\\\\", "\"b"];
                self.holds(
                    ("\"\"\"\n", "\n\"\"\""),
                    ("\\(", ")"),
                    extra,
                    &["\""],
                    true,
                    deep,
                )
            }
            ("swift", 3) => {
                let extra = &["\\(", "\\", "\"b"];
                self.holds(
                    ("#\"", "_\"#"),
                    ("\\#(", ")"),
                    extra,
                    &["\"", "#"],
                    false,
                    deep,
                )
            }
            ("swift", 4) => {
                let extra = &["\\(", "\\", "\"\"\" "];
                let marks = ("##\"\"\"\n", "\n\"\"\"##");
                self.holds(marks, ("\\##(", ")"), extra, &["#"], true, deep)
            }
            ("swift", 5) => {
                let text = self.lines_of(&["\\/"], &["/", "#"], "/#");
                format!("#/a{text}/#")
            }

            ("dart", 0) => self.holds(("\"", "\""), ("${", "}"), short, &["\"", "$"], false, deep),
            ("dart", 1) => self.holds(("'", "'"), ("${", "}"), single, &["'", "$"], false, deep),
            ("dart", 2) => {
                let extra = &["\\\"", "\"b"];
                let marks = ("\"\"\"", "_\"\"\"");
                self.holds(marks, ("${", "}"), extra, &["\"", "$"], true, deep)
            }
            ("dart", 3) => format!("r'''{}_'''", self.lines_of(&["\\", "${"], &["'"], "_")),
            ("dart", 4) => "r'\\'".into(),

            ("groovy", 0) => {
                self.holds(("\"", "\""), ("${", "}"), short, &["\"", "$"], false, deep)
            }
            ("groovy", 1) => format!("'''{}'''", self.lines_of(&["\\'", "${"], &["'"], "_")),
            ("groovy", 2) => {
                let extra = &["\\\"", "\"b"];
                let marks = ("\"\"\"", "_\"\"\"");
                self.holds(marks, ("${", "}"), extra, &["\"", "$"], true, deep)
            }
            ("groovy", 3) => {
                let extra = &["$$", "$/$ ", "\"b"];
                self.holds(("$/", "_/$"), ("${", "}"), extra, &["/", "$"], true, deep)
            }
            ("groovy", 4) => {
                let text = self.holds(
                    ("/", "/"),
                    ("${", "}"),
                    &["\\/"],
                    &["/", "$", "*"],
                    true,
                    deep,
                );
                match text == "//" {
                    true => "/a/".into(),
                    false => text,
                }
            }
            ("groovy", 5) => format!("'{}'", self.noise(single, &["'"], "'")),

            ("rust", 0..=2) => format!("\"{}\"", self.lines_of(short, &["\""], "\"")),
            ("rust", 3) => {
                let id = self.dice.pick(&["r", "br", "cr"]);
                format!(
                    "{id}##\"{}\"##",
                    self.lines_of(&["\\", "\"#"], &["\"", "#"], "\"##")
                )
            }
            ("rust", 4) => self
                .dice
                .pick(&[
                    "'\"'",
                    "('\\'','\"')",
                    "b'\"'",
                    "'{'",
                    "'\\\"'",
                    "f::<'a>(\"{\")",
                    "'é'",
                ])
                .into(),
            ("rust", 5) => "r\"\\\"".into(),

            ("zig", 0 | 1) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("zig", 2) => self.dice.pick(&["'\"'", "'{'", "'\\''", "@\"a {\""]).into(),

            ("css" | "less", 0 | 1) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("scss", 0 | 1) => {
                self.holds(("\"", "\""), ("#{", "}"), short, &["\"", "#"], false, deep)
            }
            ("css" | "scss" | "less", 2 | 3) => {
                let text = self.noise(single, &["'", "#"], "");
                let more = self.noise(single, &["'", "#"], "'");
                match deep {
                    0 => plain,
                    _ => format!("'{text}\\\n{}{more}'", self.blanks()),
                }
            }
            ("css" | "scss" | "less", 4) => "url(http://a/b;{)".into(),

            ("json", 0..=6) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("json", _) => self
                .dice
                .pick(&["1", "true", "[1, 2]", "{\"a\": \"}\"}"])
                .into(),

            ("php", 0 | 1) => {
                let code = self
                    .dice
                    .pick(&["{$a[\"k\"]}", "${\"b\"}", "{$a->f(\"}\")}", ""]);
                let text = self.lines_of(short, &["\"", "$", "{"], "\"");
                let more = self.lines_of(short, &["\"", "$", "{"], "\"");
                format!("\"{text}{code}{more}\"")
            }
            ("php", 2 | 3) => format!("'{}'", self.lines_of(single, &["'"], "'")),
            ("php", 4) => {
                let (start, end) = match self.dice.below(3) {
                    0 => ("<<<X", "X"),
                    1 => ("<<<'NOW'", "NOW"),
                    _ => ("<<< \"E_1\"", "E_1"),
                };
                let text = self.lines_of(&["\\"], &["X", "${", "$", "{"], "_");
                format!(
                    "f({start}\n{}{text}\n{}{end}, 1)",
                    self.blanks(),
                    self.blanks()
                )
            }
            ("php", 5) => self.dice.pick(&["1 << 2", "$a << X", "`ls \"`"]).into(),
            ("php", _) => format!("${plain}"),

            ("perl", 0) => format!("\"{}\"", self.lines_of(short, &["\"", "$", "@"], "\"")),
            ("perl", 1) => format!("'{}'", self.lines_of(single, &["'"], "'")),
            ("perl", 2) => {
                let not = &["{", "}", "$", "@"];
                let op = self.dice.pick(&["q", "qq", "q ", "qw"]);
                let (a, b) = (
                    self.lines_of(&["\\}"], not, "}"),
                    self.lines_of(&[], not, "}"),
                );
                format!("{op}{{{a}{{ {b} }}}}")
            }
            ("perl", 3) => {
                let mark = self.dice.pick(&["|", "!", "#", "'", "/"]);
                format!("q{mark}{}{mark}", self.lines_of(&[], &[mark], mark))
            }
            ("perl", 4) => self
                .dice
                .pick(&[
                    "join(',', split /[\"'{]/, $s)",
                    "$h{a} / 2 / $b",
                    "($a + 1) / 2 / 3",
                    "$s =~ m{^[\"'(]a{2}}x",
                    "$s =~ /don't {\\//i",
                    "{ y => 1, s => $l{y}, q => $h{s} }",
                    "$#a",
                    "$' . $\"",
                    "$a // /\"/",
                    "$main'x",
                ])
                .into(),
            ("perl", 5) => self
                .dice
                .pick(&[
                    "1 <<BITS",
                    "$a <<BITS",
                    "$a{b} <<BITS",
                    "(1 + 2) <<BITS",
                    "2 << 3",
                ])
                .into(),
            ("perl", _) => format!("${plain}"),

            ("sh", 0..=2) => {
                let extra = &["\\\"", "\\$", "\\`", "\\\\"];
                let not = &["\"", "`", "$"];
                let code = match self.dice.below(8) {
                    0 => ("$(f ", ")"),
                    1 => ("${a:-", "}"),
                    2 => ("`f ", "`"),
                    3 => ("$(case $a in b) echo ", ";; (c) g;; esac)"),
                    4 => ("$(cat <<E\n  don't ( \"\nE\necho ", ")"),
                    5 => ("$((1 << 2))$(f # don't \" (\n", ")"),
                    6 => ("$(echo $((1 << 2)); ((a = 1 << b)); ", ")"),
                    _ => ("${a#*'}'}${b:-it's}$(echo in case ", ")"),
                };
                // An accent in another one would end it.
                // In ${...} an apostrophe is a character here.
                let deep = if "`f ${a:-".contains(code.0) { 0 } else { deep };
                self.holds(("\"", "\""), code, extra, not, true, deep)
            }
            ("sh", 3 | 4) => format!("'{}'", self.lines_of(&["\\"], &["'"], "'")),
            ("sh", 5) => format!("$'{}'", self.lines_of(single, &["'"], "'")),
            ("sh", 6) => self
                .dice
                .pick(&[
                    "$((1 << 2))",
                    "${a#*\\'}",
                    "\\\"",
                    "a#b",
                    "${a//\"/\"/x}",
                    "$#",
                    "\\'",
                ])
                .into(),
            ("sh", _) => format!("${plain}"),

            ("lua", 0) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("lua", 1) => match deep {
                0 => plain,
                _ => {
                    let text = self.noise(single, &["'"], "");
                    let more = self.noise(single, &["'"], "'");
                    let mark = self.dice.pick(&["\\", "\\z"]);
                    format!("'{text}{mark}\n{}{more}'", self.blanks())
                }
            },
            ("lua", 2..=4) => {
                let signs = self.dice.pick(&["=", "==", "==="]);
                let not = format!("]{signs}");
                let extra = &[" ]====] ", "\\"];
                format!("[{signs}[{}]{signs}]", self.lines_of(extra, &[&not], "_"))
            }

            ("python", 0) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("python", 1) => {
                let (extra, not) = (&["{{", "}}", "\\\\"], &["'", "{", "}"]);
                let code = self
                    .dice
                    .pick(&["d['a']", "f('}', x):>10", "a!r:{w}", "b:%H:%M"]);
                let text = self.noise(extra, not, "'");
                format!("f'{text}{{{code}}}{}'", self.noise(extra, not, "'"))
            }
            ("python", 2 | 3) => {
                let id = self.dice.pick(&["", "r", "b", "Rb"]);
                let text = self.lines_of(&["\\\"", "\"b"], &["\"", "é"], "_");
                format!("{id}\"\"\"{text}_\"\"\"")
            }
            ("python", 4) => {
                let (extra, not) = (&["{{", "}}", "\"b"], &["\"", "{", "}"]);
                let text = self.lines_of(extra, not, "_");
                let more = self.lines_of(extra, not, "_");
                let code = self.dice.pick(&["d[\"}\"]", "f(\n  '''}'''\n)", "a:{b}"]);
                format!("rf\"\"\"{text}{{{code}}}{more}_\"\"\"")
            }
            ("python", 5) => {
                let text = self.noise(single, &["'"], "");
                format!(
                    "'{text}\\\n{}{}'",
                    self.blanks(),
                    self.noise(single, &["'"], "'")
                )
            }

            ("awk", 0 | 1) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("awk", 2) => match deep {
                0 => plain,
                _ => {
                    let text = self.noise(short, &["\""], "");
                    let more = self.noise(short, &["\""], "\"");
                    format!("\"{text}\\\n{}{more}\"", self.blanks())
                }
            },
            ("awk", 3) => "a / 2 / b".into(),

            ("nginx", 0..=2) => format!("\"{}\"", self.lines_of(short, &["\""], "\"")),
            ("nginx", 3 | 4) => format!("'{}'", self.lines_of(single, &["'"], "'")),
            ("nginx", 5) => self.dice.pick(&["it's", "a\"b", "a#b", "\\'"]).into(),

            ("terraform", 0..=2) => {
                let extra = &["\\\"", "\\\\", "$${", "%%{"];
                self.holds(
                    ("\"", "\""),
                    ("${f(", ")}"),
                    extra,
                    &["\"", "$", "%"],
                    false,
                    deep,
                )
            }

            ("cmake", 0 | 1) => format!("\"{}\"", self.lines_of(short, &["\"", "$"], "\"")),
            ("cmake", 2 | 3) => {
                let signs = self.dice.pick(&["=", "==", "==="]);
                let not = format!("]{signs}");
                let extra = &[" ]====] ", "\\"];
                format!("[{signs}[{}]{signs}]", self.lines_of(extra, &[&not], "_"))
            }
            ("cmake", 4) => self.dice.pick(&["a[[b", "\\\"", "${a}", "\\("]).into(),

            ("sql", 0..=2) if self.escapes => {
                let text = self.lines_of(&["\\'", "''", "\\\\", "hello\\'s"], &["'"], "'");
                format!("'{text}'")
            }
            ("sql", 0..=2) => {
                let text = self.lines_of(&["''", "\\"], &["'"], "'");
                format!("'{text}'")
            }
            ("sql", 3) if self.escapes => "'He said \\'hello\\''".into(),
            ("sql", 3) => "'C:\\'".into(),
            ("sql", 4) => format!("\"{}\"", self.noise(&["\"\""], &["\"", "\\"], "\"")),
            ("sql", 5) if self.escapes => "`a 'b`".into(),
            ("sql", 5) => {
                let text = self.lines_of(&["$a$", "\\"], &["$"], "_");
                format!("$x${text}$x$")
            }
            ("sql", 6) if !self.escapes => {
                let text = self.lines_of(&["\\'", "''", "\\\\"], &["'"], "'");
                format!("E'{text}'")
            }
            ("sql", 7) if !self.escapes => {
                format!("q'[{}]'", self.lines_of(&["it's", "\\"], &["]"], "_"))
            }

            ("toml", 0) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("toml", 1) => format!("'{}'", self.noise(&["\\"], &["'"], "'")),
            ("toml", 2..=4) => {
                let text = self.lines_of(&["\\\"", "\"b"], &["\""], "_");
                format!("\"\"\"{text}_\"\"\"{}", self.dice.pick(&["", "\"", "\"\""]))
            }
            ("toml", 5) => format!("'''{}_'''", self.lines_of(&["\\", "'b"], &["'"], "_")),

            ("c" | "cpp", 0 | 1) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("c" | "cpp" | "java" | "cs", 2) => {
                self.dice.pick(&["'\"'", "'{'", "'\\''", "'('"]).into()
            }
            ("cpp", 3..=5) => {
                let id = self.dice.pick(&["R", "u8R", "LR"]);
                let text = self.lines_of(&[")\"", ")y\"", "\\"], &[")x\""], "_");
                format!("{id}\"x({text})x\"")
            }
            ("cpp", 6) => "1'000'000".into(),
            ("java", 0 | 1) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("java", 3..=5) => {
                let text = self.lines_of(&["\\\"\"\"", " \"b", "\\\\"], &["\"", "\\"], "_");
                format!("\"\"\"\n{}{text}_\"\"\"", self.blanks())
            }
            ("cs", 0) => format!("\"{}\"", self.noise(short, &["\""], "\"")),
            ("cs", 1) => {
                let extra = &["\\\"", "{{", "}}"];
                self.holds(
                    ("$\"", "\""),
                    ("{f(", "):x2}"),
                    extra,
                    &["\"", "{", "}"],
                    false,
                    deep,
                )
            }
            ("cs", 3 | 4) => {
                let text = self.lines_of(&["\"\"", "\"\"hello\"\"", "\\"], &["\""], "_");
                format!("@\"{text}_\"")
            }
            ("cs", 5) => {
                let extra = &["\"\"", "{{", "\\"];
                let marks = (self.dice.pick(&["$@\"", "@$\""]), "_\"");
                self.holds(marks, ("{f(", ")}"), extra, &["\"", "{", "}"], true, deep)
            }
            ("cs", 6 | 7) => {
                let quotes = "\"".repeat(3 + self.dice.below(3));
                let text = self.lines_of(&["\"b", "\"\" ", "\\"], &["\""], "_");
                let fewer = &quotes[1..];
                format!("{quotes}\n  {text}\n  {fewer}\n {quotes}")
            }
            ("cs", 8) => {
                let marks = ("$$\"\"\"\n", "\n\"\"\"");
                self.holds(
                    marks,
                    ("{{f(", ")}}"),
                    &["{a}", "\"b"],
                    &["\"", "{", "}"],
                    true,
                    deep,
                )
            }

            ("lisp", 0..=3) => format!("\"{}\"", self.lines_of(short, &["\""], "\"")),
            ("lisp", 4) => self.dice.pick(&["#\\\"", "#\\(", "'b", "#\\;"]).into(),

            ("vim", 0) => format!("\"{}\"", self.noise(short, &["\"", "|"], "\"")),
            ("vim", 1) => format!("'{}'", self.noise(&["''"], &["'", "|"], "'")),
            ("vim", 2) => "1 << 2".into(),
            _ => plain,
        }
    }

    /// A statement without a block. Its other lines are data.
    fn statement(&mut self) -> String {
        let remark = {
            let not = ["?>", "*/", "/*", "</", "<", "\"", "endfunction", "-->"];
            self.noise(&[], &not, "")
        };
        let kind = self.dice.below(10);
        let name = self.dice.pick(WORDS);
        let value = self.value(2);
        match (self.kind, kind) {
            // Comments.
            (
                "javascript" | "typescript" | "go" | "kotlin" | "scala" | "swift" | "dart"
                | "groovy" | "rust" | "zig" | "scss" | "less" | "php" | "terraform" | "c" | "cpp"
                | "java" | "cs",
                0,
            ) => {
                format!("// don't {remark}")
            }
            (
                "sh" | "perl" | "php" | "python" | "awk" | "nginx" | "terraform" | "cmake" | "toml"
                | "make",
                1,
            ) => format!("# don't {remark}"),
            ("lua" | "sql", 0) => format!("-- don't {remark}"),
            ("lisp", 0) => format!("; don't \" {remark}"),
            ("vim", 0) => format!("\" don't {remark}"),
            (
                "javascript" | "typescript" | "go" | "groovy" | "php" | "terraform" | "css"
                | "scss" | "less",
                2,
            ) => format!("/* a{}\n  b */", self.lines_of(&[], &["*", "?"], "_")),
            ("kotlin" | "scala" | "swift" | "dart" | "rust", 2) => {
                let text = self.lines_of(&[], &["*", "/"], "_");
                format!("/* a /* \" */{text}\n  b */")
            }
            ("sql", 2) if !self.escapes => {
                let text = self.lines_of(&[], &["*", "/"], "_");
                format!("/* a /* ' */{text}\n  b */")
            }
            ("sql", 2) => format!("/* a '{}\n  b */", self.lines_of(&[], &["*", "/"], "_")),
            ("c" | "cpp" | "java" | "cs", 1) => {
                format!("{name}({value}); /* don't {remark} */")
            }
            ("lua", 2) => format!("--[=[{}\n ]] ]=]", self.lines_of(&[], &["]"], "_")),
            ("cmake", 2) => format!("#[=[{}\n ]] ]=]", self.lines_of(&[], &["]"], "_")),
            ("lisp", 1) => "(f #| ( \" |# a)".into(),

            ("css" | "scss" | "less", _) => format!("{name}: {value};"),
            ("json", _) => format!("\"{name}\": {value},"),
            ("go" | "kotlin" | "scala" | "swift" | "groovy", _) => format!("{name} = {value}"),
            ("python" | "toml", _) => format!("{name} = {value}"),
            ("lua", _) => format!("{name} = f({value}, {value})"),
            ("lisp", _) => format!("(f {value} a)"),
            ("nginx", _) => format!("set $a {value};"),
            ("cmake", _) => format!("set({name} {value})"),
            ("make", _) => format!("{name} = {remark}"),
            ("zig", _) => format!("const {name} = {value};"),
            ("sql", 3) if self.escapes => "INSERT INTO t VALUES ('a\\'', 1, 'it\\'s');".into(),
            ("sql", _) => format!("SELECT {name}, {value};"),
            ("terraform", 3 | 4) => {
                let text = self.lines_of(&["\\"], &["E"], "_");
                let id = self.dice.pick(&["E", "E-X"]);
                let deep = self.dice.pick(&["", "-"]);
                format!("{name} = <<{deep}{id}\n{text}\n{}{id}", self.blanks())
            }
            ("terraform", _) => format!("{name} = {value}"),

            ("awk", 2) => format!("if ($0 ~ /[\"{{]/) {name} = {value}"),
            ("awk", 3) => format!("gsub(/\"|\\/|\\(/, {value})"),
            ("awk", _) => format!("{name} = {value}"),

            ("php", 3) => {
                let text = self.lines_of(&[], &["<", "?"], "_");
                format!("?>\n<p>don't {{ {text}\n<?php")
            }
            ("php", _) => format!("${name} = {value};"),

            ("perl", 2..=4) => {
                let (mark, end) = match self.dice.below(6) {
                    0 => ("<<'END'", "END"),
                    1 => ("<<\"END\"", "END"),
                    2 => ("<<END", "END"),
                    3 => ("<<~END", "  END"),
                    4 => ("<< 'A B'", "A B"),
                    _ => ("<<END . \"b\"", "END"),
                };
                let call = match self.dice.below(6) {
                    0 if mark.as_bytes()[2] != b' ' => "print".to_owned(),
                    1 => "print {$out} ".into(),
                    2 => "print $out ".into(),
                    3 => "print STDERR ".into(),
                    4 => format!("${name} ="),
                    _ => format!("${name} = f(1) . "),
                };
                let text = self.lines_of(&["\\"], &["E", "$", "@"], "_");
                let text = if end.starts_with(' ') {
                    format!("  {}", text.replace('\n', "\n  "))
                } else {
                    text
                };
                format!("{call}{mark};\n{text}\n{end}")
            }
            ("perl", 5) => self
                .dice
                .pick(&[
                    "$a =~ s{a\n   {b}\n }{\n  c (\n }gex;",
                    "$a =~ s/\"/'/g if /b/;",
                    "$a =~ s|'|{|; $b = 1;",
                    "$a =~ s{(} {\"}s || $b;",
                    "$a =~ tr/a-z\"//d;",
                    "$a =~ m/a # \"\n   b/x;",
                    "$a =~ s(b) /\"/;",
                    "ok(!isn't($a, $b));",
                    "sub y { s/'// } sub s { 1 }",
                ])
                .into(),
            ("perl", 6) => {
                let text = self.lines_of(&[], &["="], "_");
                format!("{DATA}=head1 A\n\n  don't {{ {text}\n\n=cut")
            }
            ("perl", _) => format!("${name} = {value};"),

            ("sh", 2..=4) => {
                let (mark, end) = match self.dice.below(5) {
                    0 => ("<<E", "E"),
                    1 => ("<<-E", "\tE"),
                    2 => ("<< 'A B'", "A B"),
                    3 => ("<<\\E; b", "E"),
                    _ => ("<<E | c \"d\"", "E"),
                };
                let text = self.lines_of(&["\\"], &["E", "$", "`"], "_");
                format!("cat {mark}\n{text}\n{end}")
            }
            ("sh", 0) => {
                let text = self.lines_of(&["\\\"", "\\$"], &["\"", "$", "`"], "\"");
                let pattern =
                    self.dice
                        .pick(&["a", "(if)", "'a)'", "*[!x]*", "a\\)", "@(a|b) | c"]);
                format!(
                    "case $a in\n{CODE}{STEP}{pattern}) b ;;\n{CODE}{STEP}\"{text}\"*\"(\"|x)\n{CODE}{STEP}{STEP}b\n{CODE}{STEP}{STEP};;\n{CODE}{STEP}*) ;;\n{CODE}esac"
                )
            }
            ("sh", 6) if self.dice.is(2) => {
                let pattern = self
                    .dice
                    .pick(&["a", "(if|in)", "'a)'", "\"a)\"*|c", "*/b"]);
                format!("case $a in {pattern}) b ;; (esac) case c in d) ;& *) e;; esac;; esac")
            }
            ("sh", 5) => "cat <<A - <<-'B'\n  don't (\nA\n\t {\"\n\tB".into(),
            ("sh", 6) => format!("{name}={value}"),
            ("sh", _) => format!("echo {value} {value}"),

            ("vim", 2 | 3) => {
                let (head, end) = match self.dice.below(6) {
                    0 => ("let x =<< E", "E".to_owned()),
                    1 => ("let x =<< trim E", format!("{CODE}E")),
                    2 => ("python3 << E", "E".into()),
                    3 => ("lua << trim E", format!("{CODE}E")),
                    4 => ("perl <<", ".".into()),
                    _ => ("py3 << E", "E".into()),
                };
                let text = self.lines_of(&["\\"], &["E"], "_");
                format!("{head}\n  if {text}\n{end}")
            }
            ("vim", 4) => "append\n  if (\n .\n.".into(),
            ("vim", 5) => "call f(1 << 2)".into(),
            ("vim", _) => format!("let {name} = {value}"),

            ("rust", 3) => "fn f<'a>(s: &'a str, c: char) -> &'a str { g(s, '\"') }".into(),
            (_, 3) if matches!(self.kind, "javascript" | "typescript") => {
                let pattern = self.dice.pick(&["/\"/", "/[/'{]/", "/`(/"]);
                format!("if (a) {pattern}.test({value});")
            }
            (_, 4) if matches!(self.kind, "javascript" | "typescript") => {
                format!("return {value};")
            }
            _ => format!("{name} = {value};"),
        }
    }

    /// The lines around a block, with one between two parts of it at times.
    fn block(&mut self) -> (String, Option<String>, String) {
        let other = self.dice.is(3);
        let part = |text: &str| other.then(|| text.to_owned());
        let (head, part, end) = match (self.kind, self.dice.below(3)) {
            ("go" | "rust" | "swift" | "zig", 0) => ("if a {", part("} else {"), "}"),
            ("go", _) => ("for a := range b {", None, "}"),
            ("rust" | "swift", _) => ("for a in b {", None, "}"),
            ("kotlin", 1) => ("fun `don't do \"x`() {", None, "}"),
            ("scala", 1) => ("def `don't do \"x`() = {", None, "}"),
            ("css" | "scss" | "less", 0) => ("@media (min-width: 1px) {", None, "}"),
            ("css" | "scss" | "less", _) => ("a > b {", None, "}"),
            ("json", 0) => ("\"a\": {", None, "},"),
            ("json", _) => ("\"b}\": {", None, "},"),
            ("nginx", 0) => ("if ($a = \"x{\") {", None, "}"),
            ("nginx", _) => ("location ~ \"a{2}'\" {", None, "}"),
            ("terraform", 0) => ("a \"b\" {", None, "}"),
            ("terraform", _) => ("c = {", None, "}"),
            ("perl", 0) => ("if ($a) {", part("} else {"), "}"),
            ("perl", 1) => ("foreach my $a (@b) {", None, "}"),
            ("perl", _) => ("sub f {", None, "}"),
            ("php", _) => ("if ($a) {", part("} else {"), "}"),
            ("awk", _) => ("if (a) {", part("} else {"), "}"),
            ("sh", 0) => ("if a; then", part("else"), "fi"),
            ("sh", 1) => ("for a in b; do", None, "done"),
            ("sh", _) => ("f() {", None, "}"),
            ("lua", 0) => ("if a then", part("else"), "end"),
            ("lua", 1) => ("while a do", None, "end"),
            ("lua", _) => ("repeat", None, "until a"),
            ("cmake", 0) => ("if(a)", part("else()"), "endif()"),
            ("cmake", 1) => ("foreach(a b)", None, "endforeach()"),
            ("cmake", _) => ("function(a)", None, "endfunction()"),
            ("sql", 0) => ("IF a THEN", part("ELSE"), "END IF;"),
            ("sql", 1) => ("WHILE a LOOP", None, "END LOOP;"),
            ("sql", _) => ("BEGIN", None, "END;"),
            ("vim", 0) => ("if a", part("else"), "endif"),
            ("vim", 1) => ("for a in b", None, "endfor"),
            ("vim", _) => ("try", part("finally"), "endtry"),
            ("python", 0) => ("if a:", part("else:"), ""),
            ("python", 1) => ("def f(a='{'):", None, ""),
            ("python", _) => ("for a in b:", None, ""),
            ("lisp", _) => ("(when a", None, ""),
            ("toml" | "make", _) => ("", None, ""),
            (_, 0) => ("if (a) {", part("} else {"), "}"),
            (_, 1) => ("while (a) {", None, "}"),
            _ => ("if (f(\"{\")) {", None, "}"),
        };
        (head.into(), part, end.into())
    }

    fn put(&mut self, depth: usize, text: &str) {
        for (at, line) in text.split('\n').enumerate() {
            let data = line.strip_prefix(DATA);
            let code = line.strip_prefix(CODE);
            let steps = line.matches(STEP).count();
            let depth = (at == 0 && data.is_none() || code.is_some()).then_some(depth + steps);
            let line = data.or(code).unwrap_or(line).trim_start_matches(STEP);
            self.lines.push(Line(depth, line.to_owned()));
        }
    }

    fn body(&mut self, depth: usize, least: usize) {
        for _ in 0..least + self.dice.below(4) {
            let nests = depth < 4 && self.dice.is(4) && !matches!(self.kind, "toml" | "make");
            if nests {
                let (head, part, end) = self.block();
                self.put(depth, &head);
                self.body(depth + 1, 1);
                if let Some(part) = part {
                    self.put(depth, &part);
                    self.body(depth + 1, 1);
                }
                match self.kind {
                    // The last line of a block has its end.
                    "lisp" => {
                        let last = self.lines.last_mut().unwrap();
                        match last.1.starts_with(';') {
                            true => self.put(depth + 1, "b)"),
                            false => last.1.push(')'),
                        }
                    }
                    "python" => {}
                    _ => self.put(depth, &end),
                }
            } else {
                let text = self.statement();
                let last = self.kind == "python" && text.starts_with('#');
                self.put(depth, &text);
                if last {
                    // A comment alone is no block.
                    self.put(depth, "pass");
                }
            }
        }
    }

    /// HTML and XML.
    fn markup(&mut self, depth: usize, least: usize) {
        let html = self.kind == "html";
        let inner = ["</script", "</style", "</textarea", "</pre"];
        for _ in 0..least + self.dice.below(4) {
            match self.dice.below(9) {
                0 | 1 if depth < 4 => {
                    let name = self.dice.pick(&["div", "ul", "table"]);
                    self.put(depth, &format!("<{name}>"));
                    self.markup(depth + 1, 1);
                    self.put(depth, &format!("</{name}>"));
                }
                2 => {
                    let text = self.lines_of(&[], &["-", ">"], "_");
                    self.put(depth, &format!("<!-- a{text} -->"));
                }
                3 => {
                    let text = self.lines_of(&[], &["'", "<"], "'");
                    self.put(depth, &format!("<b c='{text}'>d</b>"));
                }
                4 if html => {
                    let text = self.lines_of(&[], &["<"], "_");
                    let name = self.dice.pick(&["pre", "textarea"]);
                    self.put(depth, &format!("<{name}>{text}</{name}>"));
                }
                4 => {
                    let text = self.lines_of(&["]] >", "<a>"], &["]"], "_");
                    self.put(depth, &format!("<f><![CDATA[{text}]]></f>"));
                }
                5 => {
                    let text = self.lines_of(&["<a>"], &["?"], "_");
                    self.put(depth, &format!("<?a {text}?>"));
                }
                6 | 7 if html => {
                    let (name, kind) = match self.dice.is(3) {
                        true => ("style", "css"),
                        false => ("script", "javascript"),
                    };
                    self.put(depth, &format!("<{name}>"));
                    let from = self.lines.len();
                    self.kind = kind;
                    if kind == "javascript" && self.dice.is(4) {
                        let text = "const fragment = `\n        </div>\n`;";
                        self.put(depth + 1, text);
                    }
                    self.body(depth + 1, 1);
                    self.kind = "html";
                    let bad = |line: &Line| inner.iter().any(|end| line.1.contains(end));
                    if self.lines[from..].iter().any(bad) {
                        self.lines.truncate(from);
                    }
                    self.put(depth, &format!("</{name}>"));
                }
                _ => self.put(depth, "<b>don't \"</b>"),
            }
        }
    }
}

/// A text of YAML, whose indents say what it is: with blocks of any depth, and with those that =
/// gives them. What is in a text goes along with its key.
struct Yaml {
    dice: Dice,
    given: String,
    want: String,
}

impl Yaml {
    fn put(&mut self, (given, want): (usize, usize), text: &str) {
        self.given += &format!("{}{text}\n", " ".repeat(given));
        self.want += &format!("{}{text}\n", " ".repeat(want));
    }
    /// The lines of a value behind a key or a dash, which starts at these columns.
    fn value(&mut self, (given, want): (usize, usize), head: &str, depth: usize) {
        let inner = 1 + self.dice.below(4);
        let own = (given + inner, want + inner);
        match self.dice.below(9) {
            0 | 1 => {
                let mark = self.dice.pick(&["|", ">-", "|+ # don't", ">"]);
                self.put((given, want), &format!("{head} {mark}"));
                for at in 0..1 + self.dice.below(3) {
                    let text = self.dice.pick(&[
                        "a: [",
                        "- \"b",
                        "# don't",
                        "{ c",
                        "key:",
                        "}'",
                        "a\tb: |",
                        "if a; then",
                    ]);
                    let more = if at == 0 { 0 } else { self.dice.below(4) };
                    self.put((own.0 + more, own.1 + more), text);
                    if self.dice.is(3) {
                        self.put((0, 0), "");
                    }
                }
            }
            2 => {
                self.put((given, want), &format!("{head} \"it's # {{"));
                self.put(own, "a: b \\\" [");
                self.put(own, "- c\" # don't");
            }
            3 => {
                self.put((given, want), &format!("{head} 'a \" ''{{"));
                self.put(own, "b: |'");
            }
            4 => {
                self.put((given, want), &format!("{head} [a, \"]\", {{b: 'c]'}},"));
                self.put(own, "d, e # ]");
                self.put(own, "]");
            }
            5 | 6 if depth < 3 => {
                // A list or a map in a block of its own.
                if head.ends_with(':') {
                    self.put((given, want), head);
                    let step = 1 + self.dice.below(5);
                    self.block((given + step, want + 2), depth + 1);
                } else {
                    self.put((given, want), &format!("{head} k: 1"));
                    self.put((given + 2, want + 2), "l: don't");
                }
            }
            _ => {
                let value = self
                    .dice
                    .pick(&["a", "1 # {", "a#b", "it's", "\"#\"", "a \"b", "{}", "&x y"]);
                self.put((given, want), &format!("{head} {value}"));
            }
        }
    }
    fn block(&mut self, place: (usize, usize), depth: usize) {
        let list = self.dice.is(3);
        for at in 0..1 + self.dice.below(4) {
            if self.dice.is(5) {
                self.put(place, "# don't: [");
            }
            let key = format!("k{at}:");
            self.value(place, if list { "-" } else { &key }, depth);
        }
    }
}

/// What is wrong with the text of YAML of a number.
fn wrong_yaml(seed: u64) -> Option<String> {
    let mut yaml = Yaml {
        dice: Dice::new(seed),
        given: String::new(),
        want: String::new(),
    };
    for at in 0..1 + yaml.dice.below(3) {
        if at > 0 {
            yaml.put((0, 0), "---");
        }
        yaml.block((0, 0), 0);
    }
    let keys = [setup("yaml").as_bytes(), b"gg=G"].concat();
    let mut vi = edit(yaml.given.trim_end_matches('\n').as_bytes(), &keys);
    let want = yaml.want.trim_end_matches('\n');
    for time in ["first", "second"] {
        let text = String::from_utf8(vi.editor.buffer.bytes()).unwrap();
        if text.trim_end_matches('\n') != want {
            let given = yaml.given;
            return Some(format!("yaml {seed}, the {time} time:\n{given}->\n{text}"));
        }
        press(&mut vi, b"gg=G");
    }
    None
}

/// The program of a number.
fn program(kind: &'static str, seed: u64) -> Vec<Line> {
    let mut maker = Maker {
        kind,
        dice: Dice::new(seed),
        lines: Vec::new(),
        escapes: seed % 2 == 0,
    };
    match kind {
        "html" | "xml" | "svg" => {
            maker.put(0, "<body>");
            maker.markup(1, 2);
            maker.put(0, "</body>");
        }
        "json" => {
            maker.put(0, "{");
            maker.body(1, 2);
            maker.put(1, "\"z\": 1");
            maker.put(0, "}");
        }
        "php" => {
            maker.put(0, "<?php");
            maker.body(0, 2);
        }
        "c" | "cpp" | "java" | "cs" | "css" | "scss" | "less" | "awk" | "nginx" | "go" | "zig"
        | "rust" | "terraform" | "dart" | "groovy" | "scala" | "kotlin" | "swift" => {
            maker.put(
                0,
                match kind {
                    "c" | "cpp" => "void f(void) {",
                    "java" | "cs" | "scala" | "kotlin" | "swift" | "groovy" => "class A {",
                    "awk" => "/[{\"]/ {",
                    "go" => "func f() {",
                    "zig" | "rust" => "fn f() {",
                    "dart" => "f() {",
                    _ => "a {",
                },
            );
            maker.body(1, 2);
            maker.put(0, "}");
        }
        "lisp" => {
            maker.put(0, "(defun f (a)");
            maker.body(1, 1);
            maker.put(1, "b)");
        }
        _ => maker.body(0, 2),
    }
    match kind {
        "perl" if maker.dice.is(4) => maker.put(0, "__END__\n  don't {\n =cut"),
        // So that a text that went on too far shows.
        "json" | "html" | "xml" | "svg" | "lisp" => {}
        _ => {
            let value = match kind {
                "sh" => "if a; then\u{0}b\u{0}fi",
                "vim" => "if a\u{0}let b = 1\u{0}endif",
                "lua" => "if a then\u{0}b = 1\u{0}end",
                "cmake" => "if(a)\u{0}set(b)\u{0}endif()",
                "sql" => "BEGIN\u{0}SELECT 1;\u{0}END;",
                "python" => "if a:\u{0}b = 1",
                "toml" | "make" => "",
                "css" | "scss" | "less" => "a {\u{0}b: c;\u{0}}",
                "perl" | "php" => "if ($a) {\u{0}$b = 1;\u{0}}",
                _ => "",
            };
            for (at, line) in value.split('\u{0}').enumerate() {
                maker.put(usize::from(at == 1), line);
            }
        }
    }
    maker.lines
}

fn joined(lines: &[Line], step: usize) -> String {
    let line = |Line(depth, text): &Line| match depth {
        Some(_) if text.is_empty() => String::new(),
        Some(depth) => format!("{}{text}", " ".repeat(depth * step)),
        None => text.clone(),
    };
    let lines: Vec<String> = lines.iter().map(line).collect();
    lines.join("\n")
}

fn setup(kind: &str) -> String {
    let rules = match kind {
        "c" | "cpp" | "java" | "cs" => format!("ft={kind} cin cino=j1"),
        "toml" => "ft=toml".into(),
        "lisp" => "ft=lisp lisp".into(),
        _ => format!("ft={kind} inde={kind}"),
    };
    format!(":set {rules} sw=2 et ts=4 noai nosi\r")
}

/// What is wrong with the program of a number, if anything is.
fn wrong(kind: &'static str, seed: u64) -> Option<String> {
    if kind == "yaml" {
        return wrong_yaml(seed);
    }
    let lines = program(kind, seed);
    // What the indents of Python say cannot go away, and nothing in a makefile moves.
    let flat = joined(&lines, usize::from(matches!(kind, "python")));
    let mut want = joined(&lines, if kind == "make" { 0 } else { 2 });
    want.push('\n');
    let keys = [setup(kind).as_bytes(), b"gg=G"].concat();
    let mut vi = edit(flat.as_bytes(), &keys);
    let text = |vi: &crate::Visual| String::from_utf8(vi.editor.buffer.bytes()).unwrap();
    let once = text(&vi);
    let data = |text: &str| -> Vec<String> {
        let all = text
            .lines()
            .zip(&lines)
            .filter(|(_, line)| line.0.is_none());
        all.map(|(text, _)| text.to_owned()).collect()
    };
    // TOML has no rules of its own, so only its texts count.
    let same = match kind {
        "toml" => data(&once) == data(&want),
        _ => once == want,
    };
    if !same {
        let pairs = once.lines().zip(want.lines());
        let first = pairs.take_while(|(new, want)| new == want).count();
        return Some(format!("{kind} {seed}, line {}:\n{once}", first + 1));
    }
    press(&mut vi, b"gg=G");
    if text(&vi) != once {
        return Some(format!(
            "{kind} {seed}, the second time:\n{once}\n->\n{}",
            text(&vi)
        ));
    }
    // An indent for a line alone leaves the bytes of a text too.
    let inside =
        (1..lines.len()).filter(|&at| lines[at].0.is_none() && !matches!(kind, "lisp" | "toml"));
    let inside: Vec<usize> = inside.collect();
    if let Some(&at) = inside.get(seed as usize % inside.len().max(1)) {
        press(&mut vi, format!("{}GA\x06\x1b", at + 1).as_bytes());
        if text(&vi) != once {
            return Some(format!(
                "{kind} {seed}, Ctrl-F in line {}:\n{}",
                at + 1,
                text(&vi)
            ));
        }
    }
    if let Some(folder) = std::env::var_os("PROGRAMS_KEPT") {
        std::fs::write(
            std::path::Path::new(&folder).join(format!("{seed}.{kind}")),
            want,
        )
        .unwrap();
    }
    None
}

#[test]
fn made_programs_come_back_as_they_were() {
    let number = |name| std::env::var(name).ok()?.parse::<u64>().ok();
    let seeds = match number("SEED") {
        Some(seed) => seed..seed + 1,
        None => 1..1 + number("PROGRAMS").unwrap_or(20),
    };
    let only = std::env::var("KIND").ok();
    let mut failed = Vec::new();
    for kind in KINDS
        .iter()
        .filter(|kind| only.as_ref().is_none_or(|only| only == *kind))
    {
        let wrongs = seeds.clone().filter_map(|seed| wrong(kind, seed));
        // The smallest say the most.
        let mut wrongs: Vec<String> = wrongs.collect();
        wrongs.sort_by_key(String::len);
        if let Some(first) = wrongs.first() {
            failed.push(format!(
                "{} of {} in {kind}, as {first}",
                wrongs.len(),
                seeds.clone().count()
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Ten programs that were read wrong once: the options, the keys, a file, and what it has to be.
const EXAMPLES: &[[&str; 4]] = &[
    [
        "inde=javascript",
        "gg=G",
        "function build() {\n  const query = sql`\nSELECT 1\n`;\nreturn query;\n}\n",
        "function build() {\n  const query = sql`\nSELECT 1\n`;\n  return query;\n}\n",
    ],
    [
        "inde=javascript",
        "gg=G",
        "function clean(s) {\nconst result = `${s.replace(/[{]/g, '')}`;\nreturn result;\n}\n",
        "function clean(s) {\n  const result = `${s.replace(/[{]/g, '')}`;\n  return result;\n}\n",
    ],
    [
        "inde=sql",
        "gg=G",
        "CREATE PROCEDURE demo()\nBEGIN\nSELECT 'He said \\'hello\\'';\nSELECT 1;\nEND;\n",
        "CREATE PROCEDURE demo()\nBEGIN\n  SELECT 'He said \\'hello\\'';\n  SELECT 1;\nEND;\n",
    ],
    [
        "inde=perl",
        "gg=G",
        "if (1) {\nprint<<'END';\nhello;\nEND\n}\n",
        "if (1) {\n  print<<'END';\nhello;\nEND\n}\n",
    ],
    [
        "inde=perl",
        "gg=G",
        "use constant BITS => 8;\nmy $mask = 1 <<BITS;\nif ($mask) {\nprint 1;\n}\n",
        "use constant BITS => 8;\nmy $mask = 1 <<BITS;\nif ($mask) {\n  print 1;\n}\n",
    ],
    [
        "ft=cs inde= cin",
        "gg=G",
        "var message = @\"He said \"\"hello\"\"\n    # details\";\n",
        "var message = @\"He said \"\"hello\"\"\n    # details\";\n",
    ],
    [
        "ft=cs inde= cin",
        "gg=G",
        "var message = \"\"\"\"\n    \"\"\"\n    \"\"\"\";\nif (ready) {\nRun();\n}\n",
        "var message = \"\"\"\"\n    \"\"\"\n    \"\"\"\";\nif (ready) {\n  Run();\n}\n",
    ],
    [
        "inde=html",
        "gg=G",
        "<div>\n<script>\nconst fragment = `\n        </div>\n`;\n</script>\n</div>\n",
        "<div>\n  <script>\n    const fragment = `\n        </div>\n`;\n  </script>\n</div>\n",
    ],
    [
        "inde=sh ts=4 noai nosi nocin",
        "2G0i\r\x1b2GA\x06\x1b3GA\x06\x1b",
        "cat <<-EOF\n\tEOF\n",
        "cat <<-EOF\n\n\tEOF\n",
    ],
    [
        "noet nosmarttab vts=4 vsts=04",
        "0R\t\x1b",
        "abcdefgh\n",
        "\tbcdefgh\n",
    ],
];

#[test]
fn examples_come_out_right() {
    for [options, keys, text, want] in EXAMPLES {
        let keys = format!(":set sw=2 et {options}\r{keys}");
        let vi = edit(text.trim_end().as_bytes(), keys.as_bytes());
        let text = String::from_utf8(vi.editor.buffer.bytes()).unwrap();
        assert_eq!(text, *want, "{options}");
    }
}
