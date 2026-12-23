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
        let cache = self.config.cache(pages).to_owned();
        if !pages.is_dir() {
            return;
        }
        self.one(pages, &cache);
        for name in directories(pages) {
            if !name.as_bytes().starts_with(b"man") {
                self.one(&pages.join(&name), &cache.join(&name));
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
            if has_cats(&section) && !cats.is_dir() && fs::create_dir_all(&cats).is_err() {
                self.cannot(format_args!(
                    "warning: cannot create catdir {}",
                    cats.display()
                ));
                return;
            }
        }
        let old = if existing {
            Index::read(&path).unwrap_or_else(|e| {
                self.cannot(format_args!(
                    "can't update index cache {}: {}",
                    path.display(),
                    bu_diag::file_error(&e)
                ));
                Index::default()
            })
        } else {
            Index::default()
        };
        let index = self.renew(pages, &sections, &old);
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
        if index == old && existing {
            return;
        }
        match index.write(&path) {
            Ok(()) => self.counts.written = true,
            Err(e) => self.cannot(format_args!(
                "can't create index cache {}: {}",
                path.display(),
                bu_diag::file_error(&e)
            )),
        }
    }

    fn cannot(&self, text: impl Display) {
        if !self.options.quiet {
            command::report(self.command, text.to_string().as_bytes());
        }
    }

    /// Read again each section directory that changed since it was indexed.
    fn renew(&mut self, pages: &Path, sections: &[OsString], old: &Index) -> Index {
        let mut index = Index::default();
        let mut entries = Entries::new();
        let mut updated = false;
        let mut current = HashSet::new();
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
            if old.directories.contains(&state) {
                current.insert(section);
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
            index.directories.push(state);
        }
        for entry in old.entries.iter().filter(|e| !e.kind.is_cat()) {
            let key = (entry.name.clone(), entry.extension.clone());
            if current.contains(&entry.section) || self.options.keep {
                insert(&mut entries, entry.clone());
            } else if !entries.contains_key(&key) {
                self.counts.purged += 1;
            }
        }
        if updated && !self.options.quiet {
            let _ = writeln!(io::stderr(), "done.");
        }
        index.entries = entries.into_values().collect();
        index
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
        let cache = match pages.strip_prefix(top) {
            Ok(inner) if !inner.as_os_str().is_empty() => self.config.cache(top).join(inner),
            _ => self.config.cache(top).to_owned(),
        };
        let directory = file.parent().unwrap_or(&pages).to_owned();
        let section = section_of(directory.file_name().unwrap_or_default());
        let name = file.file_name().unwrap_or_default();
        self.say(format_args!(
            "Processing manual pages under {}...",
            top.display()
        ));
        let path = cache.join(index::FILE);
        let mut index = match Index::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Index::default(),
            other => other?,
        };
        let (stem, _) = page::uncompressed(name.as_bytes());
        let Some((stem, extension)) = page::split_name(stem) else {
            self.warn(&file, "ignoring bogus filename");
            return Ok(());
        };
        let (stem, extension) = (name::decode(stem), name::decode(extension));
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
