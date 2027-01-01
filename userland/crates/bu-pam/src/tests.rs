//! What a stack of rules comes to, and that damaged rules open nothing. pam_debug.so answers
//! as its arguments say. `tests/stacks.py` holds the same up to Debian's libpam.
use crate::{modules, Code, Ended, Flags, Handle, Item, Secret, Talk};
use std::{fs, path::PathBuf, time::Duration};

/// A program whose user has these answers, the last one first.
#[derive(Default)]
struct Nobody {
    answers: Vec<&'static str>,
    shown: String,
    waited: Duration,
}
impl Talk for Nobody {
    fn ask(&mut self, _: bool, prompt: &[u8]) -> Result<Secret, Ended> {
        self.shown += &String::from_utf8_lossy(prompt);
        self.answers.pop().map(|answer| Secret(answer.into())).ok_or(Ended)
    }
    fn tell(&mut self, _: bool, text: &[u8]) {
        self.shown += &format!("{}\n", String::from_utf8_lossy(text));
    }
    fn wait(&mut self, time: Duration) {
        self.waited += time;
    }
}

/// A root directory with these files in /etc/pam.d, which goes when this does.
struct Root(PathBuf);
impl Root {
    fn new(name: &str, files: &[(&str, &[u8])]) -> Self {
        let root = std::env::temp_dir().join(format!("bu-pam-{name}-{}", std::process::id()));
        fs::create_dir_all(root.join("etc/pam.d")).unwrap();
        for (name, text) in files {
            fs::write(root.join("etc/pam.d").join(name), text).unwrap();
        }
        Self(root)
    }
    fn start(&self) -> Result<Handle, Code> {
        Handle::start_with(&self.0, "test", "t", Some(b"root"), modules::find)
    }
    /// The answer about who somebody is, or the one of a program without rules.
    fn authenticate(&self) -> Code {
        self.start().map_or_else(|code| code, |mut pam| pam.authenticate(&mut Nobody::default(), Flags::default()))
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A rule of auth with a module that answers with this word.
fn rule(control: &str, word: &str) -> String {
    format!("auth {control} pam_debug.so auth={word}\n")
}

#[test]
fn controls() {
    let yes = Code::Success;
    for (number, (rules, expected)) in [
        (rule("required", "success"), yes),
        (rule("required", "auth_err") + &rule("required", "success"), Code::AuthErr),
        (rule("required", "auth_err") + &rule("sufficient", "success"), Code::AuthErr),
        (rule("sufficient", "success") + &rule("required", "auth_err"), yes),
        (rule("sufficient", "auth_err") + &rule("required", "success"), yes),
        (rule("requisite", "maxtries") + &rule("required", "auth_err"), Code::MaxTries),
        // Without an answer that counts, nobody gets in.
        (rule("optional", "auth_err"), Code::PermDenied),
        (rule("sufficient", "auth_err"), Code::PermDenied),
        (rule("required", "ignore"), Code::PermDenied),
        (String::new(), Code::PermDenied),
        // Debian's own common-auth.
        (rule("[success=1 default=ignore]", "success") + &rule("requisite", "auth_err") + &rule("required", "success"), yes),
        (rule("[success=1 default=ignore]", "auth_err") + &rule("requisite", "auth_err") + &rule("required", "success"), Code::AuthErr),
        // A jump behind the end, and controls with mistakes.
        (rule("[success=2 default=ignore]", "success") + &rule("required", "success"), Code::PermDenied),
        (rule("requird", "success"), Code::PermDenied),
        (rule("[success=ok", "success"), Code::PermDenied),
        (rule("[success]", "success"), Code::PermDenied),
        (rule("[success=0]", "success"), Code::PermDenied),
        (rule("[reset=ok]", "success"), Code::PermDenied),
        (rule("[default=ok]", "auth_err"), Code::AuthErr),
        // A module that nobody has.
        ("auth required pam_second_factor.so\n".to_owned() + &rule("required", "success"), Code::ModuleUnknown),
        ("auth sufficient pam_second_factor.so\n".to_owned(), Code::PermDenied),
        ("-auth required pam_second_factor.so\n".to_owned() + &rule("required", "success"), Code::ModuleUnknown),
        ("auth [success=ok module_unknown=ignore default=bad] pam_second_factor.so\n".to_owned() + &rule("required", "success"), yes),
        ("auth required /opt/ours/pam_permit.so\n".to_owned(), Code::ModuleUnknown),
        ("auth required /usr/lib/security/pam_permit.so\n".to_owned(), yes),
        ("auth required\n".to_owned() + &rule("required", "success"), Code::PermDenied),
        ("auht required pam_permit.so\n".to_owned() + &rule("required", "success"), Code::PermDenied),
        ("AUTH Required \\\n  pam_debug.so auth=success # yes\n".to_owned(), yes),
    ].into_iter().enumerate() {
        let root = Root::new("controls", &[("t", rules.as_bytes()), ("other", b"")]);
        assert_eq!(root.authenticate(), expected, "{number}: {rules}");
    }
}

#[test]
fn files_that_are_damaged_open_nothing() {
    let good = rule("required", "success");
    for (name, files) in [
        ("cut in a continued line", vec![("t", format!("{good}auth required \\"))]),
        ("a zero byte", vec![("t", format!("{good}\0"))]),
        ("too large", vec![("t", good.clone() + &"#".repeat(1 << 20))]),
        ("too many rules", vec![("t", good.repeat(10_001))]),
        ("no include", vec![("t", format!("{good}@include gone\n"))]),
        ("no file of a kind", vec![("t", format!("auth include gone\n{good}"))]),
        ("no substack", vec![("t", format!("auth substack gone\n{good}"))]),
        ("a circle", vec![("t", format!("{good}@include t\n"))]),
        ("a circle of a kind", vec![("t", format!("{good}auth include t\n"))]),
        ("a substack that is cut", vec![("t", format!("auth substack u\n{good}")), ("u", format!("{good}auth \\"))]),
        ("nothing", vec![]),
    ] {
        let files: Vec<_> = files.iter().map(|(name, text)| (*name, text.as_bytes())).collect();
        assert!(!Root::new("damaged", &files).authenticate().is_success(), "{name}");
    }
    // What is there and cannot be read is not as if it were missing.
    let root = Root::new("folder", &[("other", good.as_bytes())]);
    assert_eq!(root.authenticate(), Code::Success);
    fs::create_dir(root.0.join("etc/pam.d/t")).unwrap();
    assert_eq!(root.authenticate(), Code::Abort);
}

/// Whether there are rules and where they are read is one question.
#[test]
fn each_place_with_rules_has_rules() {
    let good = rule("required", "success");
    let line = format!("t {good}");
    let (own, package, file) = ("etc/pam.d/t", "usr/lib/pam.d/t", "etc/pam.conf");
    for (at, (files, governs, expected)) in [
        (vec![], false, Code::Abort),
        (vec![(own, &good)], true, Code::Success),
        (vec![(package, &good)], true, Code::Success),
        (vec![("usr/lib/pam.d/u", &good)], true, Code::Abort),
        (vec![(file, &line)], true, Code::Success),
        (vec![("usr/lib/pam.d/u", &good), (file, &line)], true, Code::Abort),
        // A file in the place of the folder.
        (vec![("etc/pam.d", &good)], true, Code::Abort),
        (vec![("usr/lib/pam.d", &good)], true, Code::Abort),
    ].into_iter().enumerate() {
        let root = Root(std::env::temp_dir().join(format!("bu-pam-places-{at}-{}", std::process::id())));
        fs::create_dir_all(&root.0).unwrap();
        for (path, text) in files {
            let path = root.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        assert_eq!((crate::governs(&root.0), root.authenticate()), (governs, expected), "{at}");
    }
}

#[test]
fn a_session_closes_the_way_it_opened() {
    let rules = b"session [success=1 default=ignore] pam_debug.so open_session=success close_session=session_err\n\
        session required pam_debug.so close_session=session_err\nsession required pam_debug.so\n";
    let mut pam = Root::new("session", &[("t", rules)]).start().unwrap();
    let mut talk = Nobody::default();
    assert_eq!(pam.open(&mut talk, Flags::default()), Code::Success);
    assert_eq!(pam.close(&mut talk, Flags::default()), Code::Success);
    assert_eq!(talk.shown, "open_session=success\nclose_session=session_err\n");
    // The other kinds have no rules, not even in `other`.
    assert_eq!(pam.account(&mut talk, Flags::default()), Code::PermDenied);
}

#[test]
fn a_refusal_waits_and_forgets_the_password() {
    let rules = b"auth optional pam_faildelay.so delay=4000000\nauth required pam_exec.so expose_authtok /none\n";
    let mut pam = Root::new("refusal", &[("t", rules)]).start().unwrap();
    let mut talk = Nobody { answers: vec!["secret"], ..Nobody::default() };
    assert_eq!(pam.authenticate(&mut talk, Flags::default()), Code::SystemErr);
    assert!(pam.token.is_none() && pam.variables(None).is_empty());
    assert!((2..=6).contains(&talk.waited.as_secs()), "{:?}", talk.waited);
    assert!(talk.shown.starts_with("Password: /none failed"), "{}", talk.shown);
    // Nobody answers.
    assert_eq!(pam.authenticate(&mut talk, Flags::default()), Code::AuthErr);
}

#[test]
fn a_program_of_the_rules_gets_nothing_that_a_user_wrote() {
    let root = Root::new("variables", &[("other", b"")]);
    let conf = root.0.join("env.conf");
    fs::write(&conf, "MIXED DEFAULT=${MINE}-more\nWHOLE DEFAULT=${OURS}-more\nLD_PRELOAD DEFAULT=/ours.so\nPYTHONPATH DEFAULT=/ours\n").unwrap();
    let env = format!("session required pam_env.so readenv=0 conffile={}\n", conf.display());
    fs::write(root.0.join("etc/pam.d/t"), env + "session required pam_exec.so stdout /usr/bin/env\n").unwrap();
    let mut pam = root.start().unwrap();
    for (name, value) in [("OURS", "1"), ("PATH", "/ours"), ("GONE", "1"), ("CODE", "() { :; }")] {
        pam.set_variable(name.as_bytes(), Some(value.as_bytes()));
    }
    for (name, value) in [("MINE", Some("2")), ("PATH", Some("/mine")), ("LD_AUDIT", Some("/mine.so")), ("GONE", None)] {
        pam.set_users_variable(0, name.as_bytes(), value.map(str::as_bytes));
    }
    pam.set_users_variable(1, b"THEIRS", Some(b"3"));
    let mut talk = Nobody::default();
    assert_eq!(pam.open(&mut talk, Flags::default()), Code::Success);
    let mut got: Vec<_> = talk.shown.lines().filter(|line| !line.starts_with("PAM_") && !line.starts_with("__CF")).collect();
    got.sort_unstable();
    assert_eq!(got, ["GONE=1", "OURS=1", "PATH=/ours", "WHOLE=1-more"]);
    // A session of the user gets all of it, and one of anybody else only what the system has.
    let session = |user| {
        let mut all: Vec<_> = pam.variables(user).iter().map(|(name, value)| format!("{}={}", name.escape_ascii(), value.escape_ascii())).collect();
        all.sort_unstable();
        all.join(" ")
    };
    let system = "CODE=() { :; } GONE=1 LD_PRELOAD=/ours.so OURS=1 PATH=/ours PYTHONPATH=/ours";
    assert_eq!(session(Some(0)), "CODE=() { :; } LD_AUDIT=/mine.so LD_PRELOAD=/ours.so MINE=2 MIXED=2-more OURS=1 PATH=/mine PYTHONPATH=/ours WHOLE=1-more");
    assert_eq!(session(Some(1)), format!("{system} THEIRS=3 WHOLE=1-more"));
    for user in [None, Some(2)] {
        assert_eq!(session(user), format!("{system} WHOLE=1-more"));
    }
}

#[test]
fn a_name_is_asked_for_once() {
    let rules = b"auth required pam_permit.so\nauth required pam_permit.so\n";
    let root = Root::new("name", &[("t", rules)]);
    let mut pam = Handle::start_with(&root.0, "test", "/x/T", None, modules::find).unwrap();
    pam.set(Item::UserPrompt, Some(b"who? "));
    let mut talk = Nobody { answers: vec!["ann"], ..Nobody::default() };
    assert_eq!(pam.authenticate(&mut talk, Flags::default()), Code::Success);
    assert_eq!((pam.item(Item::User), &talk.shown[..]), (Some(&b"ann"[..]), "who? "));
    assert!(Handle::start_with(&root.0, "test", "..", None, modules::find).is_err(), "no file and no other");
}

/// The rules of FreeBSD, with their four places.
#[test]
fn rules_of_freebsd() {
    let ask = |files: &[(&str, &str)], what: &str| {
        let root = Root::new("freebsd", &[]);
        fs::remove_dir(root.0.join("etc/pam.d")).unwrap();
        for (name, text) in files {
            let path = root.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        assert_eq!(crate::openpam::governs(&root.0), !files.is_empty());
        let mut pam = match Handle::start_on_freebsd(&root.0, "test", "t", Some(b"root")) {
            Ok(pam) => pam,
            Err(code) => return code,
        };
        let mut talk = Nobody::default();
        match what {
            "auth" => pam.authenticate(&mut talk, Flags::default()),
            "account" => pam.account(&mut talk, Flags::default()),
            "credentials" => {
                assert_eq!(pam.authenticate(&mut talk, Flags::default()), Code::Success);
                pam.credentials(&mut talk, true, Flags::default())
            }
            _ => pam.open(&mut talk, Flags::default()),
        }
    };
    let (yes, no) = (Code::Success, Code::AuthErr);
    let auth = |text: &str| ask(&[("etc/pam.d/t", text)], "auth");
    let (good, bad) = ("auth required pam_permit.so\n", "auth required pam_deny.so\n");
    for (rules, expected) in [
        (good.to_owned(), yes),
        (format!("{good}{bad}"), no),
        (format!("auth binding pam_permit.so\n{bad}"), yes),
        (format!("auth binding pam_deny.so\n{good}"), no),
        (format!("{bad}auth binding pam_permit.so\n"), no),
        (format!("auth sufficient pam_deny.so\n{good}"), yes),
        ("auth sufficient pam_deny.so\n".into(), Code::PermDenied),
        // A module that nobody has, and those of Linux alone.
        (format!("auth required pam_radius.so\n{good}"), Code::ModuleUnknown),
        (format!("auth required pam_faillock.so\n{good}"), Code::ModuleUnknown),
        (format!("auth sufficient pam_krb5.so no_warn try_first_pass\n{good}"), yes),
        ("auth required /usr/lib/pam_permit.so\nauth required /usr/local/lib/pam_permit.so".into(), yes),
        ("auth required /opt/pam_permit.so\n".into(), Code::ModuleUnknown),
        ("auth \"required\" 'pam_permit.so' \\\n debug # so\n".into(), yes),
        // A dash, for what may be missing.
        (format!("-auth required pam_radius.so\n-auth include gone\n{good}"), yes),
        (format!("-{bad}{good}"), no),
        ("-auth required pam_radius.so\n".into(), Code::PermDenied),
        // One mistake, and nobody gets in.
        (format!("{good}auth requird pam_permit.so\n"), Code::Abort),
        (format!("{good}auht required pam_permit.so\n"), Code::Abort),
        (format!("{good}auth required\n"), Code::Abort),
        (format!("{good}auth [success=ok] pam_permit.so\n"), Code::Abort),
        (format!("{good}auth include t\n"), Code::Abort),
        (format!("{good}auth include gone\n"), Code::Abort),
        (format!("{good}auth required 'pam_permit.so\n"), Code::Abort),
        (good.repeat(10_001), Code::Abort),
        (String::new(), Code::PermDenied),
    ] {
        assert_eq!(auth(&rules), expected, "{}", &rules[..rules.len().min(200)]);
    }
    // The rule that is enough for a login does not end the call for the credentials.
    let credentials = |text: &str| ask(&[("etc/pam.d/t", text)], "credentials");
    for word in ["sufficient", "binding"] {
        let enough = format!("auth {word} pam_permit.so\n");
        assert_eq!(credentials(&format!("{enough}{bad}")), Code::CredErr, "{word}");
        assert_eq!(credentials(&format!("{enough}{good}")), yes, "{word}");
    }
    // The first place that has the service counts, and only without one `other`.
    let (one, line) = ("usr/local/etc/pam.d/t", "etc/pam.conf");
    assert_eq!(ask(&[("etc/pam.d/x", bad), (one, good)], "auth"), yes);
    assert_eq!(ask(&[(line, "x auth required pam_deny.so\nt auth required pam_permit.so\n"), (one, bad)], "auth"), yes);
    assert_eq!(ask(&[(line, "x auth required pam_permit.so\n"), (one, bad)], "auth"), no);
    assert_eq!(ask(&[("etc/pam.d/other", good), (one, bad)], "auth"), no);
    assert_eq!(ask(&[("etc/pam.d/other", good)], "auth"), yes);
    assert_eq!(ask(&[("etc/pam.d/t", "auth include system\n"), ("etc/pam.d/system", "auth required pam_permit.so\naccount required pam_deny.so\n")], "auth"), yes);
    assert_eq!(ask(&[], "auth"), Code::Abort);
    // What sshd's rules there have for accounts and sessions.
    assert_eq!(ask(&[("etc/pam.d/t", "account required pam_login_access.so accessfile=/none/such\n")], "account"), Code::Abort);
    assert_eq!(ask(&[("etc/pam.d/t", "session required pam_permit.so\n")], "session"), yes);
    assert_eq!(ask(&[("etc/pam.d/t", "session required pam_ssh.so\n")], "session"), Code::ModuleUnknown);
}
