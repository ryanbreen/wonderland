#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};
const HELP: &str =
    "Usage: fsck [-A] [-t TYPES] [-C[FD]] [-MNRTVs] [CHECKER_OPTIONS] [IMAGE...] [-- CHECKER_WORDS]
  -A        Walk the filesystem table in pass order
  -t TYPES  Select comma-separated types, or prefix with no to exclude
  -C[FD]    Have the checkers of ext2, ext3, and ext4 show their progress
  -M        Pass over what is mounted
  -N, -V    Preview the invocation or show it while running
  -T, -R    Omit the heading or skip the root entry with -A
  -s        Check one image at a time, as is always done
  -h, --help     Show this guide
      --version  Show the version
Every other option goes to the checker, such as -f, -n, -p, -y, and -v.
";
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("fsck");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let mut asked = Asked::default();
    match asked.read(&args) {
        Ok(None) => {}
        Ok(Some("help")) => return diag.help(HELP, 0),
        Ok(Some(_)) => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        Err(e) => return diag.usage(&e, 1),
    }
    let mut out = io::stdout().lock();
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
    types: Option<OsString>,
    progress: Option<OsString>,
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
                b's' => {}
                b't' => {
                    let value = if rest.is_empty() {
                        args.next().cloned()
                    } else {
                        Some(OsStr::from_bytes(rest).to_owned())
                    };
                    self.types = Some(value.ok_or("option requires an argument -- 't'")?);
                    break;
                }
                b'C' => {
                    let number = |s: &[u8]| !s.is_empty() && s.iter().all(u8::is_ascii_digit);
                    let mut fd = OsStr::new("0");
                    if number(rest) {
                        fd = OsStr::from_bytes(rest);
                    } else if let Some(next) = args.as_slice().first() {
                        if rest.is_empty() && number(next.as_bytes()) {
                            args.next();
                            fd = next;
                        }
                    }
                    self.progress = Some(joined("-C", fd));
                    if number(rest) {
                        break;
                    }
                }
                b'l' | b'P' | b'r' => {
                    return Err(format!("option not supported -- '{}'", char::from(c)))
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
fn joined(first: &str, then: &OsStr) -> OsString {
    let mut all = OsString::from(first);
    all.push(then);
    all
}

/// The checker of a type, in one of the directories of PATH.
fn checker(kind: &OsStr) -> Option<PathBuf> {
    let name = joined("fsck.", kind);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
}
/// The filesystem types with a checker in Wonderland.
fn checked(kind: &OsStr) -> bool {
    matches!(
        kind.as_bytes(),
        b"minix" | b"ext2" | b"ext3" | b"ext4" | b"vfat" | b"fat"
    )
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
    let types = asked.types.as_deref();
    let all = asked.all || asked.images.is_empty();
    if all && !asked.images.is_empty() {
        return Ok(16);
    }
    if !asked.untitled {
        writeln!(out, "fsck from Wonderland {}", env!("CARGO_PKG_VERSION"))?
    }
    let mut jobs = Vec::new();
    if all {
        // FSTAB_FILE steers this walk; the operand branch below does not read it.
        let table = std::env::var_os("FSTAB_FILE").unwrap_or_else(|| "/etc/fstab".into());
        // A missing table gives an empty walk, as for the reference (case no-table).
        let mut rows = match bu_mount::read(&table, false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            rows => rows?,
        };
        rows.sort_by_key(|r| (r.target != "/", r.pass));
        for row in rows {
            if row.pass == 0
                || row.target == "/" && asked.rootless
                || row.kind == "swap"
                || row.kind == "ignore"
                || types.is_some_and(|t| !bu_mount::matches(t, &row.kind))
                // The walk passes over a type without a checker (case
                // unknown-type). The probe resolves auto (case auto-entry).
                || row.kind != "auto" && !checked(&row.kind) && checker(&row.kind).is_none()
            {
                continue;
            }
            if row
                .options
                .as_bytes()
                .split(|&b| b == b',')
                .any(|s| s == b"nofail")
                && matches!(std::fs::metadata(&row.source), Err(e) if e.kind() == io::ErrorKind::NotFound)
            {
                continue;
            }
            jobs.push((row.source, row.target, row.kind));
        }
    } else {
        // An operand's checker comes from -t or the probe (test operand.rs).
        for path in &asked.images {
            let hint = types
                .filter(|s| {
                    !s.as_bytes().contains(&b',')
                        && !s.as_bytes().starts_with(b"no")
                        && !s.as_bytes().starts_with(b"!")
                })
                .unwrap_or(OsStr::new("auto"));
            jobs.push((path.clone(), path.clone(), hint.to_owned()))
        }
    }
    let mut status = 0;
    for (i, (path, mount, mut kind)) in jobs.into_iter().enumerate() {
        if asked.unmounted
            && bu_probe::in_use(Path::new(&path)).ok().flatten() == Some(bu_probe::Use::Mounted)
        {
            continue;
        }
        // Only an image of unknown type is opened here, to probe it. With a
        // known type the checker opens the image and reports a failure
        // itself (cases missing and missing-bytes).
        if kind == "auto" {
            let mut file = match bu_probe::image(Path::new(&path), false) {
                Ok(f) => f,
                Err(e) => {
                    io::stderr().write_all(
                        &[
                            b"fsck: " as &[u8],
                            path.as_bytes(),
                            b": ",
                            bu_diag::file_error(&e).as_bytes(),
                            b"\n",
                        ]
                        .concat(),
                    )?;
                    status |= 8;
                    continue;
                }
            };
            let sig = bu_probe::identify(&mut file)?;
            let Some(fs) = sig.iter().find(|s| !s.partition) else {
                status |= 8;
                continue;
            };
            kind = fs.kind.into();
        }
        let found = checker(&kind);
        if !checked(&kind) && found.is_none() {
            status |= 8;
            continue;
        }
        let mut words = asked.words.clone();
        if let Some(progress) = &asked.progress {
            if matches!(kind.as_bytes(), b"ext2" | b"ext3" | b"ext4") {
                words.push(progress.clone());
            }
        }
        let tool = joined("fsck.", &kind);
        if asked.preview || asked.verbose {
            let place = found
                .clone()
                .unwrap_or_else(|| Path::new("/usr/sbin").join(&tool));
            out.write_all(b"[")?;
            out.write_all(place.as_os_str().as_bytes())?;
            write!(out, " ({}) -- ", i + 1)?;
            out.write_all(mount.as_bytes())?;
            out.write_all(b"] ")?;
            for word in std::iter::once(&tool).chain(&words).chain([&path]) {
                out.write_all(word.as_bytes())?;
                out.write_all(b" ")?;
            }
            writeln!(out)?;
            out.flush()?;
            if asked.preview {
                continue;
            }
        }
        // A name must not pass for an option.
        let end = path.as_bytes().starts_with(b"-").then(|| "--".into());
        let last = end.into_iter().chain([path]);
        if kind == "minix" {
            let Some(words) = minix(&words) else {
                status |= 16;
                continue;
            };
            status |= fsck_minix::execute(std::iter::once(tool).chain(words).chain(last));
        } else {
            status |= Command::new(tool)
                .args(words)
                .args(last)
                .status()
                .ok()
                .and_then(|s| s.code())
                .unwrap_or(8) as u8;
        }
    }
    Ok(status)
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
    assert_eq!(read("-C 5 /dev/x").2, Some("-C5".into()));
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
