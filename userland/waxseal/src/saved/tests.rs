use super::*;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

struct Place(PathBuf, Talk);
impl Place {
    fn new(name: &str) -> Self {
        let own = std::env::temp_dir().join(format!("waxseal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&own);
        std::fs::create_dir_all(own.join("changes")).unwrap();
        let mut options = crate::options::Options::default();
        options.set("quiet", crate::options::Value::On(true));
        Self(own, Talk::new(&options))
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn write(&self, name: &str, text: &str, mode: u32) -> PathBuf {
        let path = self.path(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(mode)).unwrap();
        path
    }
    fn open(&self) -> PathBuf {
        self.path(OPEN)
    }
    /// The folders that are there, without the time in their names.
    fn folders(&self) -> Vec<String> {
        let all = std::fs::read_dir(self.path("changes")).unwrap().flatten();
        let all = all.map(|own| own.file_name().into_string().unwrap());
        all.map(|own| own.trim_end_matches(|c: char| c.is_ascii_digit()).into())
            .collect()
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}
fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().mode() & 0o777
}
fn text(text: &str) -> New {
    New::Text(text.into())
}

#[test]
fn changes_go_back() {
    let place = Place::new("saved");
    let (site, link) = (place.write("site", "old", 0o640), place.path("link"));
    let (new, module) = (place.path("more/new"), place.path("module"));
    symlink("site", &link).unwrap();
    let changes = Changes::from([
        (link.clone(), text("new")),
        (new.clone(), New::Made("key".into(), vec![site.clone()])),
        (module.clone(), New::Link("../module".into())),
    ]);
    begin(&place.open(), Kind::Apache, &changes).unwrap();
    for (path, new) in &changes {
        put(path, new).unwrap();
    }
    assert_eq!((read(&site), read(&new)), ("new".into(), "key".into()));
    assert!(link.is_symlink() && module.is_symlink());
    // A file has the mode of the one that it was made of.
    assert_eq!((mode(&site), mode(&new)), (0o640, 0o640));
    back(&place.1, &place.open()).unwrap();
    assert_eq!((read(&site), mode(&site)), ("old".into(), 0o640));
    assert!(link.is_symlink() && !new.exists() && !module.is_symlink());
    assert_eq!(place.folders(), [""; 0]);
}

/// A file that is there already, and gets text of one that not everybody may read, is no more open
/// than that one.
#[test]
fn text_stays_with_those_who_may_read_it() {
    let place = Place::new("closed");
    for (own, from, both) in [
        (0o644, 0o640, 0o640),
        (0o644, 0o600, 0o600),
        (0o600, 0o644, 0o600),
        (0o664, 0o644, 0o664),
    ] {
        let site = place.write("site", "old", own);
        let secret = place.write("secret", "key", from);
        let open = place.write("open", "", 0o644);
        put(&site, &New::Made("both".into(), vec![open, secret])).unwrap();
        assert_eq!((read(&site), mode(&site)), ("both".into(), both));
    }
}

/// Somebody changed one file, deleted another, and went on with a new one after the run was cut
/// off.
#[test]
fn what_others_changed_since_stays() {
    let place = Place::new("others");
    let [ours, theirs, gone] =
        ["ours", "theirs", "gone"].map(|name| place.write(name, name, 0o644));
    let new = place.path("new");
    let changes = [&ours, &theirs, &gone, &new].map(|path| (path.clone(), text("waxseal")));
    begin(&place.open(), Kind::Nginx, &changes.clone().into()).unwrap();
    for (path, new) in &changes {
        put(path, new).unwrap();
    }
    std::fs::write(&theirs, "admin").unwrap();
    std::fs::write(&new, "admin").unwrap();
    std::fs::remove_file(&gone).unwrap();
    back(&place.1, &place.open()).unwrap();
    assert_eq!(read(&ours), "ours");
    assert_eq!(
        (read(&theirs), read(&new)),
        ("admin".into(), "admin".into())
    );
    assert!(!gone.exists());
    // The old text is still there, and in the way of no later run.
    assert_eq!(place.folders(), [LEFT]);
    let mut all = std::fs::read_dir(place.path("changes")).unwrap().flatten();
    let left = all.next().unwrap().path();
    let mut copies: Vec<_> = ["0", "2", "3"]
        .iter()
        .map(|own| read(&left.join(own)))
        .collect();
    copies.sort();
    assert_eq!(copies, ["gone", "ours", "theirs"]);
}

/// A run can be cut off at each step, and also while the next one takes its changes back.
#[test]
fn a_cut_at_any_step_mends() {
    let place = Place::new("cut");
    let sites = ["a", "b"].map(|name| place.write(name, name, 0o644));
    let changes: Changes = sites
        .iter()
        .map(|path| (path.clone(), text("new")))
        .collect();
    let is_old = || {
        assert_eq!(sites.each_ref().map(|path| read(path)), ["a", "b"]);
        assert!(!place.path(".b.new").exists());
        assert_eq!(place.folders(), [""; 0]);
    };
    // Copies without a list, or with a part of one.
    std::fs::create_dir(place.open()).unwrap();
    place.write("changes/unfinished/0", "a", 0o600);
    place.write("changes/unfinished/.files.json.new", "{\"ser", 0o600);
    back(&place.1, &place.open()).unwrap();
    is_old();
    for made in 0..=2 {
        begin(&place.open(), Kind::Nginx, &changes).unwrap();
        sites[..made]
            .iter()
            .for_each(|path| put(path, &text("new")).unwrap());
        // The next file was on its way, and one is back already.
        place.write(".b.new", "ne", 0o644);
        std::fs::write(&sites[0], "a").unwrap();
        // The copies of another run were on their way out.
        std::fs::create_dir(place.path("changes/gone")).unwrap();
        place.write("changes/gone/0", "x", 0o600);
        back(&place.1, &place.open()).unwrap();
        is_old();
    }
    // A copy that is not whole is no way back.
    begin(&place.open(), Kind::Nginx, &changes).unwrap();
    put(&sites[1], &text("new")).unwrap();
    place.write("changes/unfinished/1", "", 0o600);
    back(&place.1, &place.open()).unwrap();
    assert_eq!(read(&sites[1]), "new");
    assert_eq!(place.folders(), [LEFT]);
}
