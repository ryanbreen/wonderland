//! The compilers that :compiler knows without a file of the user's: how each is called, and what
//! its messages look like.

/// A name, makeprg or nothing for the one that is set, and errorformat or nothing for the usual one.
type Compiler = (&'static str, &'static str, &'static str);

const COMPILERS: &[Compiler] = &[
    ("bash", "bash -n %:S", r"%f: line %l: %m"),
    ("cargo", "cargo", RUST),
    ("gcc", "", ""),
    (
        "go",
        "go",
        concat!(
            r"%-G# %.%#,",
            r"vet: %f:%l:%c: %m,",
            r"%f:%l:%c: %m,",
            r"%*[ ]%f:%l: %m,",
            r"%f:%l: %m,",
            r"%*[	]%f:%l +%m",
        ),
    ),
    (
        "javac",
        "javac %:S",
        r"%E%f:%l: error: %m,%W%f:%l: warning: %m,%-Z%p^,%-C    %.%#",
    ),
    (
        "perl",
        "perl -c %:S",
        r"%-G%.%# syntax OK,%m at %f line %l.,%m at %f line %l\, %.%#",
    ),
    ("python", "python3 %:S", PYTHON),
    ("rustc", "rustc %:S", RUST),
    (
        "shellcheck",
        "shellcheck -f gcc %:S",
        concat!(
            r"%f:%l:%c: %trror: %m [SC%n],",
            r"%f:%l:%c: %tarning: %m [SC%n],",
            r"%f:%l:%c: %tote: %m [SC%n]",
        ),
    ),
    (
        "tsc",
        "tsc",
        concat!(
            r"%f(%l\,%c): %trror TS%n: %m,",
            r"%f:%l:%c - %trror TS%n: %m"
        ),
    ),
];

/// The place is in the line after the message, and that of a panic in its own.
const RUST: &str = concat!(
    r"%-Gerror: aborting due to %.%#,",
    r"%-Gerror: could not compile %.%#,",
    r"%-Gwarning: %.%# generated %*\d warning%.%#,",
    r"%-Gwarning: %*\d warning%.%# emitted,",
    r"%Eerror[E%n]: %m,",
    r"%Eerror: %m,",
    r"%Wwarning: %m,",
    r"%Nnote: %m,",
    r"%Z%*[ ]--> %f:%l:%c,",
    r"%m panicked at %f:%l:%c:,",
    r"%m panicked at %f:%l:%c",
);

/// Each call is an entry of its own, the last one where it failed. What is wrong comes after them.
const PYTHON: &str = concat!(
    r#"%*[ ]File "%f"\, line %l\, in %m,"#,
    r#"%E%*[ ]File "%f"\, line %l,"#,
    r"%-C    %.%#,",
    r"%Z%m",
);

/// The lines that set a compiler.
pub(crate) fn commands(name: &[u8]) -> Option<String> {
    let (name, program, format) = COMPILERS.iter().find(|known| known.0.as_bytes() == name)?;
    let escaped = |text: &str| {
        text.chars().fold(String::new(), |mut made, c| {
            if " \"|\\\t".contains(c) {
                made.push('\\');
            }
            made.push(c);
            made
        })
    };
    let mut lines = format!("let current_compiler = '{name}'\n");
    if !program.is_empty() {
        lines += &format!("CompilerSet makeprg={}\n", escaped(program));
    }
    let format = if format.is_empty() {
        super::errorformat::USUAL
    } else {
        format
    };
    lines += &format!("CompilerSet errorformat={}\n", escaped(format));
    Some(lines)
}

/// Their names.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    COMPILERS.iter().map(|known| known.0)
}
