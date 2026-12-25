#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use std::{
    ffi::{OsStr, OsString},
    io::{self, ErrorKind, Write},
    os::unix::ffi::OsStrExt,
    process::{Command, ExitCode},
};
const HELP: &str = "Usage: mkfs [-V] [-t TYPE] [OPTIONS] IMAGE [BLOCKS]
  -t, --type TYPE  Select mkfs.TYPE (default ext2)
  -V, --verbose    Show the command. Twice prints it without running it.
                   Alone, -V shows the version.
Filesystem options follow the type, and go to mkfs.TYPE as they are.
  -h, --help     Show this guide
      --version  Show the version
";
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("mkfs");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let Asked {
        kind,
        verbose,
        rest,
    } = match Asked::read(&args) {
        Ok(asked) => asked,
        Err("help") => return diag.help(HELP, 0),
        Err(_) => return diag.version(env!("CARGO_PKG_VERSION"), 0),
    };
    if rest.is_empty() {
        return diag.usage("no device specified", 1);
    }
    let mut out = bu_sys::stdout();
    match run(&kind, verbose, rest, &mut out).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 1),
    }
}

/// What the words before those of mkfs.TYPE ask for.
struct Asked<'a> {
    kind: OsString,
    verbose: usize,
    rest: &'a [OsString],
}
impl<'a> Asked<'a> {
    /// The error names the guide or the version when one is wanted.
    fn read(args: &'a [OsString]) -> Result<Self, &'static str> {
        let mut asked = Self {
            kind: "ext2".into(),
            verbose: 0,
            rest: args,
        };
        if args == ["-V"] {
            return Err("version");
        }
        while let [word, rest @ ..] = asked.rest {
            let word = word.as_bytes();
            let mut kind = word.strip_prefix(b"--type=").filter(|k| !k.is_empty());
            let mut named = word == b"--type";
            match word {
                b"--" => {
                    asked.rest = rest;
                    break;
                }
                b"-h" | b"--help" => return Err("help"),
                b"--version" => return Err("version"),
                b"--verbose" => asked.verbose += 1,
                [b'-', letters @ ..] if kind.is_none() && !named => {
                    let shown = letters.iter().take_while(|&&c| c == b'V').count();
                    match &letters[shown..] {
                        [] if shown > 0 => {}
                        [b't'] => named = true,
                        [b't', name @ ..] => kind = Some(name),
                        _ => break,
                    }
                    asked.verbose += shown;
                }
                _ if kind.is_none() && !named => break,
                _ => {}
            }
            asked.rest = rest;
            if named {
                // Without a type it is a word for the default one.
                let [name, rest @ ..] = rest else { break };
                kind = Some(name.as_bytes());
                asked.rest = rest;
            }
            if let Some(kind) = kind {
                asked.kind = OsStr::from_bytes(kind).to_owned();
            }
        }
        Ok(asked)
    }
}
fn run(kind: &OsStr, verbose: usize, rest: &[OsString], out: &mut impl Write) -> io::Result<u8> {
    let mut tool = OsString::from("mkfs.");
    tool.push(kind);
    if verbose != 0 {
        writeln!(out, "mkfs from Wonderland {}", env!("CARGO_PKG_VERSION"))?;
        for word in std::iter::once(&tool).chain(rest) {
            out.write_all(word.as_bytes())?;
            out.write_all(b" ")?
        }
        writeln!(out)?;
        out.flush()?;
        if verbose > 1 {
            return Ok(0);
        }
    }
    if kind == "minix" {
        let args = std::iter::once(tool).chain(rest.iter().cloned());
        let done = mkfs_minix::main(args) == ExitCode::SUCCESS;
        return Ok(if done { 0 } else { 8 });
    }
    match Command::new(&tool).args(rest).status() {
        Ok(status) => Ok(status.code().unwrap_or(1) as u8),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let line = [
                b"mkfs: failed to execute " as &[u8],
                tool.as_bytes(),
                b": No such file or directory\n",
            ];
            bu_sys::messages().write_all(&line.concat())?;
            Ok(1)
        }
        Err(e) => Err(e),
    }
}

#[test]
fn the_type_ends_the_words_of_mkfs() {
    let read = |line: &str| {
        let words: Vec<_> = line.split(' ').map(OsString::from).collect();
        let asked = Asked::read(&words).unwrap();
        let rest = asked.rest.join(OsStr::new(" "));
        let text = |s: OsString| s.into_string().unwrap();
        (text(asked.kind), asked.verbose, text(rest))
    };
    let got = |kind: &str, verbose, rest: &str| (kind.to_owned(), verbose, rest.to_owned());
    // What the original does.
    assert_eq!(read("-t ext4 -L x -q disk"), got("ext4", 0, "-L x -q disk"));
    assert_eq!(
        read("-L x -t ext4 disk"),
        got("ext2", 0, "-L x -t ext4 disk")
    );
    assert_eq!(read("-Vt ext4 disk"), got("ext4", 1, "disk"));
    assert_eq!(read("-VV -text3 -- disk 40"), got("ext3", 2, "disk 40"));
    assert_eq!(read("--type=vfat disk"), got("vfat", 0, "disk"));
    assert_eq!(read("-tV"), got("V", 0, ""));
    assert_eq!(Asked::read(&["-V".into()]).err(), Some("version"));
}
