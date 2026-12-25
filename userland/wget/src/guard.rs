//! The files that a run writes itself, and what a server must not put on the way to
//! them: the output of -O, a log, cookies, the hosts of HSTS, and an archive. Some of
//! them come only at the end, and a link that a server has made by then, also in place
//! of a directory above, would say where they go.
use super::*;
use std::path::{Component, PathBuf};

/// Walk a path as the system does, and note every name on the way: those of its
/// directories, those that its links lead to, and its own as the last. A part that is not
/// there yet counts as a directory that this run makes. The result is where it ends.
fn walk(path: &Path, seen: &mut Vec<PathBuf>) -> PathBuf {
    /// As many links as the systems follow.
    const MOST: usize = 40;
    let mut place = std::env::current_dir().unwrap_or_default();
    let mut rest = vec![path.to_owned()];
    let mut links = 0;
    while let Some(path) = rest.pop() {
        let mut parts = path.components();
        let Some(part) = parts.next() else {
            continue;
        };
        rest.push(parts.as_path().to_owned());
        match part {
            Component::RootDir | Component::Prefix(_) => place = part.as_os_str().into(),
            Component::CurDir => {}
            Component::ParentDir => {
                place.pop();
            }
            Component::Normal(name) => {
                place.push(name);
                seen.push(place.clone());
                if let (true, Ok(to)) = (links < MOST, std::fs::read_link(&place)) {
                    links += 1;
                    place.pop();
                    rest.push(to);
                }
            }
        }
    }
    place
}
/// A name as the file system here tells it from others. On macOS, capitals and the way
/// that an accent is written make no other name.
fn told_apart(name: &OsStr) -> OsString {
    if !cfg!(target_os = "macos") {
        return name.into();
    }
    let large = name.to_string_lossy().to_uppercase();
    let small: String = large.chars().flat_map(char::to_lowercase).collect();
    bu_http::idn::composed(&small).into()
}
/// Whether an archive that starts with this name has a file of that one: one of its
/// volumes, what it says about the run, or its index.
fn archived(start: &[u8], name: &[u8]) -> bool {
    let Some(rest) = name.strip_prefix(start) else {
        return false;
    };
    let volume = rest.strip_suffix(b".gz").unwrap_or(rest);
    match volume.strip_suffix(b".warc") {
        Some(b"" | b"-meta") => true,
        Some([b'-', number @ ..]) => !number.is_empty() && number.iter().all(u8::is_ascii_digit),
        _ => rest == b".cdx",
    }
}
impl Options {
    /// Whether a file or a link of this name would come between this run and a file that
    /// it writes itself. The file of -O is no other one than what is saved in it.
    pub fn in_the_way(&self, dirs: &[OsString], name: &OsStr) -> bool {
        let hosts = match &self.hsts_file {
            _ if self.no_hsts => None,
            Some(name) => Some(name.into()),
            None => options::home(".wget-hsts"),
        };
        // Only for the first two, `-` is standard output.
        let named = |name: &OsStr| name != "-";
        let own = [
            self.output.as_deref().filter(|name| named(name)),
            self.log_name
                .as_ref()
                .map(|(name, _)| &**name)
                .filter(|name| named(name)),
            self.chosen(),
            self.rejected_log.as_deref(),
            self.save_cookies.as_deref().filter(|_| !self.no_cookies),
            hosts.as_ref().map(|path| path.as_os_str()),
        ];
        let mut seen = Vec::new();
        for path in own.into_iter().flatten() {
            walk(Path::new(path), &mut seen);
        }
        let path = self.path(dirs, OsStr::new("."));
        let place = walk(Path::new(OsStr::from_bytes(&path)), &mut Vec::new());
        if let Some(start) = &self.warc.file {
            let start = Path::new(start);
            let above = walk(start.parent().unwrap_or(Path::new("")), &mut seen);
            let start = told_apart(start.file_name().unwrap_or_default());
            let beside = told_apart(above.as_os_str()) == told_apart(place.as_os_str());
            if beside && archived(start.as_bytes(), told_apart(name).as_bytes()) {
                return true;
            }
        }
        let place = told_apart(place.join(name).as_os_str());
        seen.iter().any(|own| told_apart(own.as_os_str()) == place)
    }
}

#[test]
fn every_name_on_the_way_counts() {
    let dir = std::env::temp_dir().join(format!("wget-guard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("here/deep")).unwrap();
    std::os::unix::fs::symlink("deep/../state", dir.join("here/later")).unwrap();
    let at = |name: &str| {
        dir.join("here")
            .join(name)
            .into_os_string()
            .into_string()
            .unwrap()
    };
    let taken = |args: &[&str], name: &str| {
        let prefix = format!("-P{}", at(""));
        let args = [&["--no-hsts", &prefix], args, &["http://x/"]].concat();
        let (opt, _) = Options::parse(args.iter().map(OsString::from)).unwrap();
        let mut parts: Vec<_> = name.split('/').map(OsString::from).collect();
        let name = parts.pop().unwrap();
        opt.in_the_way(&parts, &name)
    };
    // Neither the directory of the cookies nor what the link leads to is there yet.
    let cookies = format!("--save-cookies={}", at("later/more/cookies"));
    for name in ["later", "state", "state/more", "state/more/cookies", "deep"] {
        assert!(taken(&[&cookies], name), "{name}");
    }
    for name in ["more", "cookies", "state/cookies", "later2", "deep/state"] {
        assert!(!taken(&[&cookies], name), "{name}");
    }
    let archive = format!("--warc-file={}", at("site"));
    for name in [
        "site.warc.gz",
        "site.warc",
        "site-00012.warc.gz",
        "site-meta.warc",
        "site.cdx",
    ] {
        assert!(taken(&[&archive], name), "{name}");
    }
    for name in [
        "site.css",
        "site",
        "site-x.warc",
        "deep/site.warc",
        "site-.warc",
    ] {
        assert!(!taken(&[&archive], name), "{name}");
    }
    // Whether another spelling is another file is up to the system.
    let cookies = format!("--save-cookies={}", at("caf\u{e9}"));
    let same = cfg!(target_os = "macos");
    for (option, name) in [
        (&archive, "SITE.warc.gz"),
        (&archive, "Site-00001.WARC"),
        (&cookies, "CAF\u{c9}"),
        (&cookies, "cafe\u{301}"),
    ] {
        assert_eq!(taken(&[option], name), same, "{name}");
    }
    // `-` is a file for cookies, and standard output for the pages.
    let dash = std::env::current_dir().unwrap().join("-").into_os_string();
    let named = |option: &str| {
        let args = ["--no-hsts", option, "http://x/"].map(OsString::from);
        let (opt, _) = Options::parse(args.into_iter()).unwrap();
        opt.in_the_way(&[], &dash)
    };
    assert!(named("--save-cookies=-") && !named("-O-") && !named("-o-"));
    std::fs::remove_dir_all(dir).unwrap();
}
