//! What a capture cannot show: a freeze that succeeds, and the request the
//! kernel gets. The capture's kernel cannot freeze its tmpfs or procfs, and
//! the cases never freeze a filesystem a guest is using.
use super::*;

#[derive(Default)]
struct Fake {
    calls: Vec<bool>,
    answer: Option<i32>,
    /// The directories keep their real parents, so the package's own
    /// directory is not a mount root; otherwise each is one.
    unmounted: bool,
}

impl Kernel for Fake {
    fn open(&mut self, path: &OsStr) -> io::Result<File> {
        File::open(path)
    }
    fn parent(&mut self, path: &OsStr) -> io::Result<(u64, u64)> {
        if self.unmounted {
            System.parent(path)
        } else {
            Ok((u64::MAX, 0))
        }
    }
    fn freeze(&mut self, _: &File, freeze: bool) -> io::Result<()> {
        self.calls.push(freeze);
        match self.answer {
            Some(errno) => Err(io::Error::from_raw_os_error(errno)),
            None => Ok(()),
        }
    }
}

fn call(fake: &mut Fake, args: &[&str]) -> (u8, String, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = run(&args, fake, &mut out, &mut err);
    (status, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

fn directory() -> String {
    env!("CARGO_MANIFEST_DIR").to_owned()
}

#[test]
fn a_freeze_and_a_thaw_are_silent() {
    let mut fake = Fake::default();
    assert_eq!(call(&mut fake, &["-f", &directory()]), (0, String::new(), String::new()));
    assert_eq!(call(&mut fake, &["--unfreeze", &directory()]), (0, String::new(), String::new()));
    assert_eq!(fake.calls, [true, false]);
}

#[test]
fn a_second_freeze_reports_the_kernel_answer() {
    // fsfreeze(8) names no errno: Linux and Breenix answer EBUSY for a mount
    // that is already frozen, and EPERM for a caller who is not root.
    const EBUSY: i32 = 16;
    let mut fake = Fake { answer: Some(EBUSY), ..Fake::default() };
    let (status, out, err) = call(&mut fake, &["-f", &directory()]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert_eq!(err, format!("fsfreeze: {}: freeze failed: Device or resource busy\n", directory()));
}

#[test]
fn nothing_reaches_the_kernel_before_the_checks_pass() {
    let mut fake = Fake::default();
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let (status, _, err) = call(&mut fake, &["-f", file]);
    assert_eq!((status, err), (1, format!("fsfreeze: {file}: is not a directory\n")));
    assert_eq!(call(&mut fake, &["-f", "-u", &directory()]).0, 1);
    assert_eq!(call(&mut fake, &[&directory()]).0, 1);
    assert!(fake.calls.is_empty());
}

#[test]
fn a_freeze_needs_the_root_of_a_mount() {
    // /mnt/data whose volume is absent: a plain directory on the filesystem
    // below. The freeze is refused before the request; a thaw goes ahead.
    let mut fake = Fake { unmounted: true, ..Fake::default() };
    let (status, out, err) = call(&mut fake, &["-f", &directory()]);
    assert_eq!((status, out.as_str()), (1, ""));
    assert_eq!(err, format!("fsfreeze: {}: is not a mount point\n", directory()));
    assert!(fake.calls.is_empty());
    assert_eq!(call(&mut fake, &["-u", &directory()]).0, 0);
    assert_eq!(fake.calls, [false]);
}

#[test]
fn mount_roots() {
    let id = |path: &str| {
        let meta = fs::metadata(path).unwrap();
        (meta.dev(), meta.ino())
    };
    let root = OsStr::new("/");
    assert!(mount_root(id("/"), System.parent(root).unwrap()));
    let package = directory();
    assert!(!mount_root(id(&package), System.parent(OsStr::new(&package)).unwrap()));
    assert!(mount_root((5, 2), (3, 7)));
    assert!(!mount_root((5, 9), (5, 7)));
}

#[test]
fn help_and_version() {
    let mut fake = Fake::default();
    let (status, out, _) = call(&mut fake, &["-h"]);
    assert_eq!(status, 0);
    assert!(out.starts_with("\nUsage:\n fsfreeze [options] <mountpoint>\n"));
    let (status, out, _) = call(&mut fake, &["-V"]);
    assert_eq!(status, 0);
    assert!(out.starts_with("fsfreeze (Wonderland) "));
}
