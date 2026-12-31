//! The accounts of the sources beside the files, as id(1) has them, in the lines of the files.
use crate::{group_line, number, switch::Answer, user_line};
use bu_sys::accounts::{
    sources::{self, Key},
    Group, User,
};

/// Whether this program can ask a source itself. systemd-userdbd.service(8) knows those that are
/// none of ours.
pub fn has(source: &str) -> bool {
    const SOCKET: &str = "/run/systemd/userdb/io.systemd.NameServiceSwitch";
    matches!(source, "systemd" | "extrausers") || std::path::Path::new(SOCKET).exists()
}
/// The entry of a key, or all entries.
pub fn lines(source: &str, db: &str, key: Option<&[u8]>) -> Answer<Vec<u8>> {
    let key = key.map_or(Key::Any, |key| number(key).map_or(Key::Name(key), Key::Id));
    let is_one = !matches!(key, Key::Any);
    let (lines, doubt) = match db {
        "passwd" => {
            let (found, doubt) = sources::entries::<User>(source, key);
            (found.iter().map(|own| user_line(own, "x")).collect::<Vec<_>>(), doubt)
        }
        _ => {
            let (found, doubt) = sources::entries::<Group>(source, key);
            (found.iter().map(|own| group_line(own, "x")).collect(), doubt)
        }
    };
    match (&lines[..], doubt) {
        ([], Some(_)) => Answer::Away,
        ([], None) => Answer::Absent,
        ([first, ..], _) if is_one => Answer::Found(first.clone()),
        _ => Answer::Found(lines.concat()),
    }
}
pub fn groups(source: &str, name: &[u8]) -> Vec<u32> {
    sources::groups(source, name).0
}
