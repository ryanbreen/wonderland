use bu_opt::{Arg, Spec};

const USERADD_HELP: &str = r#"Usage: useradd [OPTIONS] LOGIN
Create an account, locked unless -p gives a password.
  -m, --create-home  Create the home from the skeleton.
  -s, --shell PATH  Set the login shell.
  -G, --groups LIST  Set comma-separated supplementary groups.
  -u, --uid ID  Select the user ID.
  -d, --home-dir PATH  Set the home path.
  -r, --system  Allocate in the system ID range.
  -c, --comment TEXT  Set the account comment.
  -g, --gid GROUP  Select a primary group.
  -e, --expiredate DATE  Set the expiry day or clear with -1.
  -M, --no-create-home  Leave the filesystem unchanged.
  -P, --prefix DIR  Edit a caller-owned offline database.
  -U, --user-group  Create a same-named private group.
  -R, --root DIR  Resolve account paths under DIR.
  -N, --no-user-group  Use the default group and create none.
  -o, --non-unique  Accept a user ID that is in use, with -u.
  -p, --password HASH  Set the password field.
  -f, --inactive DAYS  Set the days from password expiry to a locked account.
  -b, --base-dir DIR  Put the home in DIR.
  -k, --skel DIR  Take the files of a new home from DIR, with -m.
  -K, --key KEY=VALUE  Replace a setting of login.defs.
  -l, --no-log-init  Keep the count of failed logins of the user ID.
  -F, --add-subids-for-system  Give a system account subordinate IDs too.
  -D, --defaults  Print the defaults, or change them with -b, -e, -f, -g, and -s.
  -Z, --selinux-user USER  Refused: there is no SELinux.
      --badname  Accept a name that new accounts do not get.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const USERADD: &[Spec] = &[
    Spec::new("create-home", Some('m'), Arg::Flag),
    Spec::new("shell", Some('s'), Arg::Required),
    Spec::new("groups", Some('G'), Arg::Required),
    Spec::new("uid", Some('u'), Arg::Required),
    Spec::new("home-dir", Some('d'), Arg::Required),
    Spec::new("system", Some('r'), Arg::Flag),
    Spec::new("comment", Some('c'), Arg::Required),
    Spec::new("gid", Some('g'), Arg::Required),
    Spec::new("expiredate", Some('e'), Arg::Required),
    Spec::new("no-create-home", Some('M'), Arg::Flag),
    Spec::new("prefix", Some('P'), Arg::Required),
    Spec::new("user-group", Some('U'), Arg::Flag),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("no-user-group", Some('N'), Arg::Flag),
    Spec::new("non-unique", Some('o'), Arg::Flag),
    Spec::new("password", Some('p'), Arg::Required),
    Spec::new("inactive", Some('f'), Arg::Required),
    Spec::new("base-dir", Some('b'), Arg::Required),
    Spec::new("skel", Some('k'), Arg::Required),
    Spec::new("key", Some('K'), Arg::Required),
    Spec::new("no-log-init", Some('l'), Arg::Flag),
    Spec::new("add-subids-for-system", Some('F'), Arg::Flag),
    Spec::new("defaults", Some('D'), Arg::Flag),
    Spec::new("selinux-user", Some('Z'), Arg::Required),
    Spec::new("badname", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const USERDEL_HELP: &str = r#"Usage: userdel [OPTIONS] LOGIN
Remove an account and its memberships.
  -r, --remove  Remove the owned home and mail spool.
  -f, --force  Allow removal despite a running process, and remove the group.
  -R, --root DIR  Resolve account paths under DIR.
  -P, --prefix DIR  Edit a caller-owned offline database.
  -Z, --selinux-user  Refused: there is no SELinux.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const USERDEL: &[Spec] = &[
    Spec::new("remove", Some('r'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("prefix", Some('P'), Arg::Required),
    Spec::new("selinux-user", Some('Z'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const USERMOD_HELP: &str = r#"Usage: usermod [OPTIONS] LOGIN
Change an account.
  -a, --append  Add groups without removing existing memberships.
  -G, --groups LIST  Set comma-separated supplementary groups.
  -s, --shell PATH  Set the login shell.
  -l, --login NAME  Rename the login and update memberships.
  -L, --lock  Disable password authentication.
  -U, --unlock  Remove one password lock without creating an empty password.
  -d, --home PATH  Set the home path.
  -m, --move-home  Move the owned home to the new path.
  -c, --comment TEXT  Set the account comment.
  -g, --gid GROUP  Select a primary group.
  -e, --expiredate DATE  Set the expiry day or clear with -1.
  -R, --root DIR  Resolve account paths under DIR.
  -P, --prefix DIR  Edit a caller-owned offline database.
  -r, --remove  Remove the memberships that -G names.
  -u, --uid ID  Change the user ID, and give the home's files to it.
  -o, --non-unique  Accept a user ID that is in use, with -u.
  -p, --password HASH  Set the password field.
  -f, --inactive DAYS  Set the days from password expiry to a locked account.
  -v, --add-subuids FIRST-LAST  Give the user subordinate user IDs.
  -V, --del-subuids FIRST-LAST  Take subordinate user IDs away.
  -w, --add-subgids FIRST-LAST  Give the user subordinate group IDs.
  -W, --del-subgids FIRST-LAST  Take subordinate group IDs away.
  -Z, --selinux-user USER  Refused: there is no SELinux.
  -b, --badname  Accept a name that new accounts do not get.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const USERMOD: &[Spec] = &[
    Spec::new("append", Some('a'), Arg::Flag),
    Spec::new("groups", Some('G'), Arg::Required),
    Spec::new("shell", Some('s'), Arg::Required),
    Spec::new("login", Some('l'), Arg::Required),
    Spec::new("lock", Some('L'), Arg::Flag),
    Spec::new("unlock", Some('U'), Arg::Flag),
    Spec::new("home", Some('d'), Arg::Required),
    Spec::new("move-home", Some('m'), Arg::Flag),
    Spec::new("comment", Some('c'), Arg::Required),
    Spec::new("gid", Some('g'), Arg::Required),
    Spec::new("expiredate", Some('e'), Arg::Required),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("prefix", Some('P'), Arg::Required),
    Spec::new("remove", Some('r'), Arg::Flag),
    Spec::new("uid", Some('u'), Arg::Required),
    Spec::new("non-unique", Some('o'), Arg::Flag),
    Spec::new("password", Some('p'), Arg::Required),
    Spec::new("inactive", Some('f'), Arg::Required),
    Spec::new("add-subuids", Some('v'), Arg::Required),
    Spec::new("del-subuids", Some('V'), Arg::Required),
    Spec::new("add-subgids", Some('w'), Arg::Required),
    Spec::new("del-subgids", Some('W'), Arg::Required),
    Spec::new("selinux-user", Some('Z'), Arg::Required),
    Spec::new("badname", Some('b'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const GROUPADD_HELP: &str = r#"Usage: groupadd [OPTIONS] GROUP
Allocate a group.
  -g, --gid ID  Select the group ID.
  -r, --system  Allocate in the system ID range.
  -R, --root DIR  Resolve account paths under DIR.
  -P, --prefix DIR  Edit a caller-owned offline database.
  -f, --force  Accept an existing name or allocate if the ID is taken.
  -o, --non-unique  Accept a group ID that is in use, with -g.
  -p, --password HASH  Set the password field.
  -K, --key KEY=VALUE  Replace a setting of login.defs.
  -U, --users LIST  Set the comma-separated members.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const GROUPADD: &[Spec] = &[
    Spec::new("gid", Some('g'), Arg::Required),
    Spec::new("system", Some('r'), Arg::Flag),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("prefix", Some('P'), Arg::Required),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("non-unique", Some('o'), Arg::Flag),
    Spec::new("password", Some('p'), Arg::Required),
    Spec::new("key", Some('K'), Arg::Required),
    Spec::new("users", Some('U'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const GROUPDEL_HELP: &str = r#"Usage: groupdel [OPTIONS] GROUP
Remove a group.
  -f, --force  Remove it even if it is the primary group of a user.
  -R, --root DIR  Resolve account paths under DIR.
  -P, --prefix DIR  Edit a caller-owned offline database.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const GROUPDEL: &[Spec] = &[
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("prefix", Some('P'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const GROUPMOD_HELP: &str = r#"Usage: groupmod [OPTIONS] GROUP
Rename a group or change its numeric id.
  -n, --new-name NAME  Set the new group name.
  -g, --gid ID  Select the group ID.
  -R, --root DIR  Resolve account paths under DIR.
  -P, --prefix DIR  Edit a caller-owned offline database.
  -o, --non-unique  Accept a group ID that is in use, with -g.
  -p, --password HASH  Set the password field.
  -U, --users LIST  Set the comma-separated members.
  -a, --append  Add the members of -U and keep the others.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const GROUPMOD: &[Spec] = &[
    Spec::new("new-name", Some('n'), Arg::Required),
    Spec::new("gid", Some('g'), Arg::Required),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("prefix", Some('P'), Arg::Required),
    Spec::new("non-unique", Some('o'), Arg::Flag),
    Spec::new("password", Some('p'), Arg::Required),
    Spec::new("users", Some('U'), Arg::Required),
    Spec::new("append", Some('a'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const PWCK_HELP: &str = r#"Usage: pwck [OPTIONS] [PASSWD [SHADOW]]
Check the files of the accounts, and ask about each repair.
  -b, --badname  Accept every user name.
  -r, --read-only  Answer no to every question, and change nothing.
  -s, --sort  Sort both files by numeric ID, and ask nothing.
  -R, --root DIR  Resolve account paths under DIR.
  -q, --quiet  Leave out what is only a warning.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const PWCK: &[Spec] = &[
    Spec::new("badname", Some('b'), Arg::Flag),
    Spec::new("read-only", Some('r'), Arg::Flag),
    Spec::new("sort", Some('s'), Arg::Flag),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const GRPCK_HELP: &str = r#"Usage: grpck [OPTIONS] [GROUP [GSHADOW]]
Check the files of the groups, and ask about each repair.
  -r, --read-only  Answer no to every question, and change nothing.
  -s, --sort  Sort both files by numeric ID, and ask nothing.
  -R, --root DIR  Resolve account paths under DIR.
  -q, --quiet  Accepted for old scripts, and changes nothing.
  -S, --silence-warnings  Leave out members that only one file has.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const GRPCK: &[Spec] = &[
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("read-only", Some('r'), Arg::Flag),
    Spec::new("sort", Some('s'), Arg::Flag),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("silence-warnings", Some('S'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

const CHAGE_HELP: &str = r#"Usage: chage [OPTIONS] LOGIN
Display or set account aging dates.
  -l, --list  Show the current dates and intervals.
  -M, --maxdays N  Set the maximum password age.
  -E, --expiredate DATE  Set the expiry day or clear with -1.
  -d, --lastday DATE  Set the password change day or use 0 to require a change.
  -i, --iso8601  Display dates as YYYY-MM-DD.
  -m, --mindays N  Set the minimum password age.
  -I, --inactive N  Set the grace period after password expiry.
  -W, --warndays N  Set the expiration warning interval.
  -R, --root DIR  Resolve account paths under DIR.
  -P, --prefix DIR  Edit a caller-owned offline database.
      --version  Print the program version.
  -h, --help  Show usage.
"#;
const CHAGE: &[Spec] = &[
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("maxdays", Some('M'), Arg::Required),
    Spec::new("expiredate", Some('E'), Arg::Required),
    Spec::new("lastday", Some('d'), Arg::Required),
    Spec::new("iso8601", Some('i'), Arg::Flag),
    Spec::new("mindays", Some('m'), Arg::Required),
    Spec::new("inactive", Some('I'), Arg::Required),
    Spec::new("warndays", Some('W'), Arg::Required),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("prefix", Some('P'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn options(tool: &str) -> (&'static str, &'static [Spec]) {
    match tool {
        "useradd" => (USERADD_HELP, USERADD),
        "userdel" => (USERDEL_HELP, USERDEL),
        "usermod" => (USERMOD_HELP, USERMOD),
        "groupadd" => (GROUPADD_HELP, GROUPADD),
        "groupdel" => (GROUPDEL_HELP, GROUPDEL),
        "groupmod" => (GROUPMOD_HELP, GROUPMOD),
        "pwck" => (PWCK_HELP, PWCK),
        "grpck" => (GRPCK_HELP, GRPCK),
        "chage" => (CHAGE_HELP, CHAGE),
        _ => unreachable!(),
    }
}
