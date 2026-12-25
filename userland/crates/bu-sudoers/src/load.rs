//! Reading the policy files: whom they may belong to, and includes.
use super::{
    alias,
    defaults::Fault,
    parse::{parse, Draft},
    rules::Fold,
    Error, Kind, Policy,
};
use std::{
    ffi::OsString,
    fs, io,
    io::Read,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
};

pub const POLICY: &str = "/etc/sudoers";
const LIMIT: u64 = 1024 * 1024;
/// sudoers(5): the depth that ends an include loop.
const DEPTH: usize = 128;

/// One file of a policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    /// The policy itself, to show the line of a mistake.
    pub text: Vec<u8>,
    /// Found through an `@includedir`.
    pub directory: bool,
}

/// `@include PATH` or `@includedir PATH`.
pub struct Directive {
    pub path: Vec<u8>,
    pub directory: bool,
}

/// Gives a file's bytes, or what is wrong with it. For an include directory,
/// which the second argument tells, it only says whether the directory will do.
pub type Reader<'a> = &'a mut dyn FnMut(&Path, bool) -> Result<Vec<u8>, String>;

struct Loader<'a> {
    host: &'a [u8],
    read: Reader<'a>,
    files: Vec<File>,
}

/// The policy in `path` and its includes. Without a policy, the result
/// still has the files that were read, for a program that repairs them.
pub fn load(path: &Path, host: &[u8], read: Reader<'_>) -> Result<Policy, (Vec<File>, Vec<Error>)> {
    let mut loader = Loader {
        host,
        read,
        files: Vec::new(),
    };
    let mut draft = Draft::default();
    loader.file(path, (0, false), &mut draft);
    let files = loader.files;
    let mut mistakes = std::mem::take(&mut draft.errors);
    if mistakes.iter().any(|e| e.kind == Kind::Stop) {
        return Err((files, mistakes));
    }
    match alias::link(&mut draft) {
        Ok(mut unused) => {
            let order = |e: &Error| (files.iter().position(|f| f.path == e.file), e.at);
            unused.sort_by_key(order);
            let mut policy = Policy {
                settings: draft.settings,
                specs: draft.specs,
                lost: draft.lost,
                host: host.to_vec(),
                fold: Fold::default(),
                unnamed: false,
                networks: Vec::new(),
                addressed: draft.addressed,
                grouped: draft.grouped,
                netgroups: Default::default(),
                unread: None,
                caller: None,
                matching: Default::default(),
                unused,
                mistakes,
                files,
            };
            policy.fold_names();
            Ok(policy)
        }
        Err(errors) => {
            mistakes.extend(errors);
            Err((files, mistakes))
        }
    }
}

impl Loader<'_> {
    fn file(&mut self, path: &Path, (depth, directory): (usize, bool), draft: &mut Draft) {
        let bytes = match (self.read)(path, false) {
            Ok(mut bytes) => {
                // A line can end as those of other systems do.
                let mut at = 0..bytes.len();
                let text = bytes.clone();
                bytes.retain(|&b| {
                    let next = at.next().and_then(|at| text.get(at + 1));
                    b != b'\r' || next.is_some_and(|&next| next != b'\n')
                });
                bytes
            }
            Err(why) => {
                // Without a file that is not there nothing is lost that the
                // author could still mean. What another file says is not known.
                let gone = depth > 0
                    && matches!(fs::metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound);
                draft.errors.push(Error {
                    kind: if gone { Kind::Broken } else { Kind::Stop },
                    file: path.to_owned(),
                    at: None,
                    why,
                });
                return;
            }
        };
        self.files.push(File {
            path: path.to_owned(),
            text: bytes.clone(),
            directory,
        });
        let mut include = |directive: Directive, draft: &mut Draft| {
            if depth == DEPTH {
                return Err(Fault {
                    kind: Kind::Stop,
                    why: "too many levels of includes".into(),
                });
            }
            let target = self.target(path, &directive.path);
            if !directive.directory {
                self.file(&target, (depth + 1, directory), draft);
                return Ok(());
            }
            // No directory means no files.
            if fs::metadata(&target).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
                return Ok(());
            }
            let found = (self.read)(&target, true).and_then(|_| {
                directory_files(&target).map_err(|e| format!(": {}", bu_sys::errno::reason(&e)))
            });
            let files = match found {
                Ok(files) => files,
                Err(why) => {
                    draft.errors.push(Error {
                        kind: Kind::Stop,
                        file: target,
                        at: None,
                        why,
                    });
                    return Ok(());
                }
            };
            for file in files {
                self.file(&file, (depth + 1, true), draft);
            }
            Ok(())
        };
        parse(path, &bytes, draft, &mut include);
    }

    /// `%h` is the short host name. A relative path starts at the directory
    /// of the file that includes it.
    fn target(&self, from: &Path, path: &[u8]) -> PathBuf {
        let mut text = Vec::new();
        let mut rest = path;
        while let Some((&byte, tail)) = rest.split_first() {
            if let Some(tail) = rest.strip_prefix(b"%h") {
                let short = self.host.split(|&b| b == b'.').next().unwrap_or_default();
                text.extend(short.iter().map(|&b| if b == b'/' { b'_' } else { b }));
                rest = tail;
            } else {
                text.push(byte);
                rest = tail;
            }
        }
        let parent = from.parent().unwrap_or(Path::new("/"));
        parent.join(OsString::from_vec(text))
    }
}

/// The files of an include directory in byte order, without the names that
/// package managers and editors leave behind.
fn directory_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().as_bytes();
        let skipped = name.ends_with(b"~") || name.contains(&b'.');
        if !skipped && !fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            files.push(path);
        }
    }
    files.sort_unstable();
    Ok(files)
}

/// Read a file, or check a directory, that only root can have written.
pub fn trusted(path: &Path, directory: bool) -> Result<Vec<u8>, String> {
    let failed = |e: io::Error| format!(": {}", bu_sys::errno::reason(&e));
    let check = |meta: &fs::Metadata| {
        let (uid, gid, mode) = (meta.uid(), meta.gid(), meta.mode());
        if directory && !meta.is_dir() {
            Err(" is not a directory".into())
        } else if !directory && !meta.is_file() {
            Err(" is not a regular file".into())
        } else if uid != 0 {
            Err(format!(" is owned by uid {uid}, should be 0"))
        } else if mode & 0o002 != 0 {
            Err(" is world writable".into())
        } else if gid != 0 && mode & 0o020 != 0 {
            // The members of group 0 are root.
            Err(format!(" is owned by gid {gid}, should be 0"))
        } else {
            Ok(())
        }
    };
    // Before the open, so that a FIFO cannot hold it up.
    check(&fs::metadata(path).map_err(failed)?)?;
    if directory {
        return Ok(Vec::new());
    }
    let file = fs::File::open(path).map_err(failed)?;
    check(&file.metadata().map_err(failed)?)?;
    bounded(file)
}

/// The bytes of an open file, unless it is too large for a policy.
pub fn bounded(file: fs::File) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!(": {}", bu_sys::errno::reason(&e)))?;
    if bytes.len() as u64 > LIMIT {
        return Err(" is larger than 1 MiB".into());
    }
    Ok(bytes)
}

/// The policy sudo acts on.
pub fn installed(root: &Path, host: &[u8]) -> Result<Policy, (Vec<File>, Vec<Error>)> {
    let main = root.join(POLICY.trim_start_matches('/'));
    load(&main, host, &mut trusted)
}
