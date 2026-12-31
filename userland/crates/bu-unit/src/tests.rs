use super::*;

#[test]
fn names_have_their_parts() {
    let name = Name::new("getty@tty1.service").unwrap();
    assert_eq!(
        (name.prefix(), name.instance(), name.kind()),
        ("getty", Some("tty1"), "service")
    );
    assert_eq!(name.template().unwrap().as_str(), "getty@.service");
    assert!(name.template().unwrap().is_template());
    assert_eq!(Name::new("a-b-c@x.mount").unwrap().last(), "c");
    let long = "x".repeat(248);
    assert!(Name::new(&format!("{long}.mount")).is_some());
    for wrong in [
        "",
        "cron",
        ".service",
        "@.service",
        "a b.service",
        "a/b.service",
        "a.exe",
        &format!("{long}.service"),
    ] {
        assert_eq!(Name::new(wrong), None, "{wrong}");
    }
}

/// The examples of systemd.unit(5).
#[test]
fn escapes_go_both_ways() {
    assert_eq!(escape_path(b"/foo//bar/baz/"), "foo-bar-baz");
    assert_eq!(escape_path(b"/"), "-");
    assert_eq!(escape_path(b"/dev/sda"), "dev-sda");
    assert_eq!(escape(b".a b-c"), "\\x2ea\\x20b\\x2dc");
    let all: Vec<u8> = (0..=255).collect();
    assert_eq!(unescape(&escape(&all)).unwrap(), all);
    assert_eq!(unescape("\\x2"), None);
    assert_eq!(unescape("\\x+1"), None);
    let said = |word: &str| meant(word, "service").name;
    assert_eq!(said("cron"), "cron.service");
    assert_eq!(said("/dev/sda1"), "dev-sda1.device");
    assert_eq!(said("/home/a b"), "home-a\\x20b.mount");
    assert_eq!(said("a b.timer"), "a\\x20b.timer");
    assert_eq!(
        meant("a b.timer", "service").escaped.as_deref(),
        Some("a\\x20b.timer")
    );
}

/// The example of systemd.syntax(7).
#[test]
fn text_is_read_with_its_comments_and_long_lines() {
    let text = b"[Section A]\nKeyOne=value 1\n\n# a comment\n[Section C]\nKeyThree=value 3\\\n\
        # this line is ignored\n; this line is ignored too\n       value 3 continued\nbare\n";
    let items = text::read(text).unwrap();
    let set = |key: &str, value: &str| text::Item::Set {
        key: key.into(),
        value: value.into(),
    };
    assert_eq!(
        items,
        [
            (1, text::Item::Section("Section A".into())),
            (2, set("KeyOne", "value 1")),
            (5, text::Item::Section("Section C".into())),
            (9, set("KeyThree", "value 3        value 3 continued")),
            (10, text::Item::Bare),
        ]
    );
    assert_eq!(text::read(b"a=b\n[x\n").unwrap_err().0, 2);
    let words = text::words("a 'b c' \"d'e\" f\\x20g h\"i").unwrap();
    assert_eq!(words, ["a", "b c", "d'e", "f\\x20g", "h\"i"]);
    assert_eq!(text::words("a \"b"), None);
}

/// A system of its own that goes away with the test.
struct Root(PathBuf);
impl Root {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("bu-unit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("usr/lib/systemd/system")).unwrap();
        Self(fs::canonicalize(dir).unwrap())
    }
    fn file(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn unit(&self, name: &str, install: &str) {
        let text = format!("[Service]\nExecStart=/bin/true\n[Install]\n{install}\n");
        self.file(&format!("usr/lib/systemd/system/{name}"), &text);
    }
    fn units(&self) -> Units {
        Units::new(Some(&self.0), Scope::System).unwrap()
    }
    fn state(&self, name: &str) -> &'static str {
        let state = self.units().state(&Name::new(name).unwrap());
        state.unwrap().name()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn units_are_enabled_and_disabled() {
    let root = Root::new("enable");
    root.unit("a.target", "");
    root.unit("web.service", "WantedBy=a.target\nAlias=www.service");
    root.unit("tty@.service", "WantedBy=a.target\nDefaultInstance=one");
    assert_eq!(root.state("web.service"), "disabled");
    let made = root
        .units()
        .enable(&["web.service", "tty@.service"], How::default());
    assert_eq!(made.changes.len(), 3, "{made:?}");
    assert_eq!(root.state("web.service"), "enabled");
    assert_eq!(root.state("www.service"), "alias");
    assert_eq!(root.state("tty@.service"), "enabled");
    assert_eq!(root.state("tty@two.service"), "disabled");
    let again = root.units().enable(&["web.service"], How::default());
    assert!(again.changes.is_empty());
    let off = root
        .units()
        .disable(&["web.service", "tty@.service"], How::default());
    assert_eq!(off.changes.len(), 3, "{off:?}");
    assert!(!root.0.join("etc/systemd/system/a.target.wants").exists());
}

#[test]
fn a_missing_unit_stops_the_others() {
    let root = Root::new("missing");
    root.unit("web.service", "WantedBy=a.target");
    let names = ["web.service", "no.service"];
    let out = root.units().enable(&names, How::default());
    assert!(out.failed_or_missing());
    assert_eq!(root.state("web.service"), "disabled");
}

/// Links in a system that lead to its root stay in it.
#[test]
fn links_do_not_leave_the_root() {
    let root = Root::new("inside");
    root.unit("web.service", "WantedBy=a.target");
    fs::create_dir_all(root.0.join("etc/systemd")).unwrap();
    std::os::unix::fs::symlink("/srv/units", root.0.join("etc/systemd/system")).unwrap();
    let out = root.units().enable(&["web.service"], How::default());
    assert!(!out.failed(), "{out:?}");
    let link = root.0.join("srv/units/a.target.wants/web.service");
    assert!(fs::symlink_metadata(link).is_ok());
}

/// Somebody else can put a link in the place of a folder after it was looked at.
#[test]
fn a_folder_that_became_a_link_is_not_gone_through() {
    let root = Root::new("swapped");
    let units = root.units();
    let outside = root.0.with_extension("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(root.0.join("etc")).unwrap();
    std::os::unix::fs::symlink(&outside, root.0.join("etc/systemd")).unwrap();
    let top = units.top.as_ref().unwrap();
    for make in [false, true] {
        assert!(down(top, Path::new("etc/systemd/system"), make).is_err());
        assert!(down(top, Path::new("etc/systemd"), make).is_err());
    }
    let empty = fs::read_dir(&outside).unwrap().next().is_none();
    fs::remove_dir(&outside).unwrap();
    assert!(empty);
    assert!(down(top, Path::new("etc/units/system"), true).is_ok());
    assert!(root.0.join("etc/units/system").is_dir());
}

/// Links from before /lib became one to /usr/lib.
#[test]
fn links_to_the_same_file_are_the_same() {
    let root = Root::new("moved");
    root.unit("ssh.service", "WantedBy=a.target\nAlias=sshd.service");
    root.file("usr/lib/systemd/system-preset/1.preset", "enable *\n");
    let own = root.0.join("etc/systemd/system");
    fs::create_dir_all(own.join("a.target.wants")).unwrap();
    std::os::unix::fs::symlink("usr/lib", root.0.join("lib")).unwrap();
    for name in ["a.target.wants/ssh.service", "sshd.service"] {
        std::os::unix::fs::symlink("/lib/systemd/system/ssh.service", own.join(name)).unwrap();
    }
    let units = root.units();
    let how = How::default();
    let on = [
        units.enable(&["ssh.service"], how),
        units.preset_all(Mode::Full, how),
    ];
    let made = |change: &Change| matches!(change, Change::Made(..) | Change::Failed(_));
    for out in on {
        assert!(!out.changes.iter().any(made), "{out:?}");
    }
    assert_eq!(root.state("sshd.service"), "alias");
    assert_eq!(units.disable(&["ssh.service"], how).changes.len(), 2);
}

#[test]
fn presets_say_what_is_enabled() {
    let root = Root::new("preset");
    root.unit("a.service", "WantedBy=x.target");
    root.unit("b@.service", "WantedBy=x.target");
    root.unit("c.service", "WantedBy=x.target");
    let text = "enable a.*\nenable b@.service one two\ndisable *\nfrob\n";
    root.file("usr/lib/systemd/system-preset/9.preset", text);
    let units = root.units();
    let out = units.preset_all(Mode::Full, How::default());
    let made = |change: &&Change| matches!(change, Change::Made(..));
    assert_eq!(out.changes.iter().filter(made).count(), 3, "{out:?}");
    assert_eq!(units.notes().len(), 1);
    assert_eq!(root.state("b@two.service"), "enabled");
    assert_eq!(root.state("c.service"), "disabled");
}

/// No text makes the reader crash, run on, or take much memory.
#[test]
fn damaged_files_do_no_harm() {
    let good = [
        b"[Unit]\nDescription=x\n[Install]\nWantedBy='a b' \"c\" \\\n# x\n d\\x20e\nAlias=\n"
            .to_vec(),
        b"[Install]\nDefaultInstance=%i\nAlso=%%%n@%Z %p\nWantedBy=\\\\\\\n;\n".to_vec(),
    ];
    let name = Name::new("a-b@c.service").unwrap();
    bu_damage::run("units", 100_000, 1 << 20, &good, |text| {
        for (_, item) in text::read(text).unwrap_or_default() {
            if let text::Item::Set { key, value } = item {
                let mut install = Install::default();
                let _ = install.set(&name, &key, &value, |_| {});
                for word in text::words(&value).unwrap_or_default() {
                    let _ = specifiers::expand(&word, &name, Path::new("/"), (0, "root"));
                    let found = meant(&word, "service");
                    let _ = (Name::new(&found.name), unescape(&word));
                }
            }
        }
    });
}
