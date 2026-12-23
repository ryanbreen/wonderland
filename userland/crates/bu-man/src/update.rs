//! Building and updating the index of a hierarchy, as mandb(8) describes.
use crate::{
    command,
    config::{self, Config},
    encoding,
    index::{self, Directory, Entry, Index, Kind},
    name, page, whatis,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::{OsStr, OsString},
    fmt::Display,
    fs::{self, Metadata},
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Start again instead of updating.
    pub create: bool,
    /// Keep the entries of pages that are gone.
    pub keep: bool,
    pub quiet: bool,
    /// Look for formatted pages without a source.
    pub stray: bool,
    /// Report bad pages and write nothing.
    pub test: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub directories: usize,
    pub pages: usize,
    pub stray: usize,
    pub purged: usize,
    /// Whether an index was written.
    pub written: bool,
    /// Whether one could not be.
    pub failed: bool,
}

pub struct Updater<'a> {
    pub command: &'a str,
    pub config: &'a Config,
    pub options: Options,
    pub counts: Counts,
}

type Entries = HashMap<(String, String), Entry>;

/// Add an entry unless a better one has its name and extension.
fn insert(entries: &mut Entries, entry: Entry) {
    let key = (entry.name.clone(), entry.extension.clone());
    match entries.get(&key) {
        Some(old) if old.kind <= entry.kind => (),
        _ => {
            entries.insert(key, entry);
        }
    }
}

fn modified(meta: &Metadata) -> (i64, u32) {
    (meta.mtime(), meta.mtime_nsec() as u32)
}

/// The names in a directory, sorted.
fn names(directory: &Path) -> Vec<OsString> {
    let mut names: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.file_name()))
        .collect();
    names.sort();
    names
}

fn directories(parent: &Path) -> Vec<OsString> {
    names(parent)
        .into_iter()
        .filter(|name| parent.join(name).is_dir())
        .collect()
}

/// Whether formatted pages of a section are kept. The reference makes no
/// directory for sections with longer names.
fn has_cats(section: &str) -> bool {
    section.len() == 1 && section.as_bytes()[0].is_ascii_digit()
}

/// Where an entry's page is, in the directory of its section.
fn file_name(entry: &Entry) -> OsString {
    let name = if entry.kind.is_file() {
        &entry.name
    } else {
        &entry.pointer
    };
    let mut file = name::file(name, &entry.extension);
    if !entry.compression.is_empty() {
        file.push(".");
        file.push(&entry.compression);
    }
    file
}

/// Whether a page in this directory was edited since `old` was written at
/// `written`, which leaves the directory's own time as it was. A page without
/// a usable NAME has no entry, and so no time of its own there.
fn edited(directory: &Path, section: &str, old: &Index, written: (i64, u32)) -> bool {
    let known: HashMap<OsString, (i64, u32)> = old
        .entries
        .iter()
        .filter(|e| !e.kind.is_cat() && e.section == section)
        .map(|e| (file_name(e), e.modified))
        .collect();
    names(directory).into_iter().any(|file| {
        fs::symlink_metadata(directory.join(&file)).is_ok_and(|meta| match known.get(&file) {
            Some(&time) => modified(&meta) != time,
            None => modified(&meta) > written,
        })
    })
}

struct File {
    name: String,
    extension: String,
    file: OsString,
    compression: Option<&'static str>,
}

impl Updater<'_> {
    fn say(&self, line: impl Display) {
        if !self.options.quiet && !self.options.test {
            let _ = writeln!(io::stdout(), "{line}");
        }
    }

    fn warn(&self, path: &Path, text: impl Display) {
        if self.options.test || !self.options.quiet {
            command::report(
                self.command,
                &command::message(&[
                    b"warning: ",
                    path.as_os_str().as_bytes(),
                    format!(": {text}").as_bytes(),
                ]),
            );
        }
    }

    /// Update the index of `pages` and then of each directory in it that
    /// holds a translation.
    pub fn hierarchy(&mut self, pages: &Path) {
        if !pages.is_dir() {
            return;
        }
        self.one(pages, &self.config.cache(pages));
        for name in directories(pages) {
            if !name.as_bytes().starts_with(b"man") {
                let inner = pages.join(&name);
                self.one(&inner, &self.config.cache(&inner));
            }
        }
    }

    fn one(&mut self, pages: &Path, cache: &Path) {
        let sections: Vec<OsString> = directories(pages)
            .into_iter()
            .filter(|name| name.as_bytes().starts_with(b"man"))
            .collect();
        let path = cache.join(index::FILE);
        let existing = path.exists() && !self.options.create;
        if existing && !self.options.keep {
            self.say(format_args!(
                "Purging old database entries in {}...",
                pages.display()
            ));
        }
        self.say(format_args!(
            "Processing manual pages under {}...",
            pages.display()
        ));
        if sections.is_empty() && !existing {
            return;
        }
        if self.options.test {
            for section in &sections {
                self.section(pages, section, &mut Entries::new());
            }
            return;
        }
        for section in &sections {
            let section = section_of(section);
            let cats = cache.join(format!("cat{section}"));
            if has_cats(&section) && !cats.is_dir() {
                if let Err(e) = fs::create_dir_all(&cats) {
                    self.fail("cannot create catdir ", &cats, &e);
                    return;
                }
            }
        }
        let old = if existing {
            Index::read(&path).unwrap_or_else(|e| {
                // One that is not readable is made again.
                self.warn(&path, bu_diag::file_error(&e));
                Index::default()
            })
        } else {
            Index::default()
        };
        let written = fs::metadata(&path).map_or((0, 0), |meta| modified(&meta));
        let before = self.counts.directories;
        let index = self.renew(pages, &sections, &old, written);
        let mut entries: Entries = index
            .entries
            .into_iter()
            .map(|e| ((e.name.clone(), e.extension.clone()), e))
            .collect();
        self.cats(pages, cache, &sections, &old, &mut entries);
        let mut entries: Vec<Entry> = entries.into_values().collect();
        entries.sort_by(index::order);
        let index = Index {
            directories: index.directories,
            entries,
        };
        // After any page is read, the index's time says when.
        if index == old && existing && self.counts.directories == before {
            return;
        }
        match index.write(&path) {
            Ok(()) => self.counts.written = true,
            Err(e) => self.fail("can't create index cache ", &path, &e),
        }
    }

    /// Report an error that leaves the hierarchy's index as it was. That is
    /// more than a warning, so --quiet does not hide it.
    fn fail(&mut self, what: &str, path: &Path, error: &io::Error) {
        self.counts.failed = true;
        let reason = format!(": {}", bu_diag::file_error(error));
        let parts = [
            what.as_bytes(),
            path.as_os_str().as_bytes(),
            reason.as_bytes(),
        ];
        command::report(self.command, &command::message(&parts));
    }

    /// Read again each section directory where a page changed since `old` was
    /// written, and drop the pages that are gone.
    fn renew(
        &mut self,
        pages: &Path,
        sections: &[OsString],
        old: &Index,
        written: (i64, u32),
    ) -> Index {
        let mut index = Index::default();
        let mut entries = Entries::new();
        let mut updated = false;
        let mut current = HashSet::new();
        let mut places = HashMap::new();
        for name in sections {
            let directory = pages.join(name);
            let Ok(meta) = fs::metadata(&directory) else {
                continue;
            };
            let state = Directory {
                name: name.to_string_lossy().into_owned(),
                modified: modified(&meta),
            };
            let section = section_of(name);
            let same = old.directories.contains(&state);
            if same && !edited(&directory, &section, old, written) {
                current.insert(section.clone());
            } else {
                if !self.options.quiet {
                    let _ = writeln!(
                        io::stderr(),
                        "Updating index cache for path `{}'. Wait...",
                        directory.display()
                    );
                }
                updated = true;
                self.counts.directories += 1;
                self.section(pages, name, &mut entries);
            }
            places.insert(section, directory);
            index.directories.push(state);
        }
        for entry in old.entries.iter().filter(|e| !e.kind.is_cat()) {
            let key = (entry.name.clone(), entry.extension.clone());
            let place = places.get(&entry.section).filter(|directory| {
                !matches!(
                    fs::symlink_metadata(directory.join(file_name(entry))),
                    Err(e) if e.kind() == io::ErrorKind::NotFound
                )
            });
            let keep = match place {
                Some(_) => current.contains(&entry.section),
                None => self.options.keep,
            };
            match place {
                // The page it stands for may be one that changed.
                Some(directory) if keep && updated && entry.kind == Kind::Alias => {
                    self.alias(pages, directory, entry, &mut entries);
                }
                _ if keep => insert(&mut entries, entry.clone()),
                _ => (),
            }
            if !entries.contains_key(&key) {
                self.counts.purged += 1;
            }
        }
        if updated && !self.options.quiet {
            let _ = writeln!(io::stderr(), "done.");
        }
        index.entries = entries.into_values().collect();
        index
    }

    /// Read an alias in an unchanged directory again.
    fn alias(&mut self, pages: &Path, directory: &Path, entry: &Entry, entries: &mut Entries) {
        let file = file_name(entry);
        let file = File {
            name: entry.name.clone(),
            extension: entry.extension.clone(),
            compression: page::uncompressed(file.as_bytes()).1,
            file,
        };
        let pages_read = self.counts.pages;
        self.page(pages, directory, &entry.section, &file, entries);
        self.counts.pages = pages_read;
    }

    /// Read every page in one section directory.
    fn section(&mut self, pages: &Path, directory: &OsStr, entries: &mut Entries) {
        let section = section_of(directory);
        let directory = pages.join(directory);
        for file in self.files(&directory, &section) {
            self.page(pages, &directory, &section, &file, entries);
        }
    }

    /// The pages of a directory, one for each name and section.
    fn files(&self, directory: &Path, section: &str) -> Vec<File> {
        let mut files: BTreeMap<(String, String), File> = BTreeMap::new();
        for file in names(directory) {
            let (stem, compression) = page::uncompressed(file.as_bytes());
            let parts = page::split_name(stem).filter(|(_, extension)| {
                extension.starts_with(section.as_bytes())
                    || section.as_bytes().starts_with(extension)
            });
            let Some((name, extension)) = parts else {
                self.warn(&directory.join(&file), "ignoring bogus filename");
                continue;
            };
            let (name, extension) = (name::decode(name), name::decode(extension));
            let key = (name.clone(), extension.clone());
            let file = File {
                name,
                extension,
                file: file.clone(),
                compression,
            };
            if let Some(other) = files.get_mut(&key) {
                self.warn(
                    &directory.join(name::file(&key.0, &format!("{}*", key.1))),
                    "competing extensions",
                );
                if file.compression.is_none() {
                    *other = file;
                }
            } else {
                files.insert(key, file);
            }
        }
        files.into_values().collect()
    }

    fn page(
        &mut self,
        pages: &Path,
        directory: &Path,
        section: &str,
        file: &File,
        entries: &mut Entries,
    ) {
        let path = directory.join(&file.file);
        let (Ok(link), Ok(meta)) = (fs::symlink_metadata(&path), fs::metadata(&path)) else {
            return;
        };
        if meta.is_file() && meta.len() == 0 {
            return;
        }
        let resolved = match page::resolve(&path, pages) {
            Ok(resolved) => resolved,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return,
            Err(e) => {
                self.warn(&path, bu_diag::file_error(&e));
                return;
            }
        };
        let (source, text) = match resolved {
            Ok(found) => found,
            Err(name) => {
                if self.options.test || !self.options.quiet {
                    command::report(
                        self.command,
                        &command::message(&[b"can't resolve ", name.as_bytes()]),
                    );
                }
                self.warn(&path, "bad symlink or ROFF `.so' request");
                return;
            }
        };
        self.counts.pages += 1;
        let parsed = whatis::manual(&encoding::text(&text, None));
        let Some(first) = parsed.entries.first() else {
            self.warn(
                &path,
                format_args!(
                    "whatis parse for {}({}) failed",
                    String::from_utf8_lossy(&name::encode(&file.name)),
                    file.extension
                ),
            );
            return;
        };
        let alias = source != path || link.is_symlink();
        let own = parsed
            .entries
            .iter()
            .find(|e| e.name == file.name)
            .unwrap_or(first);
        let entry = Entry {
            name: file.name.clone(),
            extension: file.extension.clone(),
            section: section.to_owned(),
            modified: modified(&link),
            kind: if alias { Kind::Alias } else { Kind::Page },
            pointer: String::new(),
            filters: parsed.filters.clone(),
            compression: file.compression.unwrap_or_default().to_owned(),
            summary: own.summary.clone(),
        };
        // The page an alias stands for lists its own other names.
        if !alias {
            for other in parsed.entries.iter().filter(|e| e.name != file.name) {
                insert(
                    entries,
                    Entry {
                        name: other.name.clone(),
                        kind: Kind::Name,
                        pointer: file.name.clone(),
                        summary: String::new(),
                        ..entry.clone()
                    },
                );
            }
        }
        insert(entries, entry);
    }

    /// Index formatted pages whose source is gone, and forget the ones that
    /// are gone themselves.
    fn cats(
        &mut self,
        pages: &Path,
        cache: &Path,
        sections: &[OsString],
        old: &Index,
        entries: &mut Entries,
    ) {
        if self.options.stray && !sections.is_empty() {
            self.say(format_args!(
                "Checking for stray cats under {}...",
                pages.display()
            ));
            if cache != pages {
                self.say(format_args!(
                    "Checking for stray cats under {}...",
                    cache.display()
                ));
            }
        }
        let mut present = HashSet::new();
        let cats = directories(cache)
            .into_iter()
            .filter(|name| name.as_bytes().starts_with(b"cat"));
        for name in cats {
            let section = name.to_string_lossy()[3..].to_owned();
            let directory = cache.join(&name);
            if !self.options.stray {
                let quiet = Options {
                    quiet: true,
                    test: false,
                    ..self.options
                };
                let files = Updater {
                    command: self.command,
                    config: self.config,
                    options: quiet,
                    counts: Counts::default(),
                }
                .files(&directory, &section);
                present.extend(files.into_iter().map(|f| (f.name, f.extension)));
                continue;
            }
            for file in self.files(&directory, &section) {
                let key = (file.name.clone(), file.extension.clone());
                if entries.get(&key).is_some_and(|e| e.kind.is_file()) {
                    continue;
                }
                present.insert(key.clone());
                if old
                    .entries
                    .iter()
                    .any(|e| e.kind == Kind::Cat && (&e.name, &e.extension) == (&key.0, &key.1))
                {
                    continue;
                }
                self.cat(&directory, &section, &file, entries);
            }
        }
        for entry in old.entries.iter().filter(|e| e.kind.is_cat()) {
            let file = if entry.kind == Kind::Cat {
                &entry.name
            } else {
                &entry.pointer
            };
            let key = (entry.name.clone(), entry.extension.clone());
            if present.contains(&(file.clone(), entry.extension.clone())) || self.options.keep {
                insert(entries, entry.clone());
            } else if !entries.contains_key(&key) {
                self.counts.purged += 1;
            }
        }
        // The directory of a section that is gone goes too, once empty.
        for name in directories(cache) {
            let Some(section) = name.to_str().and_then(|n| n.strip_prefix("cat")) else {
                continue;
            };
            let gone = !sections.iter().any(|s| section_of(s) == section);
            let directory = cache.join(&name);
            if has_cats(section) && gone && fs::remove_dir(&directory).is_ok() {
                self.say(format_args!(
                    "Removing obsolete cat directory {}...",
                    directory.display()
                ));
            }
        }
    }

    fn cat(&mut self, directory: &Path, section: &str, file: &File, entries: &mut Entries) {
        let path = directory.join(&file.file);
        let Ok(text) = page::read(&path) else {
            return;
        };
        self.counts.stray += 1;
        let parsed = whatis::formatted(&encoding::text(&text, None));
        let Some(first) = parsed.entries.first() else {
            self.warn(
                &path,
                format_args!(
                    "whatis parse for {}({}) failed",
                    String::from_utf8_lossy(&name::encode(&file.name)),
                    file.extension
                ),
            );
            return;
        };
        let own = parsed
            .entries
            .iter()
            .find(|e| e.name == file.name)
            .unwrap_or(first);
        let entry = Entry {
            name: file.name.clone(),
            extension: file.extension.clone(),
            section: section.to_owned(),
            modified: (0, 0),
            kind: Kind::Cat,
            pointer: String::new(),
            filters: String::new(),
            compression: file.compression.unwrap_or_default().to_owned(),
            summary: own.summary.clone(),
        };
        for other in parsed.entries.iter().filter(|e| e.name != file.name) {
            insert(
                entries,
                Entry {
                    name: other.name.clone(),
                    kind: Kind::CatName,
                    pointer: file.name.clone(),
                    summary: String::new(),
                    ..entry.clone()
                },
            );
        }
        insert(entries, entry);
    }

    /// Update the entries of one page, when it is in one of `paths`.
    pub fn file(&mut self, file: &Path, paths: &[PathBuf]) -> io::Result<()> {
        let file = config::absolute(file)?;
        let pages = page::hierarchy(&file);
        let Some(top) = paths
            .iter()
            .find(|p| **p == pages || pages.parent() == Some(p.as_path()))
        else {
            return Ok(());
        };
        let cache = self.config.cache(&pages);
        let directory = file.parent().unwrap_or(&pages).to_owned();
        let section = section_of(directory.file_name().unwrap_or_default());
        let name = file.file_name().unwrap_or_default();
        self.say(format_args!(
            "Processing manual pages under {}...",
            top.display()
        ));
        let (stem, _) = page::uncompressed(name.as_bytes());
        let Some((stem, extension)) = page::split_name(stem) else {
            self.warn(&file, "ignoring bogus filename");
            return Ok(());
        };
        let (stem, extension) = (name::decode(stem), name::decode(extension));
        let path = cache.join(index::FILE);
        let mut index = match Index::read(&path) {
            _ if self.options.test => Index::default(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Index::default(),
            other => other?,
        };
        let mut entries: Entries = index
            .entries
            .drain(..)
            .filter(|e| e.extension != extension || (e.name != stem && e.pointer != stem))
            .map(|e| ((e.name.clone(), e.extension.clone()), e))
            .collect();
        for found in self
            .files(&directory, &section)
            .into_iter()
            .filter(|f| f.name == stem && f.extension == extension)
        {
            self.page(&pages, &directory, &section, &found, &mut entries);
        }
        if self.options.test {
            return Ok(());
        }
        self.counts.directories += 1;
        index.entries = entries.into_values().collect();
        index.entries.sort_by(index::order);
        fs::create_dir_all(&cache)?;
        index.write(&path)?;
        self.counts.written = true;
        Ok(())
    }
}

/// The section a directory such as `man3pm` holds.
fn section_of(directory: &OsStr) -> String {
    let name = directory.to_string_lossy();
    name.strip_prefix("man").unwrap_or(&name).to_owned()
}
