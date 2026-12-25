//! The one rule for the file that a name means, and for what is there.
//!
//! - An operand is a path, as it was typed. If no file has it, it is a pattern for the names in
//!   the archive, in the form that a file of that name would get there.
//! - The name of an entry is a path from the working directory, or from the root directory when
//!   the operand that brought it starts with a slash. A slash at its end says that it is a
//!   folder, and is no part of the path.
//! - What a name means is there only if it is of the same sort: a file that has taken the place
//!   of a folder is not that folder, nor is a folder that file.
use super::*;

/// What stands where a name leads to.
#[derive(Debug)]
pub(super) enum Place {
    Here(fs::Metadata),
    /// A folder where the name means a file, or something else where it means a folder.
    Other(fs::Metadata),
    /// Nothing, or a link that leads nowhere.
    Gone,
    /// Nobody can tell, as below a folder that may not be searched.
    Unknown(io::Error),
}

pub(super) struct Named {
    pub path: PathBuf,
    /// Whether the name is that of a folder, if it says so.
    folder: Option<bool>,
}

impl Named {
    pub fn operand(word: &[u8]) -> Self {
        Self {
            path: path(word).to_owned(),
            folder: word.ends_with(b"/").then_some(true),
        }
    }
    /// The file of an entry that `word` brought, if one did.
    pub fn entry(word: Option<&[u8]>, name: &[u8]) -> Self {
        let root: &[u8] = match word {
            Some([b'/', ..]) => b"/",
            _ => b"",
        };
        let bare = name.strip_suffix(b"/").unwrap_or(name);
        Self {
            path: path(&[root, bare].concat()).to_owned(),
            folder: Some(name.ends_with(b"/")),
        }
    }
    /// Look there. With `links` a link stands for itself.
    pub fn find(&self, links: bool) -> Place {
        use io::ErrorKind::{InvalidFilename, NotADirectory, NotFound};
        let found = if links {
            fs::symlink_metadata(&self.path)
        } else {
            fs::metadata(&self.path)
        };
        match found {
            Ok(meta) if self.folder.is_some_and(|folder| folder != meta.is_dir()) => {
                Place::Other(meta)
            }
            Ok(meta) => Place::Here(meta),
            Err(e)
                if matches!(e.kind(), InvalidFilename | NotADirectory | NotFound)
                    || e.raw_os_error() == Some(bu_sys::errno::ELOOP) =>
            {
                Place::Gone
            }
            Err(e) => Place::Unknown(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn a_name_means_one_file() {
        let dir = std::env::temp_dir().join(format!("zip-place-of-{}", std::process::id()));
        fs::create_dir_all(dir.join("folder")).unwrap();
        fs::create_dir(dir.join("shut")).unwrap();
        fs::write(dir.join("file"), b"").unwrap();
        for (target, name) in [
            ("file", "to-file"),
            ("folder", "to-folder"),
            ("nowhere", "to-none"),
            ("loop", "loop"),
        ] {
            symlink(target, dir.join(name)).unwrap();
        }
        let shut =
            |mode| fs::set_permissions(dir.join("shut"), fs::Permissions::from_mode(mode)).unwrap();
        shut(0);
        let root = fs::read_dir(dir.join("shut")).is_ok();
        let unknown = if root { "gone" } else { "unknown" };
        let see = |named: Named, links: bool| match named.find(links) {
            Place::Here(_) => "here",
            Place::Other(_) => "other",
            Place::Gone => "gone",
            Place::Unknown(_) => "unknown",
        };
        // The name, then what is there for an operand and for an entry, and for both with -y.
        for (name, [operand, entry, operand_y, entry_y]) in [
            ("file", ["here"; 4]),
            ("file/", ["gone", "other", "gone", "other"]),
            ("folder", ["here", "other", "here", "other"]),
            ("folder/", ["here"; 4]),
            ("to-file", ["here"; 4]),
            ("to-file/", ["gone", "other", "gone", "other"]),
            ("to-folder", ["here", "other", "here", "here"]),
            // As an operand, the slash leads through the link. As an entry, the link has
            // taken the place of the folder.
            ("to-folder/", ["here", "here", "here", "other"]),
            ("to-none", ["gone", "gone", "here", "here"]),
            ("loop", ["gone", "gone", "here", "here"]),
            ("absent", ["gone"; 4]),
            ("absent/", ["gone"; 4]),
            ("file/below", ["gone"; 4]),
            ("shut/below", [unknown; 4]),
        ] {
            let full = [dir.as_os_str().as_bytes(), b"/", name.as_bytes()].concat();
            // An entry has lost the slash that the operand still has.
            let stored = &full[1..];
            assert_eq!(see(Named::operand(&full), false), operand, "{name}");
            assert_eq!(
                see(Named::entry(Some(&full), stored), false),
                entry,
                "{name}"
            );
            assert_eq!(see(Named::operand(&full), true), operand_y, "{name} -y");
            assert_eq!(
                see(Named::entry(Some(&full), stored), true),
                entry_y,
                "{name} -y"
            );
            // Without one, it starts at the working directory.
            assert_eq!(see(Named::entry(None, stored), false), "gone", "{name}");
            assert_eq!(
                see(Named::entry(Some(b"*"), stored), true),
                "gone",
                "{name}"
            );
        }
        shut(0o700);
        fs::remove_dir_all(&dir).unwrap();
    }
}
