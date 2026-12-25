//! What a capture cannot show: the pinned container has no object of its own,
//! and every value of one differs from run to run. The expected text is
//! util-linux 2.41.5's lsipc's for such objects, observed as a black box.
use super::*;
use bu_sys::sysinfo::Ipc;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

fn root(test: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("lsipc-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("etc")).unwrap();
    fs::write(root.join("etc/passwd"), "root:x:0:0::/:/bin/sh\nann:x:1000:7::/:/bin/sh\n").unwrap();
    fs::write(root.join("etc/group"), "root:x:0:\nstaff:x:7:\n").unwrap();
    root
}

fn row(object: &Object, columns: &str) -> String {
    let cells = columns.split(',').map(|column| String::from_utf8(cell(object, column)).unwrap());
    cells.collect::<Vec<_>>().join("|")
}

fn asked(line: &str) -> Result<Vec<&'static str>, Failure> {
    let args: Vec<OsString> = line.split(' ').map(OsString::from).collect();
    match parse(&args)? {
        Asked::List(given) => Ok(given.columns()?.iter().map(|known| known.column.name).collect()),
        _ => panic!(),
    }
}

#[test]
fn records() {
    let root = root("records");
    let mut view = View::new(&root);
    let padded = cfg!(target_arch = "x86_64");
    let mut r = [0; 16];
    r[0] = 0x1234 | 1000 << 32;
    r[1] = 7;
    r[2] = 7 | 0o3640 << 32;
    // A time in the year 2000 shows its day alone.
    (r[6], r[7], r[9], r[10], r[11]) = (70000, 951_825_600, 951_825_600, 21 | 22 << 32, 3);
    let segment = view.record(Ipc::Memory, 42, &r);
    assert_eq!(
        row(&segment, "KEY,ID,PERMS,OWNER,GROUP,CUID,CUSER,CGROUP,SIZE,NATTCH,STATUS,CPID,LPID,DETACH"),
        "0x00001234|42|rw-r-----|ann|staff|0|root|staff|68.4K|3|dest,locked|21|22|"
    );
    assert!(row(&segment, "CTIME").starts_with("2000-Feb"));
    (view.bytes, view.numeric) = (true, true);
    assert_eq!(row(&view.record(Ipc::Memory, 42, &r), "SIZE,PERMS"), "70000|0640");
    (r[9], r[10], r[12]) = (66, 4, 5 | 6 << 32);
    assert_eq!(row(&view.record(Ipc::Queue, 1, &r), "USEDBYTES,MSGS,LSPID,LRPID"), "66|4|5|6");
    r[if padded { 10 } else { 8 }] = 29;
    assert_eq!(row(&view.record(Ipc::Semaphore, 1, &r), "NSEMS"), "29");
    // An owner without a name.
    r[0] = 1 << 32;
    assert_eq!(row(&view.record(Ipc::Memory, 0, &r), "OWNER,USER,UID"), "1||1");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn posix_objects() {
    let root = root("posix");
    fs::create_dir_all(root.join("dev/shm")).unwrap();
    fs::create_dir_all(root.join("dev/mqueue")).unwrap();
    let file = |name: &str, bytes: &[u8]| {
        let path = root.join("dev").join(name);
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    };
    file("shm/two words", b"hello\n");
    file("shm/sem.five", &[&5u32.to_ne_bytes()[..], &[0; 28]].concat());
    bu_sys::make_node(&root.join("dev/shm/sem.pipe"), bu_sys::S_IFIFO | 0o644, 0).unwrap();
    std::os::unix::fs::symlink("two words", root.join("dev/shm/sem.link")).unwrap();
    file("mqueue/jobs", b"QSIZE:16         NOTIFY:0     SIGNO:0     NOTIFY_PID:0     \n");
    let shown = |line: &str| {
        let args: Vec<OsString> = line.split(' ').map(OsString::from).collect();
        let mut out = Vec::new();
        run(&args, &root, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    assert_eq!(shown("-M -o NAME,SIZE,PERMS"), "NAME      SIZE     PERMS\ntwo words   6B rw-r-----\n");
    assert_eq!(shown("-S -r -P -o NAME,SVAL,PERMS"), "NAME SVAL PERMS\nfive 5 0640\n");
    assert_eq!(shown("-Q -n -o NAME,USEDBYTES"), "NAME=\"/jobs\"\nUSEDBYTES=\"16B\"\n");
    let line = |label: &str, value: &str| format!("{label:<36}{value:<36}\n");
    assert_eq!(shown("-Q -N /jobs -o NAME,USEDBYTES"), line("Name:", "/jobs") + &line("Bytes used:", "16B"));
    assert_eq!(shown("-S -N none"), "");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn columns_and_conflicts() {
    let wrong = |line: &str| asked(line).unwrap_err().unwrap_or_default();
    assert_eq!(asked("-q -t").unwrap()[6..], ["LSPID", "LRPID", "SEND", "RECV", "CTIME"]);
    assert_eq!(asked("-m -t").unwrap()[9..], ["LPID", "ATTACH", "DETACH", "COMMAND"]);
    assert_eq!(asked("-M -c -o x").unwrap_err().unwrap(), "mutually exclusive arguments: --creator --output --time");
    assert_eq!(asked("-S -o +cuid").unwrap()[4..], ["SVAL", "CUID"]);
    assert_eq!(wrong("-m -o ID,SVAL,KEY"), "column SVAL,KEY does not apply to the specified IPC");
    assert_eq!(wrong("-m -o ID,sval,nope"), "unknown column: nope");
    assert_eq!(wrong("-i 3"), "--global is mutually exclusive with --creator, --id, --name and --time");
    assert_eq!(wrong("-m -N x"), "--name is for POSIX IPC, and --id for System V IPC");
    assert_eq!(wrong("-m -i 0x1"), "failed to parse IPC identifier: '0x1'");
}

#[test]
fn help_lists_the_options() {
    assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
}
