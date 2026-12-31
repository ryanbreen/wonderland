//! The pages that come with the commands, as man shows them.
use std::{collections::BTreeMap, fs, path::PathBuf, process::Command};

const PAGES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/pages");

/// Every page, by its file's name.
fn pages() -> BTreeMap<String, PathBuf> {
    let mut pages = BTreeMap::new();
    for section in fs::read_dir(PAGES).unwrap() {
        for file in fs::read_dir(section.unwrap().path()).unwrap() {
            let file = file.unwrap();
            let name = file.file_name().into_string().unwrap();
            pages.insert(name, file.path());
        }
    }
    pages
}

/// The name of the page that a page's one line stands for, or its own name.
fn meant(name: &str, text: &str) -> String {
    let target = text.strip_prefix(".so ").map(str::trim_end);
    let Some(target) = target else {
        return name.to_owned();
    };
    assert!(fs::exists(format!("{PAGES}/{target}")).unwrap(), "{target}");
    let file = target.rsplit_once('/').unwrap().1;
    file.rsplit_once('.').unwrap().0.to_owned()
}

/// `install.py` takes the index of an image from these lines.
#[test]
fn a_page_says_in_a_plain_line_what_it_is_about() {
    for (file, path) in pages() {
        let text = fs::read_to_string(&path).unwrap();
        let (name, section) = file.rsplit_once('.').unwrap();
        assert!(path.parent().unwrap().ends_with(format!("man{section}")));
        if meant(name, &text) != name {
            continue;
        }
        let line = text.split_once("\n.SH NAME\n").unwrap().1;
        let line = line.lines().next().unwrap();
        let summary = line
            .strip_prefix(name)
            .and_then(|s| s.strip_prefix(" \\- "));
        assert!(
            summary.is_some_and(|s| !s.trim().is_empty() && !s.contains(['\\', '\t'])),
            "{file}: {line}"
        );
    }
}

#[test]
fn a_page_formats_without_a_complaint_in_ascii_and_in_its_width() {
    let mut wrong = Vec::new();
    for (file, path) in pages() {
        let out = Command::new(env!("CARGO_BIN_EXE_man"))
            .arg("-l")
            .arg(&path)
            .env("MANWIDTH", "80")
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let mut check = |fine: bool, problem: &str| {
            if !fine {
                wrong.push(format!("{file}: {problem}"));
            }
        };
        check(out.status.success(), "its status is a failure");
        check(out.stderr.is_empty(), &String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8(out.stdout).unwrap();
        check(text.is_ascii(), "it is not all ASCII");
        let name = file.rsplit_once('.').unwrap().0;
        let name = meant(name, &fs::read_to_string(&path).unwrap());
        let about = text.split_once("\nNAME\n").map(|(_, rest)| rest);
        let mut words = about.unwrap_or_default().split_whitespace();
        check(
            words.next() == Some(&name),
            "it does not begin with its name",
        );
        if let Some(line) = text.lines().find(|line| line.len() > 80) {
            check(false, line);
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
