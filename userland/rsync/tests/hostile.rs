//! What this side does when the other side lies. The other side is the example `hostile`, with a script of its steps.
//! reference/hostile_copies.py does the same by chance.
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

mod lab;
use lab::{Lab, RSYNC};

/// Get `h:/x/` from a server that follows SCRIPT.
fn pull(lab: &Lab, script: &[&str], args: &[&str]) -> (i32, String) {
    let hostile = Path::new(RSYNC).with_file_name("examples").join("hostile");
    assert!(hostile.exists(), "cargo test -p rsync builds the example `hostile`");
    fs::write(lab.0.join("script"), script.join("\n")).unwrap();
    let shell = format!("{} {}/script", hostile.display(), lab.0.display());
    lab.rsync(&[&["-e", &shell][..], args, &["h:/x/", "dst/"]].concat())
}

#[test]
fn a_long_name_is_not_cut() {
    let lab = Lab::new("long");
    lab.mode(".", 0o700);
    let (status, _) = pull(&lab, &["entry name=..%{65536}y mode=040755", "end"], &["-a", "--no-i-r"]);
    assert_ne!(status, 0);
    assert_eq!(fs::metadata(&lab.0).unwrap().permissions().mode() & 0o777, 0o700, "the folder above the destination");
}

#[test]
fn no_link_takes_the_place_of_a_folder_of_an_option() {
    for args in [&["-b", "--backup-dir=.old"][..], &["-T.old"], &["--partial-dir=.old", "--delay-updates"], &["--link-dest=.old"]] {
        let lab = Lab::new("links");
        lab.write("out/secret", b"secret", 0);
        lab.write("dst/a", b"old", 3);
        let script = ["entry name=.old mode=0120777 target=../out", "entry name=.old/new data=xx", "entry name=a data=new", "end", "whole"];
        let (status, said) = pull(&lab, &script, &[&["-a", "--no-i-r"][..], args].concat());
        assert_ne!(status, 0, "{args:?}: {said}");
        assert_eq!(fs::read_dir(lab.0.join("out")).unwrap().count(), 1, "{args:?}: {said}");
    }
}

/// The sender names a file of this side as the base of another, and guesses its first byte.
#[test]
fn the_base_is_the_one_that_was_asked_for() {
    let lab = Lab::new("base");
    lab.write("out/secret", b"secret", 0);
    let path = lab.0.join("out/secret").display().to_string();
    let name = path.trim_start_matches('/');
    let mut script: Vec<String> = name.match_indices('/').map(|(at, _)| format!("entry name={} mode=040755", &name[..at])).collect();
    script.push(format!("entry name={name} size=1"));
    script.extend(["end".into(), "answer base=0 head=1,1,2,0 blocks=1 guess=s".into()]);
    let script: Vec<&str> = script.iter().map(String::as_str).collect();
    let (status, said) = pull(&lab, &script, &["-a", "--no-i-r"]);
    assert_eq!((status, lab.exists(&format!("dst/{name}"))), (2, false), "{said}");
}

#[test]
fn nothing_comes_that_was_not_asked_for() {
    let two = ["entry name=a data=new", "entry name=.rc data=evil", "end"];
    // The rest of the arguments, the script, and what the file .rc or a holds then.
    let late = ["entry name=a data=new2", "end", "item index=0 data=evil head=0,0,0,0"];
    let cases: [(&[&str], &[&str], &str); 5] = [
        (&["--files-from=names"], &two, "dst/.rc"),
        (&["--ignore-existing"], &late, "dst/a"),
        (&["--existing", "-u"], &late, "dst/a"),
        (&["--ignore-existing"], &["entry name=a mode=0", "end"], "dst/a"),
        (&["--max-size=1"], &late, "dst/a"),
    ];
    for (args, script, name) in cases {
        let lab = Lab::new("asked");
        lab.write("names", b"a\n", 0);
        lab.write("dst/.rc", b"mine", 0);
        lab.write("dst/a", b"mine", 0);
        let (status, said) = pull(&lab, script, &[&["-a", "--no-i-r"][..], args].concat());
        assert_eq!((status != 0, &*lab.read(name)), (true, "mine"), "{args:?}: {said}");
    }
}

/// The receiver ends no list before it knows what comes behind it, however long the list is.
#[test]
fn a_long_folder_does_not_hold_back_what_follows() {
    for (many, few) in [(1000, 0), (1500, 1), (1500, 1200)] {
        let lab = Lab::new("many");
        for (folder, count) in [("a", many), ("b", few)] {
            (0..count).for_each(|n| lab.write(&format!("src/{folder}/{n}"), b"", 0));
        }
        fs::write(lab.0.join("script"), "").unwrap();
        let hostile = Path::new(RSYNC).with_file_name("examples").join("hostile");
        let shell = format!("{} {}/script", hostile.display(), lab.0.display());
        let (status, said) = lab.rsync(&["-a", "-e", &shell, "src/", "h:/x/"]);
        assert_eq!(status, 0, "{many} {few}: {said}");
    }
}

#[test]
fn numbers_out_of_range_end_the_run() {
    for (step, wanted) in [
        ("entry name=b size=-5", 12),
        ("entry name=b nanos=-5 data=x", 12),
        ("entry name=b mode=0644 data=x", 12),
        ("entry name=b mode=01100644 data=x", 12),
        ("entry name=l mode=0120777 target=%{70000}x", 12),
    ] {
        let lab = Lab::new("numbers");
        let (status, said) = pull(&lab, &[step, "end"], &["-a", "--no-i-r"]);
        assert_eq!((status, lab.exists("dst/b")), (wanted, false), "{step}: {said}");
    }
}

#[test]
fn an_aborted_run_is_no_success_and_its_words_are_plain() {
    let lab = Lab::new("words");
    let (status, said) = pull(&lab, &["entry name=b data=x", "message kind=2 text=a%1b[2J%0a", "end", "message kind=86 int=256"], &["-a", "--no-i-r"]);
    assert!(status > 0 && !said.contains('\x1b') && said.contains("[2J"), "{status}: {said:?}");
}

/// Two names of one link take the target from one entry.
#[test]
fn the_target_of_a_link_is_changed_once() {
    let lab = Lab::new("munged");
    let script = ["entry name=b mode=0120777 target=x link=-1", "entry name=a mode=0120777 target=x link=0", "end"];
    let (_, said) = pull(&lab, &script, &["-aH", "--no-i-r", "--munge-links"]);
    for name in ["dst/a", "dst/b"] {
        assert_eq!(fs::read_link(lab.0.join(name)).ok().as_deref(), Some(Path::new("/rsyncd-munged/x")), "{said}");
    }
}

#[test]
fn a_host_is_no_option_of_ssh() {
    let lab = Lab::new("host");
    for from in ["-oX:x", "u@-oX:x"] {
        let (status, said) = lab.rsync(&["-e", "echo started", "--", from, "dst/"]);
        assert!(status == 1 && said.contains("hostnames may not start with"), "{from}: {status}: {said}");
    }
}
