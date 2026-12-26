//! What the console's font commands share: where a font or a map is looked
//! for, the screen map that mapscrn and setfont -m load, and the Unicode map
//! that loadunimap and setfont -u load.
#![forbid(unsafe_code)]
use std::{
    ffi::OsStr,
    fmt::Arguments,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub mod screen;
pub mod unimap;

// sysexits(3)'s EX_DATAERR and EX_NOINPUT.
pub const DATA: u8 = 65;
pub const NO_INPUT: u8 = 66;

/// One kind of file: the folder that has those that come with the system, and
/// the endings that a name may leave out, in the order they are tried.
pub struct Kind {
    folder: &'static str,
    endings: &'static [&'static str],
}

// The endings are the ones that kbd's setfont tries for an absolute name, as
// strace shows them.
pub const FONT: Kind = Kind {
    folder: "/usr/share/consolefonts",
    endings: &["", ".psfu", ".psf", ".cp", ".fnt"],
};
pub const SCREEN: Kind = Kind {
    folder: "/usr/share/consoletrans",
    endings: &["", ".trans", "_to_uni.trans", ".acm"],
};
pub const UNICODE: Kind = Kind {
    folder: "/usr/share/unimaps",
    endings: &["", ".uni", ".sfm"],
};

impl Kind {
    /// The file that `name` means: the one by that name, or, for a name with a
    /// slash, that name with an ending, or one in the system's folder.
    pub fn find(&self, name: &OsStr) -> Option<PathBuf> {
        let path = Path::new(name);
        if std::fs::metadata(path).is_ok_and(|m| !m.is_dir()) {
            return Some(path.to_owned());
        }
        let slash = name.as_encoded_bytes().contains(&b'/');
        slash
            .then(|| bu_keymap::files::with_suffix(path, self.endings))
            .flatten()
            .or_else(|| self.installed(name))
    }

    /// The file by that name in the system's folder.
    pub fn installed(&self, name: &OsStr) -> Option<PathBuf> {
        bu_keymap::files::with_suffix(&Path::new(self.folder).join(name), self.endings)
    }
}

/// What a file that `find` found holds, expanded if it is compressed. A pipe
/// is read only where `name` itself is one.
pub fn read(path: &Path, name: &OsStr) -> io::Result<Vec<u8>> {
    match path == Path::new(name) {
        true => bu_keymap::files::read(path),
        false => bu_keymap::files::read_found(path),
    }
}

/// Where a command says what went wrong and, when asked to, what it does.
pub struct Report<'a> {
    pub name: &'static str,
    pub verbose: bool,
    pub out: &'a mut dyn Write,
}

impl Report<'_> {
    /// Print a line after the command's name. Files and their names are quoted
    /// in it, so control characters are written as escapes.
    pub fn say(&mut self, message: Arguments<'_>) {
        let mut line = String::new();
        for c in message.to_string().chars() {
            match c.is_control() {
                true => line.extend(c.escape_default()),
                false => line.push(c),
            }
        }
        let _ = writeln!(self.out, "{}: {line}", self.name);
    }

    /// The same, for -v alone.
    pub fn note(&mut self, message: Arguments<'_>) {
        if self.verbose {
            self.say(message);
        }
    }

    /// Say why a request to the console failed.
    pub fn refused(&mut self, request: &str, e: &io::Error) {
        self.say(format_args!("ioctl({request}): {}", bu_diag::file_error(e)));
    }

    /// Write a file that a save option names, or give the status `failed`.
    pub fn save(&mut self, path: &OsStr, bytes: &[u8], failed: u8) -> Result<(), u8> {
        std::fs::write(path, bytes).map_err(|e| {
            let (name, reason) = (path.to_string_lossy(), bu_diag::file_error(&e));
            self.say(format_args!("Unable to open file: {name}: {reason}"));
            failed
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_may_leave_out_its_ending() {
        let folder = std::env::temp_dir().join(format!("bu-confont-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let file = |name: &str| folder.join(name);
        for name in ["a.psf.gz", "a.cp", "a.uni", "b.uni.xz", "c_to_uni.trans"] {
            std::fs::write(file(name), "").unwrap();
        }
        std::fs::create_dir(file("b")).unwrap();
        let find = |kind: &Kind, name: &str| kind.find(file(name).as_os_str());
        assert_eq!(find(&FONT, "a"), Some(file("a.psf.gz")));
        assert_eq!(find(&UNICODE, "a"), Some(file("a.uni")));
        // A folder by the name is not the file.
        assert_eq!(find(&UNICODE, "b"), Some(file("b.uni.xz")));
        assert_eq!(find(&SCREEN, "c"), Some(file("c_to_uni.trans")));
        assert_eq!(find(&SCREEN, "a"), None);
        assert_eq!(find(&FONT, "a.uni"), Some(file("a.uni")));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_quoted_file_does_not_reach_the_terminal() {
        let mut out = Vec::new();
        let mut report = Report {
            name: "setfont",
            verbose: false,
            out: &mut out,
        };
        report.say(format_args!("\x1b[2J é"));
        report.note(format_args!("quiet"));
        assert_eq!(out, "setfont: \\u{1b}[2J é\n".as_bytes());
    }
}
