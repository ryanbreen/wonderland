//! A copy that cannot happen leaves the destination and its earlier backup.
//! The reference empties the one and loses the other.
use bu_copy::{Backup, Engine, Options};
use std::{fs, path::Path};

#[test]
fn refused_copies_change_nothing() {
    let dir = std::env::temp_dir().join(format!("bu-copy-refused-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [source, dest, earlier] = ["source", "dest", "dest~"].map(|name| dir.join(name));
    for path in [&source, &dest, &earlier] {
        fs::write(path, path.as_os_str().as_encoded_bytes()).unwrap();
    }
    let attempt = |source: &Path, backup| {
        let options = Options {
            clone: true,
            backup,
            ..Options::default()
        };
        let error = Engine::new(options)
            .run(source, &dest, |_| Ok(true))
            .unwrap_err();
        assert!(error.to_string().contains("failed to clone"), "{error}");
    };
    for source in [source.as_path(), Path::new("/dev/null")] {
        attempt(source, Backup::None);
        attempt(source, Backup::Simple("~".into()));
    }
    let kept = [&dest, &earlier].map(|path| fs::read(path).unwrap());
    let names = fs::read_dir(&dir).unwrap().count();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(kept[0], dest.as_os_str().as_encoded_bytes());
    assert_eq!(kept[1], earlier.as_os_str().as_encoded_bytes());
    assert_eq!(names, 3);
}
