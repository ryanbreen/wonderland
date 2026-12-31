//! Which messages are of a unit, by journalctl(1) and systemd.journal-fields(7).
use crate::Match;

/// The identifier of the messages that tell of a program's end with a dump of its memory.
const DUMP: &str = "fc2e22bc6ee647b6b90729ab34a250b1";

/// The fields that name units, for a pattern of them.
pub const UNIT_FIELDS: [&str; 5] = [
    "_SYSTEMD_UNIT",
    "UNIT",
    "OBJECT_SYSTEMD_UNIT",
    "COREDUMP_UNIT",
    "_SYSTEMD_SLICE",
];
pub const USER_UNIT_FIELDS: [&str; 5] = [
    "_SYSTEMD_USER_UNIT",
    "USER_UNIT",
    "OBJECT_SYSTEMD_USER_UNIT",
    "COREDUMP_USER_UNIT",
    "_SYSTEMD_USER_SLICE",
];

/// What the unit writes, and what the manager and the system's programs say of it. Only they can
/// have these fields with these users and processes.
pub fn unit(name: &str) -> Match {
    let is = Match::is;
    let manager = [is("_PID", "1"), is("_SYSTEMD_CGROUP", "/init.scope")];
    let mut any = vec![
        is("_SYSTEMD_UNIT", name),
        Match::All(vec![is("UNIT", name), Match::Any(manager.into())]),
        Match::All(vec![is("OBJECT_SYSTEMD_UNIT", name), is("_UID", "0")]),
        // The program that tells of it does not run as root.
        Match::All(vec![is("COREDUMP_UNIT", name), is("MESSAGE_ID", DUMP)]),
    ];
    if name.ends_with(".slice") {
        any.push(is("_SYSTEMD_SLICE", name));
    }
    Match::Any(any)
}

/// The same for a unit of a user's own manager.
pub fn user_unit(name: &str, user: u32) -> Match {
    let is = Match::is;
    let user = user.to_string();
    let own = |field| Match::All(vec![is(field, name), is("_UID", &user)]);
    let mut any = vec![
        own("_SYSTEMD_USER_UNIT"),
        own("USER_UNIT"),
        own("COREDUMP_USER_UNIT"),
        Match::All(vec![is("OBJECT_SYSTEMD_USER_UNIT", name), is("_UID", "0")]),
    ];
    if name.ends_with(".slice") {
        any.push(own("_SYSTEMD_USER_SLICE"));
    }
    Match::Any(any)
}
