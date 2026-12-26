use super::*;

/// A kernel that keeps what it is asked. `fails` names the question that it
/// answers with an error.
#[derive(Default)]
struct Fake {
    current: Option<&'static str>,
    fails: Option<(&'static str, i32)>,
    asked: Vec<String>,
}
impl Fake {
    fn answer(&mut self, name: &str, about: &[&[u8]], text: &str) -> io::Result<Vec<u8>> {
        let about = about.iter().map(|a| format!(" {}", String::from_utf8_lossy(a)));
        self.asked.push(name.to_owned() + &about.collect::<String>());
        match self.fails {
            Some((failing, code)) if failing == name => Err(io::Error::from_raw_os_error(code)),
            _ => Ok(text.as_bytes().to_vec()),
        }
    }
}
impl Kernel for Fake {
    fn current(&mut self) -> io::Result<Vec<u8>> {
        let current = self.current.ok_or_else(|| io::Error::from_raw_os_error(EINVAL))?;
        Ok(current.as_bytes().to_vec())
    }
    fn selinux(&mut self) -> bool {
        self.current.is_some()
    }
    fn file(&mut self, path: &OsStr) -> io::Result<Vec<u8>> {
        self.answer("file", &[path.as_bytes()], "fu:fr:ft:s0")
    }
    fn transition(&mut self, from: &[u8], file: &[u8]) -> io::Result<Vec<u8>> {
        self.answer("transition", &[from, file], "nu:nr:nt:s1")
    }
    fn check(&mut self, context: &[u8]) -> io::Result<()> {
        self.answer("check", &[context], "").map(|_| ())
    }
    fn set(&mut self, context: &[u8]) -> io::Result<()> {
        self.answer("set", &[context], "").map(|_| ())
    }
    fn run(&mut self, command: &OsStr, args: &[&OsStr]) -> io::Error {
        let mut words = vec![command.as_bytes()];
        words.extend(args.iter().map(|a| a.as_bytes()));
        // A command that runs does not come back: here it says so with ESRCH.
        self.answer("run", &words, "").err().unwrap_or_else(|| io::Error::from_raw_os_error(3))
    }
}

fn call(fake: &mut Fake, args: &[&str]) -> (u8, String, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = run("/usr/bin/runcon", &args, fake, &mut out, &mut err);
    // The quotation marks are those of the locale.
    let err = String::from_utf8(err).unwrap().replace(['‘', '’'], "'");
    (status, String::from_utf8(out).unwrap(), err)
}

fn plain() -> Fake {
    Fake::default()
}

#[test]
fn the_refusal_names_the_command_as_invoked() {
    let (status, out, err) = call(&mut plain(), &["a:b:c:d", "true"]);
    assert_eq!((status, out.as_str()), (125, ""));
    assert_eq!(err, "runcon: /usr/bin/runcon may be used only on a SELinux kernel\n");
}

#[test]
fn options_end_at_the_first_operand() {
    // Options after the command belong to the command. Read as runcon's,
    // --help would print the usage and succeed, and -x would be refused
    // as an invalid option.
    let refusal = (125, String::new(), "runcon: /usr/bin/runcon may be used only on a SELinux kernel\n".to_string());
    assert_eq!(call(&mut plain(), &["a:b:c:d", "true", "--help"]), refusal);
    assert_eq!(call(&mut plain(), &["a:b:c:d", "true", "-x"]), refusal);
    // The same options before the context are runcon's.
    assert_eq!(call(&mut plain(), &["--help", "a:b:c:d", "true"]).0, 0);
    assert_eq!(
        call(&mut plain(), &["-x", "a:b:c:d", "true"]).2,
        "runcon: invalid option -- 'x'\nTry 'runcon --help' for more information.\n"
    );
    assert_eq!(call(&mut plain(), &["-t"]).0, 125);
}

/// The questions and messages of the reference, 9.7 in Debian 13, run with a
/// stand-in for libselinux that gives the same answers as this kernel.
#[test]
fn a_command_runs_in_the_context_that_the_options_make() {
    let selinux = || Fake { current: Some("u:r:t:s0"), ..Fake::default() };
    for (args, asked) in [
        (&["a:b:c", "echo", "hi"][..], &["check a:b:c", "set a:b:c", "run echo hi"][..]),
        (&["a:b:c:s0-s1:c0.c5", "true", "-t"], &["check a:b:c:s0-s1:c0.c5", "set a:b:c:s0-s1:c0.c5", "run true -t"]),
        (&["a:b:c:", "true"], &["check a:b:c", "set a:b:c", "run true"]),
        (&["-t", "x", "true"], &["check u:r:x:s0", "set u:r:x:s0", "run true"]),
        (&["-l", "", "-u", "U", "-rR", "true"], &["check U:R:t:", "set U:R:t:", "run true"]),
        (
            &["-c", "--type=x", "/bin/true"],
            &[
                "file /bin/true",
                "transition u:r:t:s0 fu:fr:ft:s0",
                "check nu:nr:x:s1",
                "set nu:nr:x:s1",
                "run /bin/true",
            ],
        ),
    ] {
        let mut fake = selinux();
        assert_eq!(call(&mut fake, args).0, 126, "{args:?}");
        assert_eq!(fake.asked, asked, "{args:?}");
    }
    for (args, message) in [
        (&["a:b", "true"][..], "failed to create security context: 'a:b': Invalid argument"),
        (&["a:b:c d", "true"], "failed to create security context: 'a:b:c d': Invalid argument"),
        (&["-t", "a b", "-r", "e:f", "true"], "failed to set new type: 'a b': Invalid argument"),
        (&["-l", "a\tb", "true"], "failed to set new range: 'a\\tb': Invalid argument"),
        (&["-t", "x", "-t", "y", "true"], "multiple types"),
    ] {
        let mut fake = selinux();
        assert_eq!(call(&mut fake, args), (125, String::new(), format!("runcon: {message}\n")));
        assert!(fake.asked.is_empty(), "{args:?}");
    }
    for (fails, status, message) in [
        (("file", 61), 125, "failed to get security context of 'ls': No data available"),
        (("transition", 13), 125, "failed to compute a new context: Permission denied"),
        (("check", 22), 125, "invalid context: 'nu:nr:nt:s1': Invalid argument"),
        (("set", 13), 125, "unable to set security context 'nu:nr:nt:s1': Permission denied"),
        (("run", 13), 126, "'ls': Permission denied"),
        (("run", 2), 127, "'ls': No such file or directory"),
    ] {
        // Only Linux and Breenix have ENODATA under this number.
        if fails.1 == 61 && !cfg!(target_os = "linux") {
            continue;
        }
        let mut fake = Fake { fails: Some(fails), ..selinux() };
        assert_eq!(call(&mut fake, &["-c", "ls"]), (status, String::new(), format!("runcon: {message}\n")));
    }
}

#[test]
fn a_kernel_with_a_context_shows_it() {
    let mut fake = Fake { current: Some("u:r:t:s0"), ..Fake::default() };
    for args in [&[][..], &["-c"], &["-t", "x"]] {
        assert_eq!(call(&mut fake, args), (0, "u:r:t:s0\n".into(), String::new()));
    }
}

#[test]
fn help_and_version() {
    let (status, out, _) = call(&mut plain(), &["--help"]);
    assert_eq!(status, 0);
    assert!(out.starts_with("Usage: runcon CONTEXT COMMAND [ARG]...\n"));
    let (status, out, _) = call(&mut plain(), &["--version"]);
    assert_eq!(status, 0);
    assert!(out.starts_with("runcon (Wonderland) "));
}

/// The first script on the path has execute permission for others only. The
/// kernel refuses it to its owner, and the shell must not run it either.
#[test]
fn the_shell_runs_the_script_that_the_kernel_found() {
    use std::os::unix::fs::PermissionsExt;
    const ROOT: &str = "RUNCON_TEST_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        // This is the process that becomes the command.
        let path = std::env::join_paths(["refused", "found"].map(|d| std::path::Path::new(&root).join(d))).unwrap();
        panic!("{}", kernel::execute(OsStr::new("job"), &[OsStr::new("word")], Some(&path)));
    }
    let root = std::env::temp_dir().join(format!("runcon-{}", std::process::id()));
    for (place, mode) in [("refused", 0o655), ("found", 0o755)] {
        let file = root.join(place).join("job");
        std::fs::create_dir_all(root.join(place)).unwrap();
        std::fs::write(&file, format!("echo {place} $1\n")).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(mode)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::the_shell_runs_the_script_that_the_kernel_found", "--nocapture"])
        .env(ROOT, &root)
        .output()
        .unwrap();
    // Root may execute a file that anyone may.
    let first = std::process::Command::new(root.join("refused/job")).status();
    let first = !first.is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied);
    std::fs::remove_dir_all(&root).unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.ends_with(if first { "refused word\n" } else { "found word\n" }), "{text}");
}
