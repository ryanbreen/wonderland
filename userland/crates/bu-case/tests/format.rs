use bu_case::{first_difference, Fixture};
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn owner_ids_expand_only_where_the_entry_asks() {
    use std::os::unix::fs::MetadataExt;
    let fixture = Fixture::parse(
        r#"{"entries":[
        {"path":"map","kind":"file","text":"+{uid} a:41\n+{gid} b:42\n","owner_ids":true,"mtime":12345},
        {"path":"plain","kind":"file","text":"{uid}"}
    ]}"#,
    )
    .unwrap();
    let root = std::env::temp_dir().join(format!("bu-case-owner-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fixture.materialize(&root).unwrap();
    let owner = fs::metadata(root.join("map")).unwrap();
    let map = fs::read_to_string(root.join("map")).unwrap();
    let plain = fs::read_to_string(root.join("plain")).unwrap();
    fs::remove_dir_all(root).unwrap();

    assert_eq!(
        map,
        format!("+{} a:41\n+{} b:42\n", owner.uid(), owner.gid())
    );
    assert_eq!(owner.mtime(), 12345);
    assert_eq!(plain, "{uid}");
}
