//! Environment variables that change what a program loads or runs, and patterns for names.

/// What nobody may hand to a program that has more rights than they have: what the loader, a shell,
/// or an interpreter reads, and where a program finds its files.
pub const RISKY: &[&str] = &[
    "LD_*",
    "DYLD_*",
    "LDR_*",
    "_RLD*",
    "LIBPATH",
    "SHLIB_PATH",
    "IFS",
    "CDPATH",
    "ENV",
    "BASH_ENV",
    "BASHOPTS",
    "SHELLOPTS",
    "PS4",
    "GLOBIGNORE",
    "LOCALDOMAIN",
    "RES_OPTIONS",
    "HOSTALIASES",
    "NLSPATH",
    "PATH_LOCALE",
    "TERMCAP",
    "TERMINFO",
    "TERMINFO_DIRS",
    "TERMPATH",
    "PERL*",
    "PYTHON*",
    "RUBY*",
    "JAVA_TOOL_OPTIONS",
    "ZDOTDIR",
    "FPATH",
    "NULLCMD",
    "READNULLCMD",
    "TMPPREFIX",
    "*=()*",
];

/// Whether one of the patterns, whose only wildcard is `*`, matches the
/// variable's name, or `NAME=VALUE` for a pattern that has an `=`.
pub fn listed<'a>(patterns: impl IntoIterator<Item = &'a [u8]>, name: &[u8], value: &[u8]) -> bool {
    let whole = [name, b"=", value].concat();
    patterns.into_iter().any(|pattern| {
        if pattern.contains(&b'=') {
            stars(pattern, &whole)
        } else {
            // A function that a shell would import needs its value named too.
            !value.starts_with(b"()") && stars(pattern, name)
        }
    })
}

fn stars(pattern: &[u8], text: &[u8]) -> bool {
    let mut parts = pattern.split(|&b| b == b'*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        if part.is_empty() {
            continue;
        }
        let Some(at) = rest.windows(part.len()).position(|w| w == part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    true
}
