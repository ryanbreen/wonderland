//! Extended attributes survive cp -a and a move that copies.
use bu_copy::{Engine, Options, Preserve};
use bu_sys::xattr::path as xattr;
use std::{fs, io, path::Path};

const NAME: &[u8] = b"user.origin";

fn value(path: &Path) -> io::Result<Vec<u8>> {
    let mut buf = vec![0; 1 << 16];
    let len = xattr::get(path, true, NAME, &mut buf)?;
    buf.truncate(len);
    Ok(buf)
}

#[test]
fn copies_and_moves_keep_attributes() {
    let dir = std::env::temp_dir().join(format!("bu-copy-xattr-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [tree, copy, moved] = ["tree", "copy", "moved"].map(|name| dir.join(name));
    fs::create_dir(&tree).unwrap();
    let file = tree.join("file");
    fs::write(&file, "text").unwrap();
    // Longer than the first buffer that the engine tries.
    let long = vec![b'x'; 5000];
    xattr::set(&file, true, NAME, &long).unwrap();
    xattr::set(&tree, true, NAME, b"directory").unwrap();
    // A mode without write permission still takes its attributes.
    let mut mode = fs::metadata(&file).unwrap().permissions();
    mode.set_readonly(true);
    fs::set_permissions(&file, mode).unwrap();

    let refuse = |_: &Path| unreachable!();
    let archive = Options {
        preserve: Preserve::ALL,
        warn: |text| panic!("{text}"),
        ..Options::recursive()
    };
    let mut engine = Engine::new(archive);
    engine.run(&tree, &copy, refuse).unwrap();
    assert!(!engine.incomplete());
    let moving = Options {
        warn: |text| panic!("{text}"),
        ..Options::moving()
    };
    Engine::new(moving).cross_device(&tree, &moved, refuse).unwrap();
    assert!(!tree.exists());
    for tree in [&copy, &moved] {
        assert_eq!(value(tree).unwrap(), b"directory");
        assert_eq!(value(&tree.join("file")).unwrap(), long);
    }
    // Without -a, none are copied.
    let plain = dir.join("plain");
    Engine::new(Options::default()).run(&copy.join("file"), &plain, refuse).unwrap();
    assert!(value(&plain).is_err());
    fs::remove_dir_all(&dir).unwrap();
}
