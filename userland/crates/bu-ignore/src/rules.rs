//! Files with a glob on each line, as gitignore(5) describes them, and which of them hold where.
use super::glob::{Error, Globs, Syntax};
use bu_sys::Entry;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
};

/// LINE without the spaces at its end, which count only behind a backslash.
fn shown(line: &str) -> &str {
    match line.ends_with("\\ ") {
        true => line,
        false => line.trim_end(),
    }
}

/// The rules of one file.
#[derive(Debug, Default)]
pub struct Rules {
    globs: Globs,
    /// Whether each takes a name back in.
    keeps: Vec<bool>,
}

impl Rules {
    /// The rules of TEXT, and what is wrong with some of its lines.
    pub fn read(text: &[u8], icase: bool) -> (Self, Vec<String>) {
        let mut rules = Self::default();
        let mut wrong = Vec::new();
        let lines = text.split_inclusive(|&b| b == b'\n').enumerate();
        for (i, line) in lines {
            let line = line.strip_suffix(b"\r\n").or(line.strip_suffix(b"\n")).unwrap_or(line);
            let line = String::from_utf8_lossy(line);
            if let Err(error) = rules.add(&line, icase) {
                wrong.push(format!(
                    "line {}: error parsing glob '{}': {error}",
                    i + 1,
                    shown(&line)
                ));
            }
        }
        (rules, wrong)
    }

    /// Add a line, and tell whether it takes names back in, or None if it says nothing.
    pub fn add(&mut self, line: &str, icase: bool) -> Result<Option<bool>, Error> {
        if line.is_empty() || line.starts_with('#') {
            return Ok(None);
        }
        let mut glob = shown(line);
        if glob.is_empty() {
            return Ok(None);
        }
        let mut keep = false;
        if let Some(rest) = glob.strip_prefix('!') {
            (glob, keep) = (rest, true);
        }
        let syntax = Syntax {
            icase,
            separate: true,
        };
        let absolute = glob.starts_with('/');
        glob = glob.strip_prefix('/').unwrap_or(glob);
        let folder = glob.ends_with('/');
        if let Some(rest) = glob.strip_suffix('/') {
            glob = rest.strip_suffix('\\').unwrap_or(rest);
        }
        let path = absolute || glob.contains('/');
        // A lone `!` takes everything back in, and a lone slash is about nothing.
        if glob.is_empty() && !absolute {
            glob = "**";
        }
        self.globs.add(glob, path, folder, syntax)?;
        self.keeps.push(keep);
        Ok(Some(keep))
    }

    pub fn is_empty(&self) -> bool {
        self.globs.is_empty()
    }

    /// Whether the last rule about PATH, whose name starts at NAME, ignores it.
    pub fn ignores(&self, path: &[u8], name: usize, folder: bool) -> Option<bool> {
        let number = self.globs.last(path, name, folder)?;
        Some(!self.keeps[number as usize])
    }
}

/// Which files with rules count.
#[derive(Debug, Clone)]
pub struct Which {
    /// The name of the program's own file, which goes before all others.
    pub own: Option<&'static str>,
    /// `.ignore`
    pub plain: bool,
    /// `.gitignore`
    pub git: bool,
    /// `.git/info/exclude`
    pub exclude: bool,
    /// The user's own file for git.
    pub global: bool,
    /// Files in the folders above.
    pub parents: bool,
    /// `.gitignore` counts only inside a repository.
    pub repository: bool,
    pub icase: bool,
}

/// Where the paths that the rules of a level are about start.
#[derive(Debug)]
enum Base {
    /// At this byte of the path from where the walk began.
    Inside(usize),
    /// This many folders above that, with these names.
    Above(Vec<u8>),
}

/// The rules of a folder, on top of those of the folders above it.
#[derive(Debug)]
pub struct Level {
    above: Option<Arc<Level>>,
    base: Base,
    /// A repository starts here, or did above.
    root: bool,
    within: bool,
    own: Rules,
    plain: Rules,
    git: Rules,
    exclude: Rules,
}

/// What the names in a folder say about rules.
#[derive(Debug, Default, Clone, Copy)]
pub struct Seen {
    pub own: bool,
    pub plain: bool,
    pub git: bool,
    pub repository: bool,
}

impl Seen {
    #[inline]
    pub fn note(&mut self, name: &OsStr, which: &Which) {
        let name = name.as_bytes();
        if name.first() != Some(&b'.') {
            return;
        }
        match name {
            b".git" => self.repository = true,
            b".gitignore" => self.git = true,
            b".ignore" => self.plain = true,
            _ => self.own |= which.own.is_some_and(|own| own.as_bytes() == name),
        }
    }
    fn of(folder: &Path, which: &Which) -> Self {
        let has = |name: &str| folder.join(name).symlink_metadata().is_ok();
        Self {
            own: which.own.is_some_and(has),
            plain: has(".ignore"),
            git: has(".gitignore"),
            repository: has(".git"),
        }
    }
}

/// All of a file with rules at NAME in FOLDER, which DIR is if it is open.
fn text(dir: Option<&File>, folder: &Path, name: &Path) -> io::Result<Vec<u8>> {
    let whole;
    let name = match dir {
        Some(_) => name,
        None => {
            whole = folder.join(name);
            &whole
        }
    };
    let mut text = Vec::new();
    Entry { parent: dir, name }.open_read(true, false)?.read_to_end(&mut text)?;
    Ok(text)
}

/// The folder with what all work trees of a repository share, from the one that `.git` is in.
fn shared(read: &dyn Fn(&Path) -> io::Result<Vec<u8>>) -> PathBuf {
    let git = PathBuf::from(".git");
    let Ok(text) = read(&git) else {
        return git;
    };
    let line = |text: &[u8]| text.split(|&b| b == b'\n').next().unwrap_or(b"").to_vec();
    let Some(to) = line(&text).strip_prefix(b"gitdir: ").map(<[u8]>::to_vec) else {
        return git;
    };
    let own = PathBuf::from(OsStr::from_bytes(&to));
    match read(&own.join("commondir")) {
        Ok(text) => own.join(OsStr::from_bytes(&line(&text))),
        Err(_) => own,
    }
}

impl Level {
    /// The level of FOLDER, or none if it has nothing that counts. If DIR is there, it is that
    /// folder, and all is read from it. SAY gets what is wrong.
    fn read(
        dir: Option<&File>,
        folder: &Path,
        seen: Seen,
        which: &Which,
        above: Option<&Arc<Self>>,
        base: Base,
        say: &mut dyn FnMut(String),
    ) -> Option<Arc<Self>> {
        let git = seen.git && which.git;
        let root = seen.repository && (which.git || which.exclude || which.global);
        let own = which.own.filter(|_| seen.own);
        if !(git || root || own.is_some() || seen.plain && which.plain) {
            return None;
        }
        let read = |name: &Path| text(dir, folder, name);
        let mut rules = |name: &Path, wanted: bool| {
            if !wanted {
                return Rules::default();
            }
            let Ok(text) = read(name) else {
                return Rules::default();
            };
            let (rules, wrong) = Rules::read(&text, which.icase);
            if !wrong.is_empty() {
                let place = folder.join(name);
                let place = place.display();
                say(format!("{place}: {}", wrong.join(&format!("\n{place}: "))));
            }
            rules
        };
        Some(Arc::new(Self {
            base,
            root,
            within: root || above.is_some_and(|above| above.within),
            own: rules(Path::new(own.unwrap_or("")), own.is_some()),
            plain: rules(Path::new(".ignore"), seen.plain && which.plain),
            git: rules(Path::new(".gitignore"), git),
            exclude: match root && which.exclude {
                true => rules(&shared(&read).join("info/exclude"), true),
                false => Rules::default(),
            },
            above: above.cloned(),
        }))
    }

    /// The level of a folder in the walk, which DIR is and messages call FOLDER. Its names in the
    /// path from its start begin at BASE.
    pub fn below(
        above: Option<&Arc<Self>>,
        (dir, folder): (&File, &Path),
        base: usize,
        seen: Seen,
        which: &Which,
        say: &mut dyn FnMut(String),
    ) -> Option<Arc<Self>> {
        Self::read(Some(dir), folder, seen, which, above, Base::Inside(base), say)
            .or_else(|| above.cloned())
    }

    /// The levels of the folders above START, a folder's path in full.
    pub fn parents(start: &Path, which: &Which, say: &mut dyn FnMut(String)) -> Option<Arc<Self>> {
        let folders: Vec<&Path> = start.ancestors().skip(1).collect();
        let mut level = None;
        for folder in folders.into_iter().rev() {
            let seen = Seen::of(folder, which);
            let names = start.strip_prefix(folder).unwrap_or(Path::new(""));
            let mut names = names.as_os_str().as_bytes().to_vec();
            names.push(b'/');
            let next =
                Self::read(None, folder, seen, which, level.as_ref(), Base::Above(names), say);
            level = next.or(level);
        }
        if !which.parents {
            // Only a repository there still counts.
            return level.filter(|level| level.within).map(|_| {
                Arc::new(Self {
                    above: None,
                    base: Base::Inside(0),
                    root: false,
                    within: true,
                    own: Rules::default(),
                    plain: Rules::default(),
                    git: Rules::default(),
                    exclude: Rules::default(),
                })
            });
        }
        level
    }

    /// Whether the rules here and above say that PATH, from the start of the walk, is ignored
    /// or not. Its name starts at NAME.
    pub fn ignores(&self, path: &[u8], name: usize, folder: bool, which: &Which) -> Option<bool> {
        let (mut own, mut plain, mut git, mut exclude) = (None, None, None, None);
        let use_git = self.within || !which.repository;
        let mut outside = false;
        let mut level = Some(self);
        while let Some(here) = level {
            let joined;
            let (path, name) = match &here.base {
                Base::Inside(start) => (&path[*start..], name - start),
                Base::Above(names) => {
                    joined = [&names[..], path].concat();
                    (&joined[..], names.len() + name)
                }
            };
            own = own.or_else(|| here.own.ignores(path, name, folder));
            plain = plain.or_else(|| here.plain.ignores(path, name, folder));
            if use_git && !outside {
                git = git.or_else(|| here.git.ignores(path, name, folder));
                exclude = exclude.or_else(|| here.exclude.ignores(path, name, folder));
            }
            outside |= here.root && which.repository;
            level = here.above.as_deref();
        }
        own.or(plain).or(git).or(exclude)
    }

    /// Whether this is in a repository.
    pub fn within(&self) -> bool {
        self.within
    }
}

/// The file that the user's settings of git name for all repositories, or the usual one.
pub fn global() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = var("HOME").map(PathBuf::from);
    let settings = var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(home.as_ref()?.join(".config")));
    let files = [
        home.as_ref().map(|home| home.join(".gitconfig")),
        settings.as_ref().map(|dir| dir.join("git/config")),
    ];
    for file in files.into_iter().flatten() {
        let Ok(text) = std::fs::read(file) else {
            continue;
        };
        if let Some(path) = excludes(&String::from_utf8_lossy(&text)) {
            return Some(match (path.strip_prefix("~/"), &home) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(path),
            });
        }
    }
    settings.map(|dir| dir.join("git/ignore"))
}

/// What a file of settings has as `core.excludesFile`.
fn excludes(text: &str) -> Option<String> {
    let mut core = false;
    let mut found = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest.split(']').next().unwrap_or("");
            core = name.trim().eq_ignore_ascii_case("core");
        } else if let Some((key, value)) = line.split_once('=').filter(|_| core) {
            if key.trim().eq_ignore_ascii_case("excludesfile") {
                found = Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    found
}
