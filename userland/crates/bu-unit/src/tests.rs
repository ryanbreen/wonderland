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
    fs::write(outside.join("x.service"), "[Install]\nWantedBy=a.target\n").unwrap();
    fs::create_dir_all(root.0.join("etc/systemd")).unwrap();
    std::os::unix::fs::symlink(&outside, root.0.join("etc/systemd/system")).unwrap();
    let made = units.mask(&["y.service"], How::default());
    let read = units.contents(Path::new("/etc/systemd/system/x.service"));
    let count = fs::read_dir(&outside).unwrap().count();
    fs::remove_dir_all(&outside).unwrap();
    assert!(count == 1 && read.is_err(), "{made:?}");
}

/// Nobody can have a call wait by what stands in the place of a unit.
#[test]
fn a_pipe_is_no_unit_file() {
    let root = Root::new("pipe");
    let path = root.0.join("etc/systemd/system/web.service.d");
    fs::create_dir_all(&path).unwrap();
    root.unit("web.service", "WantedBy=a.target");
    let name = std::ffi::CString::new(path.join("1.conf").to_str().unwrap()).unwrap();
    let at = At {
        parent: None,
        name: Path::new(name.to_str().unwrap()),
    };
    at.make_node(0o010_644, 0).unwrap();
    let units = root.units();
    assert!(units
        .contents(Path::new("/etc/systemd/system/web.service.d/1.conf"))
        .is_err());
    assert_eq!(root.state("web.service"), "disabled");
}

#[test]
fn a_link_to_null_does_not_enable() {
    let root = Root::new("null");
    root.unit("web.service", "WantedBy=a.target");
    for (place, to) in [
        ("etc", NULL),
        ("run", "/usr/lib/systemd/system/web.service"),
    ] {
        let dir = root.0.join(place).join("systemd/system/a.target.wants");
        fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(to, dir.join("web.service")).unwrap();
    }
    assert_eq!(root.state("web.service"), "disabled");
}

/// What no unit reads is somebody's own.
#[test]
fn revert_leaves_what_is_not_read() {
    let root = Root::new("revert");
    root.unit("web.service", "WantedBy=a.target");
    let dir = root.0.join("etc/systemd/system/web.service.d");
    fs::create_dir_all(dir.join("old.conf")).unwrap();
    for name in ["1.conf", ".1.conf.swp", "notes"] {
        fs::write(dir.join(name), "[Unit]\n").unwrap();
    }
    let out = root.units().revert(&["web.service"]);
    assert!(!out.failed() && out.changes.len() == 1, "{out:?}");
    let mut left: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, [".1.conf.swp", "notes", "old.conf"]);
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

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}
fn link(root: &Root, path: &str, to: &str) {
    let path = root.0.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(to, path).unwrap();
}

/// The order is that of Debian's manager for the same files: each pair of folders got one name.
#[test]
fn the_strongest_drop_in_of_a_name_is_read() {
    let root = Root::new("dropins");
    root.unit("p-q-r@.service", "");
    link(&root, "etc/systemd/system/al-q@.service", "p-q-r@.service");
    let of = |names: &[&str]| {
        let dirs = ["etc", "usr/lib"].into_iter();
        let one = |dir: &str, name: &&str| format!("{dir}/systemd/system/{name}service.d");
        dirs.flat_map(|dir| names.iter().map(move |name| one(dir, name)))
            .collect::<Vec<_>>()
    };
    let mut order = of(&["p-q-r@x.", "p-q-r@.", "p-q-.", "p-."]);
    order.extend(of(&["al-q@x.", "al-q@.", "al-."]));
    order.extend(of(&[""]));
    let mut wanted = Vec::new();
    for (strong, a) in order.iter().enumerate() {
        for (weak, b) in order.iter().enumerate().skip(strong + 1) {
            let file = format!("{strong:02}-{weak:02}.conf");
            root.file(&format!("{a}/{file}"), "[Unit]\n");
            root.file(&format!("{b}/{file}"), "[Unit]\n");
            wanted.push(PathBuf::from(format!("/{a}/{file}")));
        }
    }
    // Neither of these is for this unit.
    root.file("etc/systemd/system/p-q-r-.service.d/a.conf", "[Unit]\n");
    root.file("etc/systemd/system/socket.d/a.conf", "[Unit]\n");
    let units = root.units();
    for asked in ["p-q-r@x.service", "al-q@x.service"] {
        assert_eq!(units.dropins(&name(asked)), wanted);
    }
    let real = units.unit(&name("al-q@x.service")).unwrap();
    assert_eq!(real.name, name("p-q-r@x.service"));
    assert_eq!(units.names_of(&name("al-q@x.service")).len(), 2);
}

/// What Debian's manager said of the same links. Only the name of a link counts.
#[test]
fn links_hang_units_on_others() {
    let root = Root::new("hung");
    root.unit("p-q@.service", "");
    root.unit("n.service", "");
    root.unit("w1.service", "");
    link(&root, "etc/systemd/system/al-q@.service", "p-q@.service");
    let etc = |path: &str, to: &str| link(&root, &format!("etc/systemd/system/{path}"), to);
    let units = |of: &str| {
        let hung = root.units().hung(&name(of));
        let text = |(kind, name): &(&str, Name)| format!("{kind} {name}");
        hung.iter().map(text).collect::<Vec<_>>()
    };
    etc("p-q@.service.wants/w1.service", "../w1.service");
    etc("p-q@x.service.wants/w2.service", "../w2.service");
    etc("al-q@.service.wants/w3.service", "../w3.service");
    etc("al-q@x.service.requires/w4.service", "../w4.service");
    etc("p-.service.wants/w5.service", "../w5.service");
    etc("service.wants/w6.service", "../w6.service");
    let all = ["2", "1", "5", "3", "6"].map(|n| format!("wants w{n}.service"));
    let mut all = all.to_vec();
    all.push("requires w4.service".into());
    assert_eq!(units("p-q@x.service"), all);
    assert_eq!(units("al-q@x.service"), all);
    root.file("etc/systemd/system/n.service.wants/w1.service", "[Unit]\n");
    etc("n.service.wants/w2.service", "/nowhere/w9.service");
    etc("n.service.wants/p-q@.service", "../p-q@.service");
    link(
        &root,
        "usr/lib/systemd/system/n.service.wants/w7.service",
        "../w7.service",
    );
    link(
        &root,
        "usr/lib/systemd/system/n.service.wants/w8.service",
        "../w8.service",
    );
    etc("n.service.wants/w7.service", "/dev/null");
    let own = ["p-q@n", "w2", "w8", "w6"].map(|n| format!("wants {n}.service"));
    assert_eq!(units("n.service"), own);
}

#[test]
fn units_can_be_there_without_a_file() {
    let root = Root::new("also");
    root.unit("web.service", "WantedBy=own.target");
    let (web, how) = (["web.service"], How::default());
    let missing = root.units().depend("own.target", &web, "wants", how);
    assert!(missing.failed_or_missing());
    let units = root.units().also(["own.target"]);
    let made = units.depend("own.target", &web, "wants", how);
    assert!(matches!(&made.changes[..], [Change::Made(..)]), "{made:?}");
    assert!(units.enable(&web, how).changes.is_empty());
    assert_eq!(units.set_default("own.target").changes.len(), 1);
    assert_eq!(units.default().unwrap(), name("own.target"));
    for (text, state) in [
        ("own.target", State::Static),
        ("default.target", State::Alias),
        ("other.target", State::NotFound),
    ] {
        assert_eq!(units.state(&name(text)).unwrap(), state, "{text}");
    }
    let links = units.links_to(&name("web.service"), how);
    assert_eq!(
        links,
        [root
            .0
            .join("etc/systemd/system/own.target.wants/web.service")]
    );
    assert!(links[0].is_symlink());
}

/// Packages of a system whose /lib is a folder of its own have units in it.
#[test]
fn a_lib_of_its_own_has_units() {
    let root = Root::new("lib");
    root.file("lib/systemd/system/old.service", "[Service]\n");
    root.file("lib/systemd/system/both.service", "[Service]\n");
    root.unit("both.service", "");
    let units = root.units();
    let path = |text: &str| units.unit(&name(text)).unwrap().path;
    assert_eq!(
        path("old.service"),
        Path::new("/lib/systemd/system/old.service")
    );
    assert_eq!(
        path("both.service"),
        Path::new("/usr/lib/systemd/system/both.service")
    );
}

/// What Debian's manager made of the same words.
#[test]
fn specifiers_are_replaced() {
    let root = Root::new("words");
    root.file("etc/os-release", "ID=debian\nVERSION_ID=\"13\"\n");
    root.file("etc/machine-info", "PRETTY_HOSTNAME=\"My Pretty Box\"\n");
    root.file("etc/passwd", "root:x:0:0:root:/root:/bin/bash\n");
    let units = root.units();
    let file = Path::new("/etc/systemd/system/s-t@.service");
    let say = |of: &str, text: &str| units.resolve(text, &name(of), Some(file)).ok();
    let words = "C%C D%D E%E f%f h%h i%i I%I j%j J%J L%L n%n N%N o%o p%p P%P S%S s%s t%t u%u U%U w%w y%y Y%Y q%q d%d %%";
    let said = r"C/var/cache D/usr/share E/etc f/a/b-c h/root ia-b\x2dc Ia/b-c jt Jt L/var/log ns-t@a-b\x2dc.service Ns-t@a-b\x2dc odebian ps-t Ps/t S/var/lib s/bin/bash t/run uroot U0 w13 y/etc/systemd/system/s-t@.service Y/etc/systemd/system qMy Pretty Box d/run/credentials/s-t@a-b\x2dc.service %";
    assert_eq!(say(r"s-t@a-b\x2dc.service", words).as_deref(), Some(said));
    assert_eq!(say(r"s-t@\x2dx.service", "f%f").as_deref(), Some("f/-x"));
    assert_eq!(say("s-t.service", "f%f a%").as_deref(), Some("f/s/t a%"));
    assert_eq!(say(r"s-t@bad\xzz.service", "f%f"), None);
    assert_eq!(say("s.service", "%e"), None);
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
                    let place = specifiers::Place {
                        root: Path::new("/"),
                        user: false,
                        file: None,
                    };
                    let _ = specifiers::resolve(&word, &name, &place);
                    let found = meant(&word, "service");
                    let _ = (Name::new(&found.name), unescape(&word));
                }
            }
        }
    });
}
