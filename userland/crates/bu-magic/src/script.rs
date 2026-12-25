//! Interpreter files: `#!`, an interpreter, and at most one argument string,
//! as in execve(2) under "Interpreter scripts".
use crate::language::{kind, Bare, End, Executable, Kind};

/// The interpreter's own name decides, in any directory.
fn known(name: &[u8]) -> Option<(&'static str, &'static str, End)> {
    const SHELL: &str = "text/x-shellscript";
    // python3.11 and lua5.4 are versions of python and lua.
    let stem = name.trim_ascii_end();
    let end = stem.iter().rposition(|b| !b.is_ascii_digit() && *b != b'.');
    let stem = &stem[..end.map_or(0, |i| i + 1)];
    Some(match stem {
        b"sh" => ("POSIX shell", SHELL, Executable),
        b"bash" => ("Bourne-Again shell", SHELL, Executable),
        b"dash" => ("Dash shell", SHELL, Executable),
        b"ksh" => ("Korn shell", SHELL, Executable),
        b"csh" => ("C shell", SHELL, Executable),
        b"tcsh" => ("Tenex C shell", SHELL, Executable),
        b"zsh" => ("Paul Falstad's zsh", SHELL, Executable),
        b"ash" => ("Neil Brown's ash", SHELL, Executable),
        b"fish" => ("fish shell", SHELL, Executable),
        b"python" => ("Python", "text/x-script.python", Executable),
        b"ruby" => ("Ruby", "text/x-ruby", Executable),
        b"awk" => ("awk", "text/x-awk", Executable),
        b"gawk" => ("GNU awk", "text/x-gawk", Executable),
        b"nawk" => ("new awk", "text/x-nawk", Executable),
        b"lua" => ("Lua", "text/x-lua", Executable),
        b"php" => ("PHP", "text/x-php", Executable),
        b"tclsh" | b"wish" => ("Tcl/Tk", "text/x-tcl", Executable),
        b"node" | b"nodejs" => ("Node.js", "application/javascript", End::Text),
        b"perl" => ("Perl", "text/x-perl", Bare),
        _ => return None,
    })
}

fn word(line: &[u8]) -> (&[u8], &[u8]) {
    let end = line.iter().position(|b| matches!(b, b' ' | b'\t'));
    let (word, rest) = line.split_at(end.unwrap_or(line.len()));
    (word, rest.trim_ascii_start())
}
fn basename(path: &[u8]) -> &[u8] {
    path.rsplit(|&b| b == b'/').next().unwrap_or_default()
}

/// What follows `#!` on the first line.
fn command(head: &[u8]) -> Option<&[u8]> {
    let body = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    let line = body.strip_prefix(b"#!")?;
    let end = line.iter().position(|b| matches!(b, b'\n' | b'\r'));
    Some(line[..end.unwrap_or(line.len())].trim_ascii())
}

/// Whether the file is known by this interpreter also when what follows is no text.
fn always(path: &[u8]) -> bool {
    path.contains(&b'/') && [&b"sh"[..], b"bash", b"ksh"].contains(&basename(path))
}

/// The description and the type of a script with a ZIP archive behind it, as Python runs one.
/// None is for the scripts that are named without a word about what follows.
pub fn before_archive(head: &[u8], readable: bool) -> Option<(Vec<u8>, &'static str)> {
    let command = command(head)?;
    let shell = always(word(command).0);
    let mime = match (shell, readable) {
        (true, false) => return None,
        (true, true) => "text/x-shellscript",
        _ => "application/octet-stream",
    };
    let text = [b"a ", command, b" script executable (Zip archive)"].concat();
    Some((text, mime))
}

/// The best description, and the general one when they differ.
pub fn identify(head: &[u8], readable: bool) -> Vec<Kind> {
    let Some(mut command) = command(head) else {
        return Vec::new();
    };
    let (path, rest) = word(command);
    let direct = always(path);
    let mut name = basename(path);
    if name == b"env" && !rest.is_empty() {
        // env(1) looks the program up. Its -S splits the words that follow.
        command = rest;
        name = match word(rest) {
            (b"-S", rest) => basename(word(rest).0),
            (word, _) => basename(word),
        };
    }

    let mut general = kind([b"a ", command, b" script"].concat(), "text/plain").end(Executable);
    if !readable {
        general.text.extend(b" executable (binary data)");
        general.mime = "application/octet-stream";
        general.end = Bare;
    }
    // Only a path names a program: execve(2) looks nothing up.
    let names = |end| readable || direct || end == Bare;
    let Some((language, mime, end)) =
        known(name).filter(|known| path.contains(&b'/') && names(known.2))
    else {
        return vec![general];
    };
    // Perl has its own words, and Node.js has them in another order.
    let after = match end {
        Bare => " text executable",
        _ if !readable => " executable (binary data)",
        End::Text => " executable",
        Executable => "",
    };
    let end = if readable { end } else { Bare };
    // The archives that shar programs write are scripts that unpack themselves.
    let archive = head.starts_with(b"#!/bin/sh\n# This is a shell archive");
    let archive = archive.then(|| kind("shell archive text", "application/octet-stream").end(Bare));
    let script = kind(format!("{language} script{after}"), mime).end(end);
    archive.into_iter().chain([script, general]).collect()
}
