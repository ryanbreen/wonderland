//! Reads one item of the list again, by the rules of the first scan.
use crate::{
    remove::{entry, open_folder},
    scan::{scan, scan_item, Options, Report, Top},
    tree::{Builder, Id, Tree},
    watch::{Stop, Watch},
};
use std::{ffi::OsStr, io, os::unix::ffi::OsStrExt, path::Path};

pub enum Again {
    /// It has this number now. What it is can be something else too.
    Read(Id),
    /// The disk has it no more, and so neither has the tree.
    Gone,
    /// Why it could not be read whole. What was known stays.
    Lost(String),
}

/// Read an item again, and put it in the place of what was there. The totals are the caller's to
/// count.
pub fn read_again(
    tree: &mut Tree,
    top: &mut Top,
    id: Id,
    options: &Options,
    watch: &mut dyn Watch,
) -> Result<Again, Stop> {
    let from = tree.end();
    let name = tree.name(id).to_owned();
    let lost = |e: &io::Error| {
        let reason = bu_diag::file_error(e);
        Ok(Again::Lost(format!("Error changing directory: {reason}")))
    };
    let device = tree.root.and_then(|root| tree.folder(root));
    let device = device.map_or(0, |folder| folder.device);
    let mut new_top = None;
    let parent = match tree.parent(id) {
        // The path can stand for another folder now.
        None => match Top::open(Path::new(OsStr::from_bytes(&name))) {
            Ok(there) => {
                new_top = Some(there);
                None
            }
            Err(reason) => return Ok(Again::Lost(reason)),
        },
        Some(parent) => {
            let folder = open_folder(tree, top, parent);
            let there = folder.and_then(|folder| {
                entry(tree, &folder, id).status()?;
                Ok(folder)
            });
            match there {
                Ok(folder) => Some((folder, tree.path(parent))),
                Err(e) if is_missing(&e) => {
                    tree.remove(id, tree.before(id));
                    return Ok(Again::Gone);
                }
                Err(e) => return lost(&e),
            }
        }
    };
    let mut sink = Builder::new(tree);
    let read = match (&new_top, parent) {
        (Some(there), _) => scan(there, options, &mut sink, watch),
        (_, Some((folder, path))) => {
            scan_item((folder, &path), &name, device, options, &mut sink, watch)
        }
        (None, None) => return lost(&io::ErrorKind::NotFound.into()),
    };
    let new = sink.top;
    let (new, error) = match (read, new) {
        (Ok(Report { error: None, .. }), Some(new)) => {
            tree.replace(id, new);
            if let Some(there) = new_top {
                *top = there;
            }
            find_names(tree, top, from);
            return Ok(Again::Read(new));
        }
        (Ok(report), new) => (new, Ok(Again::Lost(report.error.unwrap_or_default()))),
        (Err(Stop::Said(reason)), new) => (new, Ok(Again::Lost(reason))),
        (Err(stop), new) => (new, Err(stop)),
    };
    if let Some(new) = new {
        tree.forget(new);
    }
    error
}

/// A file that had one name before can have a second one in what was read from this number on.
/// It counts once then.
fn find_names(tree: &mut Tree, top: &Top, from: Id) {
    let (files, old) = tree.new_names(from);
    for id in old {
        let parent = tree.parent(id).ok_or(io::ErrorKind::NotFound.into());
        let folder = parent.and_then(|parent| open_folder(tree, top, parent));
        let status = folder.and_then(|folder| entry(tree, &folder, id).status());
        let file = status.map(|status| (status.st_dev, status.st_ino));
        if let Some(file) = file.ok().filter(|file| files.contains(file)) {
            tree.link(id, file);
        }
    }
    tree.link_to_old_names(from);
}

fn is_missing(e: &io::Error) -> bool {
    use io::ErrorKind::{NotADirectory, NotFound};
    // Some systems call a link in the place of a folder a loop.
    matches!(e.kind(), NotFound | NotADirectory) || e.raw_os_error() == Some(bu_sys::errno::ELOOP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        item::{DIRECTORY, EXCLUDED},
        scan::Pattern,
        watch::Quiet,
    };
    use std::{fs, path::PathBuf};

    struct Place(PathBuf);
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// a (data of 100000 bytes, main.o), b, and cache, which has a tag and big
    fn read(name: &str, options: &Options) -> (Place, Tree, Top) {
        let place = Place(std::env::temp_dir().join(format!("ncdu-{name}-{}", std::process::id())));
        for folder in ["a", "b", "cache"] {
            fs::create_dir_all(place.0.join(folder)).unwrap();
        }
        let tag = "Signature: 8a477f597d28d172789f06886806bc55\n";
        for (file, text) in [
            ("a/data", "d".repeat(100_000)),
            ("a/main.o", "o".into()),
            ("cache/CACHEDIR.TAG", tag.into()),
            ("cache/big", "b".into()),
        ] {
            fs::write(place.0.join(file), text).unwrap();
        }
        let mut tree = Tree::new(false);
        let top = Top::open(&place.0).unwrap();
        let mut sink = Builder::new(&mut tree);
        scan(&top, options, &mut sink, &mut Quiet).unwrap();
        tree.root = sink.top;
        tree.count();
        (place, tree, top)
    }
    fn child(tree: &Tree, folder: Id, name: &str) -> Id {
        let mut all = tree.children(folder);
        all.find(|&id| tree.name(id) == name.as_bytes()).unwrap()
    }
    fn again(tree: &mut Tree, top: &mut Top, id: Id, options: &Options) -> Id {
        let Again::Read(new) = read_again(tree, top, id, options, &mut Quiet).unwrap() else {
            panic!("not read");
        };
        tree.count();
        new
    }

    #[test]
    fn a_second_name_after_the_scan_counts_once() {
        let options = Options::default();
        let (place, mut tree, mut top) = read("names", &options);
        let root = tree.root.unwrap();
        let before = tree.size(root);
        let names = [place.0.join("a/data"), place.0.join("b/two")];
        fs::hard_link(&names[0], &names[1]).unwrap();
        let b = child(&tree, root, "b");
        let b = again(&mut tree, &mut top, b, &options);
        let grown = tree.size(root) - before;
        assert!(tree.size(b) >= 100_000 && grown < 100_000, "{grown}");
        let two = child(&tree, b, "two");
        let others: Vec<_> = tree
            .other_links(two)
            .iter()
            .map(|&n| tree.path(n))
            .collect();
        assert_eq!(others.len(), 1);
        assert!(others[0].ends_with(b"/a/data"));
        // One goes, and only the folder of the other one is read.
        fs::remove_file(&names[1]).unwrap();
        let a = child(&tree, root, "a");
        again(&mut tree, &mut top, a, &options);
        assert_eq!(tree.size(root), before + grown);
    }

    #[test]
    fn what_was_left_out_stays_out() {
        let options = Options {
            exclude_caches: true,
            patterns: vec![Pattern::new(b"*.o")],
            ..Options::default()
        };
        let (_place, mut tree, mut top) = read("rules", &options);
        let root = tree.root.unwrap();
        for name in ["cache", "a"] {
            let old = child(&tree, root, name);
            let was = (tree.flags(old), tree.items(old), tree.size(old));
            let new = again(&mut tree, &mut top, old, &options);
            assert_eq!((tree.flags(new), tree.items(new), tree.size(new)), was);
        }
        assert_eq!(
            tree.flags(child(&tree, root, "cache")),
            DIRECTORY | EXCLUDED
        );
        let a = child(&tree, root, "a");
        assert_eq!(tree.flags(child(&tree, a, "main.o")), EXCLUDED);
    }

    #[test]
    fn what_cannot_be_read_again_stays_as_it_was() {
        let options = Options::default();
        let (place, mut tree, mut top) = read("moved", &options);
        let root = tree.root.unwrap();
        let items = tree.items(root);
        let away = place.0.with_extension("away");
        // Another folder has the path of the top, and one with the same name.
        fs::rename(&place.0, &away).unwrap();
        fs::create_dir_all(place.0.join("a")).unwrap();
        let a = child(&tree, root, "a");
        let result = read_again(&mut tree, &mut top, a, &options, &mut Quiet).unwrap();
        tree.count();
        assert!(matches!(result, Again::Lost(_)));
        assert_eq!(tree.items(root), items);
        // The top itself is what its path leads to.
        let root = again(&mut tree, &mut top, root, &options);
        assert_eq!((tree.root, tree.items(root)), (Some(root), 1));
        let a = child(&tree, root, "a");
        fs::remove_dir(place.0.join("a")).unwrap();
        let result = read_again(&mut tree, &mut top, a, &options, &mut Quiet).unwrap();
        tree.count();
        assert!(matches!(result, Again::Gone));
        assert_eq!(tree.items(root), 0);
        fs::remove_dir_all(&away).unwrap();
    }
}
