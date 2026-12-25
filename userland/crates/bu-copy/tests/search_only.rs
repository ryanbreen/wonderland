//! A directory that its user can write and search, but not read, still takes a
//! copy. Root reads everything, so this says something only as another user.
use bu_copy::{Engine, Options, Preserve};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

fn chain(top: &Path, depth: usize) -> Vec<PathBuf> {
    let mut all = vec![top.to_owned()];
    for _ in 1..depth {
        all.push(all.last().unwrap().join("d"));
    }
    all
}

#[test]
fn directories_without_read_permission_take_a_copy() {
    let dir = std::env::temp_dir().join(format!("bu-copy-search-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    // More than stay open, so some are opened again on the way back.
    let source = chain(&dir.join("source"), 80);
    fs::create_dir_all(source.last().unwrap()).unwrap();
    for path in &source {
        fs::write(path.join("z"), "text").unwrap();
    }
    for (name, preserve) in [("plain", Preserve::default()), ("archive", Preserve::ALL)] {
        let copy = chain(&dir.join(name), 80);
        fs::create_dir_all(copy.last().unwrap()).unwrap();
        let mode = |bits| fs::Permissions::from_mode(bits);
        for path in copy.iter().rev() {
            fs::set_permissions(path, mode(0o300)).unwrap();
        }
        let options = Options {
            preserve,
            ..Options::recursive()
        };
        let result = Engine::new(options).run(&source[0], &copy[0], |_| unreachable!());
        for path in &copy {
            fs::set_permissions(path, mode(0o700)).unwrap();
        }
        result.unwrap();
        assert!(copy.iter().all(|path| path.join("z").is_file()));
    }
    fs::remove_dir_all(dir).unwrap();
}
