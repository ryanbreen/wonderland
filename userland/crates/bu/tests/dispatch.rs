use std::ffi::OsStr;
use std::os::unix::process::ExitStatusExt;
use std::os::unix::{ffi::OsStrExt, process::CommandExt};
use std::path::Path;
use std::process::{Command, Output};
use std::{fs, io};

fn bu() -> Command {
    Command::new(env!("CARGO_BIN_EXE_bu"))
}

/// A child makes the copy. If this process wrote it, a child that another test
/// starts meanwhile could hold it open, and it would not run (ETXTBSY).
fn copy_bu(to: &Path) {
    let from = env!("CARGO_BIN_EXE_bu");
    assert!(bu().args(["cp", from]).arg(to).status().unwrap().success());
}

#[test]
fn basename_selects_command_and_preserves_status() {
    let out = bu()
        .arg0("/bin/grep")
        .arg("needle")
        .arg("/dev/null")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.is_empty());
}

#[test]
fn subcommand_becomes_argv_zero_and_keeps_bytes() {
    let out = bu()
        .args(["awk", "BEGIN { print ARGV[0], ARGV[1] }"])
        .arg(OsStr::from_bytes(b"x\xff"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"awk x\xff\n");
    assert!(out.stderr.is_empty());
}

/// `exec -a` gives a program another name, and it still runs as itself. A script is not the
/// program that reads it, whatever command has its name.
#[cfg(not(target_os = "breenix"))]
#[test]
fn a_link_runs_its_command_under_any_name() {
    let dir = std::env::temp_dir().join(format!("bu-started-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let link = |name: &str| {
        let link = dir.join(name);
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_bu"), &link).unwrap();
        link
    };
    let (echo, bash) = (link("echo"), link("bash"));
    let script = dir.join("cat");
    let text = format!("#!{}\necho \"read by ${{BASH_VERSION:+bash}}\"\n", bash.display());
    let write = "printf %s \"$1\" > \"$2\" && chmod +x \"$2\"";
    let wrote = bu().args(["bash", "-c", write, "_", &text]).arg(&script).status();
    assert!(wrote.unwrap().success());
    // egrep is a link to grep, which is a file here.
    copy_bu(&dir.join("grep"));
    std::os::unix::fs::symlink("grep", dir.join("egrep")).unwrap();
    let search = "cd \"$1\" && for grep in ./egrep \"$1/egrep\"; do echo b | $grep 'a|b'; done";
    let found = bu().args(["bash", "-c", search, "_"]).arg(&dir).output().unwrap();
    assert_eq!(found.stdout, b"b\nb\n", "{found:?}");
    let run = |program: &Path, name: &str, args: &[&str]| {
        let out = Command::new(program).arg0(name).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let ran = [
        run(&echo, "foo", &["one"]),
        run(&echo, "-foo", &["two"]),
        run(&echo, "true", &["three"]),
        run(&echo, "bu", &["four"]),
        run(&bash, "foo", &["-c", "echo $0"]),
        run(&script, "cat", &[]),
    ];
    fs::remove_dir_all(dir).unwrap();
    let said = |text: &str| (Some(0), format!("{text}\n"));
    assert_eq!(ran, ["one", "two", "three", "four", "foo", "read by bash"].map(said));
}

/// login(1) starts a shell under its name after a dash, and psh is sh and ash too.
#[test]
fn shell_names_start_shells() {
    for name in [
        "psh",
        "-psh",
        "sh",
        "-sh",
        "ash",
        "/bin/sh",
        "bash",
        "/bin/bash",
    ] {
        let out = bu()
            .arg0(name)
            .args(["-c", "echo \"$0\""])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{name}: {out:?}");
        assert_eq!(out.stdout, format!("{name}\n").as_bytes(), "{name}");
    }
    // The same names work as the first operand, and $0 is still the name given.
    for name in ["psh", "sh", "ash", "bash"] {
        let out = bu().args([name, "-c", "echo \"$0\""]).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "bu {name}: {out:?}");
        assert_eq!(out.stdout, format!("{name}\n").as_bytes(), "bu {name}");
    }
    let out = bu().arg0("-nologin").output().unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    // The dash stands for a login shell only in the invoked name.
    let out = bu().arg("-true").output().unwrap();
    assert_eq!(out.status.code(), Some(127), "{out:?}");
}

#[test]
fn version_option_prints_the_release() {
    let out = bu().arg("--version").output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let release = include_str!("../../../CORE-RELEASE")
        .lines()
        .last()
        .unwrap();
    assert!(release.starts_with(|c: char| c.is_ascii_digit()));
    assert_eq!(
        out.stdout,
        format!("bu (Wonderland) {release}\n").as_bytes()
    );
    assert!(out.stderr.is_empty());
}

#[test]
fn unknown_name_is_reported_verbatim() {
    let out = bu().arg(OsStr::from_bytes(b"bad\xff")).output().unwrap();
    assert_eq!(out.status.code(), Some(127));
    assert_eq!(out.stderr, b"bu: unknown command: bad\xff\n");
    assert!(out.stdout.is_empty());
}

#[test]
fn installed_names_match_list_and_preserve_existing_files() {
    let list = bu().arg("--list").output().unwrap();
    assert!(list.status.success());
    let names = std::str::from_utf8(&list.stdout)
        .unwrap()
        .lines()
        .collect::<Vec<_>>();
    let commands = include_str!("../../../core.tsv")
        .lines()
        .filter(|s| !s.starts_with('#') && !s.contains('/'))
        .collect::<Vec<_>>();
    for command in &commands {
        assert!(names.contains(command), "missing {command}");
    }
    #[cfg(not(target_os = "breenix"))]
    {
        // The portable mirror ships core.tsv without the guest layout. The
        // layout links each fsck-TYPE and mkfs-TYPE under both spellings.
        // setarch(8) also answers to the names of the personas it sets, and dos2unix and
        // unix2dos to those for the line breaks of a Mac.
        let mut expected = ["[", "c++filt", "mklost+found"]
            .into_iter()
            .chain(["linux32", "linux64", "uname26", "i386", "x86_64"])
            .chain(["mac2unix", "unix2mac"])
            .map(str::to_owned)
            .collect::<Vec<_>>();
        for command in commands {
            expected.push(command.to_owned());
            if command.starts_with("fsck-") || command.starts_with("mkfs-") {
                expected.push(command.replacen('-', ".", 1));
            }
        }
        expected.sort_unstable();
        assert_eq!(names, expected);
    }
    for mode in ["--symlink", "--hardlink"] {
        let dir = std::env::temp_dir().join(format!("bu-{}-{mode}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        // A hard link needs the executable on the same filesystem.
        let exe = dir.join("bin/bu");
        fs::create_dir(dir.join("bin")).unwrap();
        copy_bu(&dir.join("bin/real"));
        std::os::unix::fs::symlink("real", &exe).unwrap();
        let install = || {
            Command::new(&exe)
                .arg("--install")
                .arg(&dir)
                .args([mode, "--privileged", "--object-tools"])
                .output()
                .unwrap()
        };
        let result = install();
        assert!(result.status.success(), "{result:?}");
        // The other two are bin and rbash, the name of bash that --list leaves out.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), names.len() + 2);
        for name in &names {
            let path = dir.join(name);
            assert!(path.is_file());
            assert_eq!(path.is_symlink(), mode == "--symlink");
        }
        assert!(Command::new(dir.join("["))
            .args(["x", "]"])
            .status()
            .unwrap()
            .success());
        // The link says that it is restricted, and not the name that a program gives it. On
        // FreeBSD, a name of a command counts through a hard link.
        let named = cfg!(target_os = "freebsd") && mode == "--hardlink";
        for name in ["rbash", "bash", "-bash"] {
            let mut restricted = Command::new(dir.join("rbash"));
            let restricted = restricted
                .arg0(name)
                .args(["--noprofile", "-c", "echo $0; cd /"]);
            let restricted = restricted.output().unwrap();
            let status = i32::from(name == "rbash" || !named);
            assert_eq!(restricted.status.code(), Some(status), "{restricted:?}");
            assert_eq!(restricted.stdout, format!("{name}\n").as_bytes());
        }
        assert_eq!(
            Command::new(dir.join("false")).status().unwrap().code(),
            Some(1)
        );
        // A second run keeps the links to this bu, and puts back a missing one.
        fs::remove_file(dir.join("yes")).unwrap();
        let again = install();
        assert!(again.status.success(), "{again:?}");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), names.len() + 2);
        // It never replaces anything else, not even a link to another program.
        let first = dir.join(names[0]);
        let refused = format!(
            "bu: {} exists and is not a link to this bu; remove it, or choose another folder\n",
            first.display()
        );
        fs::remove_file(&first).unwrap();
        fs::write(&first, b"keep").unwrap();
        let out = install();
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(String::from_utf8(out.stderr).unwrap(), refused);
        assert_eq!(fs::read(&first).unwrap(), b"keep");
        for target in ["/bin/sh", "/nonexistent"] {
            fs::remove_file(&first).unwrap();
            std::os::unix::fs::symlink(target, &first).unwrap();
            let out = install();
            assert_eq!(String::from_utf8(out.stderr).unwrap(), refused);
            assert_eq!(fs::read_link(&first).unwrap(), Path::new(target));
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

/// sudo and the other names that take a set-user-ID bit are left out unless asked for.
#[test]
fn install_leaves_privileged_names_out() {
    let dir = std::env::temp_dir().join(format!("bu-plain-{}", std::process::id()));
    let out = bu().arg("--install").arg(&dir).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let said = String::from_utf8(out.stdout).unwrap();
    // The names are on the indented lines.
    let named: Vec<_> = said
        .lines()
        .filter(|line| line.starts_with("  "))
        .flat_map(str::split_whitespace)
        .collect();
    for name in ["sudo", "su", "passwd", "newgrp", "mount", "crontab"] {
        assert!(named.contains(&name), "{said}");
    }
    // Apple's linker rejects the archives that these write.
    for name in [
        "ar", "ranlib", "nm", "strip", "size", "objcopy", "objdump", "readelf",
    ] {
        assert_eq!(named.contains(&name), cfg!(target_os = "macos"), "{said}");
    }
    assert_eq!(said.contains("--object-tools"), cfg!(target_os = "macos"));
    let list = bu().arg("--list").output().unwrap().stdout;
    let list = String::from_utf8(list).unwrap();
    for name in list.lines() {
        assert_eq!(dir.join(name).exists(), !named.contains(&name), "{name}");
    }
    assert!(named.iter().all(|name| list.lines().any(|n| n == *name)));
    fs::remove_dir_all(dir).unwrap();
    for bad in [&["--other"][..], &["--symlink", "--hardlink"], &[]] {
        let mut cmd = bu();
        cmd.arg("--install")
            .args(bad.first().map(|_| "unused"))
            .args(bad);
        assert_eq!(cmd.output().unwrap().status.code(), Some(2), "{bad:?}");
    }
}

/// teapot and waxseal answer to nginx and certbot. Their messages then begin with that name, and
/// say all the same whose they are.
#[test]
fn the_originals_names_are_linked_when_asked_for() {
    let root = std::env::temp_dir().join(format!("bu-originals-{}", std::process::id()));
    let (plain, all) = (root.join("plain"), root.join("all"));
    for (dir, options) in [(&plain, &[][..]), (&all, &["--original-names"])] {
        let out = bu().arg("--install").arg(dir).args(options).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8(out.stdout).unwrap();
        assert_eq!(said.contains("--original-names"), options.is_empty(), "{said}");
        for name in ["nginx", "certbot"] {
            assert_eq!(dir.join(name).is_symlink(), !options.is_empty(), "{name}");
        }
        assert!(dir.join("teapot").is_symlink() && dir.join("waxseal").is_symlink());
    }
    let said = |name: &str, words: &[&str]| {
        let out = Command::new(all.join(name)).args(words).output().unwrap();
        String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
    };
    for (name, words, start) in [
        ("nginx", &["-v"][..], "nginx version: teapot/"),
        ("teapot", &["-v"], "teapot version: teapot/"),
        ("nginx", &["-x"], "nginx: invalid option"),
        ("teapot", &["-x"], "teapot: invalid option"),
        ("nginx", &["--version"], "teapot (Wonderland) "),
        ("certbot", &["--version"], "certbot: waxseal (Wonderland) "),
        ("certbot", &["--help"], "usage: certbot ["),
        ("waxseal", &["--help"], "usage: waxseal ["),
    ] {
        let said = said(name, words);
        assert!(said.starts_with(start), "{name} {words:?}: {said}");
    }
    assert!(said("nginx", &["-v"]).ends_with(", compatible with nginx/1.26.3\n"));
    let of_one = bu().args(["nginx", "-v"]).output().unwrap().stderr;
    assert!(of_one.starts_with(b"nginx version: teapot/"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn hard_links_replace_symbolic_links_to_this_bu() {
    let dir = std::env::temp_dir().join(format!("bu-again-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("bu");
    copy_bu(&exe);
    let links = dir.join("links");
    for (mode, symbolic) in [("--symlink", true), ("--hardlink", false)] {
        let out = Command::new(&exe)
            .arg("--install")
            .arg(&links)
            .arg(mode)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(links.join("ls").is_symlink(), symbolic);
        // Nothing is left of the temporary name.
        assert!(!fs::read_dir(&links).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .as_bytes()
            .starts_with(b".")));
    }
    // A folder that takes no links is named, not the first command.
    let file = dir.join("file");
    fs::write(&file, b"").unwrap();
    let out = bu().arg("--install").arg(&file).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains(file.to_str().unwrap()), "{said}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn help_goes_to_standard_output() {
    let out = bu().arg("--help").output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.starts_with(b"Usage: bu COMMAND"));
    assert!(out.stderr.is_empty());
}

/// `bu --list | head` stops as quietly as `ls | head`.
#[test]
fn own_output_stops_quietly_on_a_closed_pipe() {
    for option in ["--list", "--help", "--version"] {
        let (reader, writer) = io::pipe().unwrap();
        drop(reader);
        let out = bu().arg(option).stdout(writer).output().unwrap();
        assert_eq!(out.status.signal(), Some(bu_sys::signal::SIGPIPE));
        assert!(out.stderr.is_empty(), "{option}: {out:?}");
    }
}

/// A set-user-ID bit on the file that holds every command must open none of them.
#[test]
fn set_id_run_is_refused() {
    use std::os::unix::fs::{chown, symlink, PermissionsExt};

    let dir = std::env::temp_dir().join(format!("bu-set-id-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("bu");
    copy_bu(&exe);
    symlink("bu", dir.join("id")).unwrap();
    // Root can give the file to another user or group. Anyone else can use a
    // second group of their own, and an account without one cannot test this.
    let text = |out: Output| String::from_utf8(out.stdout).unwrap();
    let root = text(bu().args(["id", "-u"]).output().unwrap()).trim() == "0";
    let own = text(bu().args(["id", "-g"]).output().unwrap());
    let groups = text(bu().args(["id", "-G"]).output().unwrap());
    let other = groups.split_whitespace().find(|group| *group != own.trim());
    let mut modes = Vec::new();
    if root {
        modes.extend([(Some(65534), None, 0o4755), (Some(0), Some(65534), 0o2755)]);
    } else if let Some(group) = other {
        modes.push((None, Some(group.parse().unwrap()), 0o2755));
    }
    for (user, group, mode) in modes {
        chown(&exe, user, group).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(mode)).unwrap();
        // A file system mounted nosuid ignores the bit, and the IDs stay.
        let ids = Command::new(&exe).arg("id").output().unwrap();
        if ids.status.success() && ids.stdout == bu().arg("id").output().unwrap().stdout {
            continue;
        }
        for args in [&["true"][..], &["--version"]] {
            let out = Command::new(&exe).args(args).output().unwrap();
            assert_eq!(out.status.code(), Some(126), "{mode:o} {args:?}: {out:?}");
        }
        let out = Command::new(dir.join("id")).output().unwrap();
        assert_eq!(out.status.code(), Some(126), "{mode:o}: {out:?}");
        assert!(out.stdout.is_empty());
        assert!(out.stderr.starts_with(b"bu: refusing to run set-user-ID"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn install_through_relative_symlink_to_sibling_directory() {
    use std::os::unix::fs::{symlink, MetadataExt};

    let root = std::env::temp_dir().join(format!("bu-relative-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("bin")).unwrap();
    fs::create_dir(root.join("lib")).unwrap();
    let real = root.join("lib/bu");
    copy_bu(&real);
    symlink("../lib/bu", root.join("bin/bu")).unwrap();
    for mode in ["--hardlink", "--symlink"] {
        let dir = root.join(mode);
        let install = Command::new(root.join("bin/bu"))
            .arg("--install")
            .arg(&dir)
            .arg(mode)
            .output()
            .unwrap();
        assert!(install.status.success(), "{install:?}");
        let clear = dir.join("clear");
        assert_eq!(clear.is_symlink(), mode == "--symlink");
        assert_eq!(
            clear.metadata().unwrap().ino(),
            real.metadata().unwrap().ino()
        );
        let out = Command::new(clear).arg("-x").output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, b"\x1b[H\x1b[2J");
    }
    fs::remove_dir_all(root).unwrap();
}

fn closed_pipe(name: &str, option: &str, ignored: bool) -> Output {
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    let mut cmd = bu();
    if ignored {
        // The Rust test process ignores SIGPIPE. Command normally resets it.
        bu_sys::preserve_sigpipe(&mut cmd);
    }
    cmd.arg0(name).arg(option).stdout(writer).output().unwrap()
}

#[test]
fn standalone_pipe_dispositions() {
    let pipe = Some(bu_sys::signal::SIGPIPE);
    for (name, option) in [
        ("yes", "x"),
        ("nice", "--help"),
        ("strings", "--help"),
        ("cpio", "--help"),
        ("cpio", "--version"),
        ("tar", "--show-defaults"),
    ] {
        let out = closed_pipe(name, option, false);
        assert_eq!(out.status.signal(), pipe, "{name} {option}: {out:?}");
        assert!(out.stderr.is_empty(), "{name} {option}: {out:?}");
    }
    // Captured from Debian's: some report the failed write, and the others go on.
    for (name, option, status, message) in [
        ("yes", "x", 1, "yes: standard output: Broken pipe\n"),
        ("cat", "--help", 1, "cat: write error: Broken pipe\n"),
        ("strings", "--help", 0, ""),
        ("lsblk", "--help", 0, ""),
        ("tar", "--show-defaults", 0, ""),
    ] {
        let out = closed_pipe(name, option, true);
        assert_eq!(out.status.code(), Some(status), "{name} {option}: {out:?}");
        assert_eq!(out.stderr, message.as_bytes(), "{name} {option}");
    }
}

#[test]
fn closed_output_statuses() {
    let mut codes = Vec::new();
    for name in ["vi", "view"] {
        let (reader, writer) = io::pipe().unwrap();
        drop(reader);
        let out = bu().args([name, "a", "b"]).stdout(writer).output().unwrap();
        codes.push((name, out.status.code()));
    }
    for args in [
        &["kill"][..],
        &["cpio", "-o"],
        &["xargs", "--show-limits", "-r"],
        &["tar", "tf", "/dev/null"],
        &["reset"],
    ] {
        let (reader, writer) = io::pipe().unwrap();
        drop(reader);
        let mut cmd = bu();
        // Detach reset from any controlling terminal.
        bu_sys::launch::new_session(&mut cmd, false);
        let out = cmd.args(args).stderr(writer).output().unwrap();
        codes.push((args[0], out.status.code()));
    }
    // cpio and tar ignore SIGPIPE while they work, and the others end by it.
    assert_eq!(
        codes,
        [
            ("vi", Some(1)),
            ("view", Some(1)),
            ("kill", None),
            ("cpio", Some(0)),
            ("xargs", None),
            ("tar", Some(2)),
            ("reset", None),
        ]
    );
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
#[test]
fn nested_flock_keeps_its_name() {
    for mode in ["--symlink", "--hardlink"] {
        let dir = std::env::temp_dir().join(format!("nested-{}-{mode}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("bu");
        copy_bu(&exe);
        assert!(Command::new(exe)
            .arg("--install")
            .arg(&dir)
            .arg(mode)
            .status()
            .unwrap()
            .success());
        let out = Command::new(dir.join("flock"))
            .current_dir(&dir)
            .args([
                "-x",
                "lock",
                "/proc/self/exe",
                "-n",
                "-E",
                "42",
                "lock",
                "true",
            ])
            .output()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(out.status.code(), Some(42), "{mode}: {out:?}");
        assert!(out.stderr.is_empty());
    }
}
