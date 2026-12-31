//! Runs of `openssl ca` side by side, which share the list and the numbers of one authority.
use bu_case::Fixture;
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn twenty_at_once() {
    let folder = std::env::temp_dir().join(format!("openssl-office-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let folder = &Folder(folder).0;
    let files = Fixture::parse(include_str!("../suite/fixtures/office.json"));
    files.unwrap().materialize(folder).unwrap();
    let start = |line: String| {
        let mut own = Command::new(env!("CARGO_BIN_EXE_openssl"));
        own.args(["ca", "-config", "ca.cnf"]).args(line.split(' '));
        own.current_dir(folder).stdin(Stdio::null());
        own.stdout(Stdio::piped()).stderr(Stdio::piped());
        own.spawn().unwrap()
    };
    let lines = || {
        let text = fs::read_to_string(folder.join("index.txt")).unwrap();
        text.lines().map(str::to_string).collect::<Vec<_>>()
    };
    let before = lines().len();
    // Another authority with a list of its own, and the same numbers.
    fs::create_dir(folder.join("other")).unwrap();
    fs::copy(folder.join("index.txt"), folder.join("other/index.txt")).unwrap();
    let settings = fs::read_to_string(folder.join("ca.cnf")).unwrap();
    let settings = settings.replace("= index.txt", "= other/index.txt");
    assert!(settings.contains("other/index.txt"));
    fs::write(folder.join("other.cnf"), settings).unwrap();
    let mut all: Vec<_> = (0..20)
        .map(|n| {
            start(format!(
                "-batch -notext -in user.csr -subj /O=Example/CN=n{n} -out n{n}.pem"
            ))
        })
        .collect();
    // Others make lists and revoke meanwhile.
    all.push(start("-revoke ann.pem".into()));
    all.extend((0..5).map(|n| start(format!("-gencrl -out n{n}.crl"))));
    all.extend((0..10).map(|n| {
        start(format!(
            "-config other.cnf -batch -notext -in user.csr -subj /O=Example/CN=n{n} -out o{n}.pem"
        ))
    }));
    for own in all {
        let own = own.wait_with_output().unwrap();
        assert!(own.status.success(), "{own:?}");
    }
    let after = lines();
    let serials: HashSet<_> = after.iter().map(|own| own.split('\t').nth(3)).collect();
    assert_eq!((after.len(), serials.len()), (before + 21, before + 21));
    // No number is in both lists but those that were there before.
    let other = fs::read_to_string(folder.join("other/index.txt")).unwrap();
    let other: Vec<_> = other.lines().map(|own| own.split('\t').nth(3)).collect();
    assert_eq!(other.len(), before + 10);
    let shared = other.iter().filter(|own| serials.contains(*own)).count();
    assert_eq!(shared, before);
    let own: HashSet<_> = (0..20)
        .map(|n| fs::read(folder.join(format!("n{n}.pem"))).unwrap())
        .collect();
    assert_eq!(own.len(), 20);
    let lists: HashSet<_> = (0..5)
        .map(|n| fs::read(folder.join(format!("n{n}.crl"))).unwrap())
        .collect();
    assert_eq!(lists.len(), 5);
}
