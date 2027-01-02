//! The long options of tar and cpio, in the order the reference lists them when an
//! abbreviation is ambiguous. A final = marks a required value and ? an optional one.
//! The names and their order are from the reference's diagnostic for `--=x`, and the
//! values are from its --usage text.
use super::*;

const TAR: &[&str] = &[
    "list",
    "extract",
    "get",
    "create",
    "diff",
    "compare",
    "append",
    "update",
    "catenate",
    "concatenate",
    "delete",
    "test-label",
    "sparse",
    "hole-detection=",
    "sparse-version=",
    "incremental",
    "listed-incremental=",
    "level=",
    "ignore-failed-read",
    "occurrence?",
    "seek",
    "no-seek",
    "no-check-device",
    "check-device",
    "verify",
    "remove-files",
    "keep-old-files",
    "skip-old-files",
    "keep-newer-files",
    "overwrite",
    "unlink-first",
    "recursive-unlink",
    "no-overwrite-dir",
    "overwrite-dir",
    "keep-directory-symlink",
    "one-top-level?",
    "to-stdout",
    "to-command=",
    "ignore-command-error",
    "no-ignore-command-error",
    "owner=",
    "group=",
    "owner-map=",
    "group-map=",
    "mtime=",
    "clamp-mtime",
    "mode=",
    "atime-preserve?",
    "touch",
    "same-owner",
    "no-same-owner",
    "numeric-owner",
    "preserve-permissions",
    "same-permissions",
    "no-same-permissions",
    "preserve-order",
    "same-order",
    "delay-directory-restore",
    "no-delay-directory-restore",
    "sort=",
    "xattrs",
    "no-xattrs",
    "xattrs-include=",
    "xattrs-exclude=",
    "selinux",
    "no-selinux",
    "acls",
    "no-acls",
    "file=",
    "force-local",
    "rmt-command=",
    "rsh-command=",
    "multi-volume",
    "tape-length=",
    "info-script=",
    "new-volume-script=",
    "volno-file=",
    "blocking-factor=",
    "record-size=",
    "ignore-zeros",
    "read-full-records",
    "format=",
    "old-archive",
    "portability",
    "posix",
    "pax-option=",
    "label=",
    "auto-compress",
    "no-auto-compress",
    "use-compress-program=",
    "bzip2",
    "gzip",
    "gunzip",
    "ungzip",
    "compress",
    "uncompress",
    "lzip",
    "lzma",
    "lzop",
    "xz",
    "zstd",
    "one-file-system",
    "absolute-names",
    "dereference",
    "hard-dereference",
    "starting-file=",
    "newer=",
    "after-date=",
    "newer-mtime=",
    "backup?",
    "suffix=",
    "strip-components=",
    "transform=",
    "xform=",
    "checkpoint?",
    "checkpoint-action=",
    "check-links",
    "totals?",
    "utc",
    "full-time",
    "index-file=",
    "block-number",
    "show-defaults",
    "show-snapshot-field-ranges",
    "show-omitted-dirs",
    "show-transformed-names",
    "show-stored-names",
    "quoting-style=",
    "quote-chars=",
    "no-quote-chars=",
    "interactive",
    "confirmation",
    "verbose",
    "warning=",
    "restrict",
    "add-file=",
    "directory=",
    "files-from=",
    "null",
    "no-null",
    "unquote",
    "no-unquote",
    "verbatim-files-from",
    "no-verbatim-files-from",
    "exclude=",
    "exclude-from=",
    "exclude-caches",
    "exclude-caches-under",
    "exclude-caches-all",
    "exclude-tag=",
    "exclude-ignore=",
    "exclude-ignore-recursive=",
    "exclude-tag-under=",
    "exclude-tag-all=",
    "exclude-vcs",
    "exclude-vcs-ignores",
    "exclude-backups",
    "recursion",
    "no-recursion",
    "anchored",
    "no-anchored",
    "ignore-case",
    "no-ignore-case",
    "wildcards",
    "no-wildcards",
    "wildcards-match-slash",
    "no-wildcards-match-slash",
    "help",
    "usage",
    "program-name=",
    "HANG?",
    "version",
];

const CPIO: &[&str] = &[
    "create",
    "extract",
    "pass-through",
    "list",
    "directory=",
    "force-local",
    "format=",
    "block-size=",
    "dot",
    "io-size=",
    "quiet",
    "verbose",
    "warning=",
    "owner=",
    "file=",
    "message=",
    "rsh-command=",
    "nonmatching",
    "numeric-uid-gid",
    "pattern-file=",
    "only-verify-crc",
    "rename",
    "rename-batch-file=",
    "swap",
    "swap-bytes",
    "swap-halfwords",
    "to-stdout",
    "append",
    "renumber-inodes",
    "ignore-devno",
    "ignore-dirnlink",
    "device-independent",
    "reproducible",
    "link",
    "absolute-filenames",
    "no-absolute-filenames",
    "null",
    "dereference",
    "reset-access-time",
    "preserve-modification-time",
    "make-directories",
    "no-preserve-owner",
    "unconditional",
    "sparse",
    "help",
    "usage",
    "program-name=",
    "HANG?",
    "version",
];

/// A usage error of the option parser, which ends with status 64 in both commands.
#[derive(Debug)]
pub(crate) struct Usage(String);
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Usage {}

pub(super) fn usage(tar: bool, text: String) -> io::Error {
    let name = if tar { "tar" } else { "cpio" };
    io::Error::other(Usage(format!(
        "{text}\nTry '{name} --help' or '{name} --usage' for more information."
    )))
}

/// The usage error of a word in a variable.
pub(super) fn in_variable(text: String) -> io::Error {
    io::Error::other(Usage(text))
}

/// The full name of a long option, given in full or by an unambiguous prefix, and

/// whether it needs a value.
pub(super) fn resolve(tar: bool, word: &[u8]) -> Result<(&'static str, bool)> {
    let key = word.split(|&b| b == b'=').next().unwrap_or_default();
    let shown = String::from_utf8_lossy(word);
    let mut found = vec![];
    for spec in if tar { TAR } else { CPIO } {
        let name = spec.trim_end_matches(['=', '?']);
        if name.as_bytes().starts_with(key) {
            if name.len() == key.len() {
                found = vec![(name, *spec)];
                break;
            }
            found.push((name, *spec));
        }
    }
    let (name, spec) = match found[..] {
        [one] => one,
        [] => return Err(usage(tar, format!("unrecognized option '--{shown}'"))),
        _ => {
            let names: Vec<_> = found.iter().map(|(name, _)| *name).collect();
            let text = format!(
                "option '--{shown}' is ambiguous; possibilities: '--{}'",
                names.join("' '--")
            );
            return Err(usage(tar, text));
        }
    };
    if name == spec && key.len() < word.len() {
        let text = format!("option '--{name}' doesn't allow an argument");
        return Err(usage(tar, text));
    }
    Ok((name, spec.ends_with('=')))
}

pub(super) fn unknown(tar: bool, letter: u8) -> io::Error {
    if tar && (b'0'..=b'7').contains(&letter) {
        return io::Error::other(Usage("Options '-[0-7][lmh]' not supported by *this* tar\nTry 'tar --help' or 'tar --usage' for more information.".into()));
    }
    let letter = char::from(letter);
    usage(tar, format!("invalid option -- '{letter}'"))
}

/// A letter without its value. A first word without a dash is tar's old form.
pub(super) fn missing(tar: bool, old: bool, letter: u8) -> io::Error {
    let letter = char::from(letter);
    if old {
        let text = format!("Old option '{letter}' requires an argument.");
        return tar::metadata::usage(&text);
    }
    usage(tar, format!("option requires an argument -- '{letter}'"))
}

/// The words of a line of options in a list of names, with quotes and escapes as in a string of
/// C, or `None` where a quote does not end.
pub fn words(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<Vec<u8>>, None);
    let mut rest = line;
    while let [b, after @ ..] = rest {
        rest = after;
        match b {
            _ if quote == Some(*b) => quote = None,
            b'"' | b'\'' if quote.is_none() => {
                quote = Some(*b);
                word.get_or_insert_default();
            }
            b' ' | b'\t' if quote.is_none() => words.extend(word.take()),
            b'\\' if quote != Some(b'\'') => {
                let word = word.get_or_insert_default();
                let [escaped, after @ ..] = rest else {
                    break;
                };
                rest = after;
                word.push(match escaped {
                    b'a' => 7,
                    b'b' => 8,
                    b'f' => 12,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 11,
                    &other => other,
                });
            }
            _ => word.get_or_insert_default().push(*b),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}
