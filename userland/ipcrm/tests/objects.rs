//! Removing objects by identifier, key, and name.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use bu_sys::{
    posix_ipc::{self, Named},
    sysinfo::{ipc_create, ipc_find, Ipc},
};
use std::process::Command;

fn ipcrm(args: &[&str]) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ipcrm")).args(args).output().unwrap();
    (String::from_utf8(output.stdout).unwrap(), String::from_utf8(output.stderr).unwrap())
}

#[test]
fn an_object_goes_by_its_key_or_its_identifier() {
    let key = i64::from(std::process::id()) + 0x1000_0000;
    let named = ipc_create(Ipc::Memory, key, 10, 0o600).unwrap();
    let other = ipc_create(Ipc::Queue, 0, 0, 0o600).unwrap();
    // What comes before -v is removed without a word.
    let (out, err) = ipcrm(&["-q", &other.to_string(), "-v", "-M", &format!("{key:#x}")]);
    assert_eq!((out, err), (format!("removing shared memory segment id `{named}'\n"), String::new()));
    assert!(ipc_find(Ipc::Memory, key).is_err());
    let (_, err) = ipcrm(&["msg", &other.to_string()]);
    assert_eq!(err, format!("ipcrm: invalid id ({other})\n"));
}

#[test]
fn a_name_cannot_move_the_cursor() {
    let (_, err) = ipcrm(&["--posix-shmem", "a\x1b[2K\nname"]);
    assert_eq!(err, "ipcrm: name `a\\x1b[2K\\x0aname' not found\n");
}

#[test]
fn an_object_goes_by_its_name() {
    let name = format!("ipcrm-named-{}", std::process::id());
    let mut args = vec!["-v"];
    let mut expected = String::new();
    let mut kinds = vec![(Named::Memory, "--posix-shmem", "shared memory", name.clone())];
    kinds.push((Named::Semaphore, "--posix-semaphore", "semaphore", name.clone()));
    if cfg!(target_os = "linux") {
        kinds.push((Named::Queue, "--posix-mqueue", "message queue", format!("/{name}")));
    }
    for (kind, option, what, name) in &kinds {
        posix_ipc::create(*kind, name.as_bytes(), 1, 0o600).unwrap();
        args.extend([*option, name]);
        expected += &format!("removing POSIX {what} `{name}'\n");
    }
    assert_eq!(ipcrm(&args), (expected, String::new()));
    for (kind, _, _, name) in &kinds {
        assert!(posix_ipc::remove(*kind, name.as_bytes()).is_err());
    }
}
