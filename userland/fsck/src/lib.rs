#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
    process::ExitCode,
};
mod running;
mod signatures;
mod volume;
use running::{Report, Runner, Way};
use volume::{Table, Types};
const HELP: &str = "Usage: fsck [-A] [-t TYPES] [-C [FD]] [-r [FD]] [-lMNPRsTV] [CHECKER_OPTIONS]
            [VOLUME...] [-- CHECKER_WORDS]
A VOLUME is a device, an image, LABEL=NAME, UUID=ID, or a directory of the table.
  -A        Walk the filesystem table in pass order
  -t TYPES  Select comma-separated types, or prefix with no to exclude
  -C [FD]   Have the checkers of ext2, ext3, and ext4 show their progress
  -r [FD]   Report the status, memory, and time of each checker
  -l        Lock the disk against other runs with -l, when it is one that turns
  -M        Pass over what is mounted
  -N, -V    Preview the invocation or show it while running
  -T, -R    Omit the heading or skip the root entry with -A
  -P        Check the root entry beside others of its pass, not first
  -s        Check one volume at a time, not those on different disks together
  -h, --help     Show this guide
      --version  Show the version
Every other option goes to the checker, such as -f, -n, -p, -y, and -v.
";
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("fsck");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let mut asked = Asked::default();
    match asked.read(&args) {
        Ok(None) => {}
        Ok(Some("help")) => return diag.help(HELP, 0),
        Ok(Some(_)) => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        Err(e) => return diag.usage(&e, 16),
    }
    let mut out = bu_sys::stdout();
    match run(asked, &mut out).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 1),
    }
}

/// What the command line asks for.
#[derive(Default)]
struct Asked {
    all: bool,
    preview: bool,
    untitled: bool,
    rootless: bool,
    verbose: bool,
    unmounted: bool,
    serial: bool,
    /// Check the root beside the others of its pass.
    beside: bool,
    lock: bool,
    types: Types,
    /// The descriptor of -C.
    progress: Option<i32>,
    /// Whether -r is there, and its descriptor.
    report: Option<Option<i32>>,
    images: Vec<OsString>,
    /// What goes to the checker.
    words: Vec<OsString>,
}
impl Asked {
    /// The answer names the guide or the version when one is wanted.
    fn read(&mut self, args: &[OsString]) -> Result<Option<&'static str>, String> {
        let mut args = args.iter();
        // Whether the next word can be the value of an option for the checker.
        let mut open = false;
        while let Some(arg) = args.next() {
            let word = arg.as_bytes();
            match word {
                b"--" => {
                    self.words.extend(args.by_ref().cloned());
                    break;
                }
                b"--help" | b"-h" => return Ok(Some("help")),
                b"--version" => return Ok(Some("version")),
                [b'-', b'-', ..] => {
                    return Err(format!("unrecognized option '{}'", arg.to_string_lossy()))
                }
                [b'-', _, ..] => open = self.letters(&word[1..], &mut args)?,
                // The words of the checker are told from images by their slash,
                // but a file here can have none.
                _ if open && !word.contains(&b'/') => {
                    self.words.push(arg.clone());
                    open = false;
                }
                _ => {
                    self.images.push(arg.clone());
                    open = false;
                }
            }
        }
        Ok(None)
    }
    /// Read a word of options in one letter each. Those of the checker stay
    /// together.
    fn letters(
        &mut self,
        word: &[u8],
        args: &mut std::slice::Iter<'_, OsString>,
    ) -> Result<bool, String> {
        let mut kept = vec![b'-'];
        for (i, &c) in word.iter().enumerate() {
            let rest = &word[i + 1..];
            match c {
                b'A' => self.all = true,
                b'M' => self.unmounted = true,
                b'N' => self.preview = true,
                b'R' => self.rootless = true,
                b'T' => self.untitled = true,
                b'V' => self.verbose = true,
                b's' => self.serial = true,
                b'P' => self.beside = true,
                b'l' => self.lock = true,
                b't' => {
                    let value = if rest.is_empty() {
                        args.next().cloned()
                    } else {
                        Some(OsStr::from_bytes(rest).to_owned())
                    };
                    self.types = Types::new(&value.ok_or("option requires an argument -- 't'")?)?;
                    break;
                }
                b'C' => {
                    let fd = descriptor(rest, args);
                    self.progress = Some(fd.unwrap_or(0));
                    if fd.is_some() && !rest.is_empty() {
                        break;
                    }
                }
                b'r' => {
                    let fd = descriptor(rest, args);
                    self.report = Some(fd);
                    if fd.is_none() && !rest.is_empty() {
                        let rest = String::from_utf8_lossy(rest);
                        return Err(format!("invalid argument of -r: '{rest}'"));
                    }
                    break;
                }
                _ => kept.push(c),
            }
        }
        // These take no value with any checker.
        let open = kept.iter().any(|c| !b"-afnpvy".contains(c));
        if kept.len() > 1 {
            self.words.push(OsString::from_vec(kept));
        }
        Ok(open)
    }
}
/// The number that can stand behind an option, in the same word or as the next.
fn descriptor(rest: &[u8], args: &mut std::slice::Iter<'_, OsString>) -> Option<i32> {
    let number = |s: &[u8]| {
        let digits = s.iter().all(u8::is_ascii_digit);
        std::str::from_utf8(s).ok().filter(|_| digits)?.parse().ok()
    };
    if !rest.is_empty() {
        return number(rest);
    }
    let fd = number(args.as_slice().first()?.as_bytes());
    if fd.is_some() {
        args.next();
    }
    fd
}
fn joined(first: &str, then: &OsStr) -> OsString {
    let mut all = OsString::from(first);
    all.push(then);
    all
}

/// Write a message of this command.
fn say(parts: &[&[u8]]) -> io::Result<()> {
    let line = [b"fsck: ", &parts.concat()[..], b"\n"].concat();
    bu_sys::messages().write_all(&line)
}
/// What the checker of MINIX, which is built in, calls these options. It has none
/// that says to change nothing, so there is no answer when that is asked for with
/// its opposite.
fn minix(words: &[OsString]) -> Option<Vec<OsString>> {
    let (mut own, mut read, mut repair) = (Vec::new(), false, false);
    for word in words {
        match word.as_bytes() {
            [b'-', letters @ ..] if letters.iter().all(|c| b"afnpy".contains(c)) => {
                read |= letters.contains(&b'n');
                if letters.iter().any(|c| b"apy".contains(c)) {
                    own.push("-a".into());
                    repair = true;
                }
                if letters.contains(&b'f') {
                    own.push("-f".into());
                }
            }
            _ => own.push(word.clone()),
        }
    }
    (!read || !repair).then_some(own)
}
fn run(asked: Asked, out: &mut impl Write) -> io::Result<u8> {
    // Without a volume to check, the table is checked one after the other.
    let all = asked.all || asked.images.is_empty();
    if all && !asked.images.is_empty() {
        say(&[b"-A checks what the filesystem table lists, and not a volume named beside it"])?;
        return Ok(16);
    }
    if !asked.untitled {
        writeln!(out, "fsck from Wonderland {}", env!("CARGO_PKG_VERSION"))?
    }
    out.flush()?;
    let mut way = Way {
        serial: asked.serial || !asked.all && all,
        lock: asked.lock,
        report: match asked.report {
            None => None,
            Some(None) => Some(Report::Text),
            Some(Some(fd)) => match bu_sys::shell::duplicate_number(fd) {
                Ok(copy) => Some(Report::Fields(copy.into())),
                Err(e) => {
                    let text = bu_diag::file_error(&e);
                    say(&[format!("invalid argument of -r: {fd}: {text}").as_bytes()])?;
                    return Ok(8);
                }
            },
        },
        words: asked.words,
        preview: asked.preview,
        verbose: asked.verbose,
        progress: asked.progress,
    };
    if way.lock && (all || asked.images.len() > 1) {
        say(&[b"the -l option can be used with one device only -- ignore"])?;
        way.lock = false;
    }
    // A volume can be checked by its path without the table.
    let table = match Table::read() {
        Err(_) if !all => Table::default(),
        table => table?,
    };
    let mut status = 0;
    let mut passes = if all {
        table.walk(
            &asked.types,
            asked.rootless,
            asked.beside,
            out,
            asked.verbose,
        )?
    } else {
        let mut volumes = Vec::new();
        for name in &asked.images {
            match table.volume(name, &asked.types)? {
                Ok(volume) => volumes.push(volume),
                // Without its device, this can be the wrong command altogether.
                Err(code) if bu_probe::tags::split(name).is_some() => return Ok(code),
                Err(code) => status |= code,
            }
        }
        vec![volumes]
    };
    if asked.unmounted {
        for volumes in &mut passes {
            volumes.retain(|v| {
                bu_probe::in_use(Path::new(&v.path)).ok().flatten() != Some(bu_probe::Use::Mounted)
            });
        }
    }
    if all && asked.verbose {
        writeln!(out, "Checking all file systems.")?;
    }
    let mut runner = Runner::new(&way, out)?;
    for volumes in passes {
        runner.pass(volumes)?;
    }
    Ok(status | runner.end())
}

#[test]
fn the_words_of_the_checker_are_told_from_our_own() {
    let read = |line: &str| {
        let mut asked = Asked::default();
        let words: Vec<_> = line.split(' ').map(OsString::from).collect();
        asked.read(&words).unwrap();
        let show = |words: &[OsString]| words.join(OsStr::new(" ")).into_string().unwrap();
        (show(&asked.words), show(&asked.images), asked.progress)
    };
    let got = |words: &str, images: &str| (words.to_owned(), images.to_owned(), None);
    // The first four are what the original does with a device.
    assert_eq!(read("-Tfyt ext4 /dev/x"), got("-fy", "/dev/x"));
    assert_eq!(read("-y -b 8193 /dev/x -v"), got("-y -b 8193 -v", "/dev/x"));
    assert_eq!(read("/dev/x -- -v /y"), got("-v /y", "/dev/x"));
    assert_eq!(read("-C 5 /dev/x").2, Some(5));
    // A file has no need of a slash.
    assert_eq!(read("-fy disk"), got("-fy", "disk"));
    assert_eq!(read("-C disk").1, "disk");
}
#[test]
fn only_the_built_in_checker_has_its_options_read() {
    let read = |line: &str| minix(&line.split(' ').map(OsString::from).collect::<Vec<_>>());
    assert_eq!(read("-fy"), Some(vec!["-a".into(), "-f".into()]));
    assert_eq!(read("-n -l"), Some(vec!["-l".into()]));
    assert_eq!(read("--variant=standard").unwrap().len(), 1);
    assert!(read("-n -y").is_none() && read("-fna").is_none());
}
