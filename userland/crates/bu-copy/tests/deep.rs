//! Only the innermost directories of a deep copy stay open, and fewer under a low
//! limit of descriptors, which this process has.
use bu_copy::{Action, Engine, Options, Preserve};
use bu_sys::shell::{limit, set_limit, Limit};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

/// A chain of directories with a file in each, which comes after the directory.
fn chain(top: &Path, depth: usize) -> PathBuf {
    let mut at = top.to_owned();
    for _ in 0..depth {
        fs::create_dir_all(at.join("d")).unwrap();
        fs::write(at.join("z"), "text").unwrap();
        at.push("d");
    }
    at
}
fn files(top: &Path) -> usize {
    let chain = std::iter::successors(Some(top.to_owned()), |at| Some(at.join("d")));
    let chain = chain.take_while(|at| at.is_dir());
    chain.filter(|at| at.join("z").exists()).count()
}

/// Put a link in the place of the copy when its innermost directory is there.
fn swap(from: &Path, to: &Path, _: Option<&Path>, _: Action) {
    if from.ends_with("last") {
        let copy = to.ancestors().find(|path| path.ends_with("copy")).unwrap();
        fs::rename(copy, copy.with_file_name("aside")).unwrap();
        symlink("bait", copy).unwrap();
    }
}

#[test]
fn a_deep_copy_needs_few_descriptors_and_goes_nowhere_else() {
    let usual = limit(Limit::Files).unwrap();
    let few = |yes| {
        let limits = [if yes { Some(32) } else { usual[0] }, usual[1]];
        set_limit(Limit::Files, limits).unwrap()
    };
    let dir = std::env::temp_dir().join(format!("bu-copy-deep-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, copy, bait, aside] = ["source", "copy", "bait", "aside"].map(|n| dir.join(n));

    let last = chain(&source, 40);
    few(true);
    Engine::new(Options::recursive())
        .run(&source, &copy, |_| unreachable!())
        .unwrap();
    assert_eq!(files(&copy), 40);
    let options = Options {
        parents: true,
        preserve: Preserve::ALL,
        ..Options::recursive()
    };
    fs::create_dir(dir.join("into")).unwrap();
    let below = last.strip_prefix(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    Engine::new(options)
        .run(below, &Path::new("into").join(below), |_| unreachable!())
        .unwrap();
    assert!(dir.join("into").join(below).is_dir());
    // Std opens every directory on the way down.
    few(false);
    fs::remove_dir_all(&copy).unwrap();
    fs::remove_dir_all(&source).unwrap();

    let last = chain(&source, 20);
    fs::create_dir(last.join("last")).unwrap();
    fs::create_dir_all(bait.join(last.strip_prefix(&source).unwrap())).unwrap();
    few(true);
    let options = Options {
        report: Some(swap),
        ..Options::recursive()
    };
    let error = Engine::new(options)
        .run(&source, &copy, |_| unreachable!())
        .unwrap_err();
    assert!(error.to_string().contains("changed"), "{error}");
    assert_eq!(files(&bait), 0);
    few(false);
    // What was still open went on in the copy itself.
    assert!((1..20).contains(&files(&aside)));
    fs::remove_dir_all(dir).unwrap();
}
