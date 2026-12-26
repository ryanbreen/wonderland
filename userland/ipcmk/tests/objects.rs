//! What ipcmk makes, which other programs have to find.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use bu_sys::{
    posix_ipc::{self, Named},
    sysinfo::{ipc_ctl, ipc_find, Ipc, Query},
};
use std::process::Command;

fn ipcmk(args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_ipcmk")).args(args).output().unwrap();
    String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
}

/// A name that no other run has. macOS allows 30 bytes.
fn name(test: &str) -> String {
    format!("ipcmk-{test}-{}", std::process::id())
}

#[test]
fn a_named_object_is_found_again() {
    let name = name("named");
    let memory = format!("POSIX shared memory name: {name}\n");
    let semaphore = format!("POSIX semaphore name: {name}\n");
    assert_eq!(ipcmk(&["-m", "10", "-s", "-n", &name]), memory.clone() + &semaphore);
    // One that exists is kept, and the memory gets the new size.
    assert_eq!(ipcmk(&["-s", "-n", &name]), semaphore);
    #[cfg(target_os = "linux")]
    {
        assert_eq!(ipcmk(&["-m", "4K", "-n", &name]), memory);
        assert_eq!(std::fs::metadata(format!("/dev/shm/{name}")).unwrap().len(), 4096);
        // The file that sem_open(3) makes in Debian 13, and opens.
        let mut content = [0; 32];
        content[8] = 0x80;
        assert_eq!(std::fs::read(format!("/dev/shm/sem.{name}")).unwrap(), content);
    }
    for kind in [Named::Memory, Named::Semaphore] {
        posix_ipc::remove(kind, name.as_bytes()).unwrap();
        assert_eq!(posix_ipc::remove(kind, name.as_bytes()).unwrap_err().kind(), std::io::ErrorKind::NotFound);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_name_is_one_word() {
    for bad in ["", "/", "a/b", ".."] {
        let refused = "ipcmk: create POSIX shared memory failed: Invalid argument\n";
        assert_eq!(ipcmk(&["-m", "1", "-n", bad]), refused, "{bad:?}");
    }
    // Only a queue needs its slash.
    let refused = "ipcmk: create POSIX message queue failed: Invalid argument\n";
    assert_eq!(ipcmk(&["-q", "-n", &name("queue")]), refused);
}

/// ipcrm -M and programs that share an object need its key.
#[test]
fn a_segment_has_a_key() {
    let made = ipcmk(&["-M", "10"]);
    let id: i32 = made.strip_prefix("Shared memory id: ").unwrap().trim_end().parse().unwrap();
    #[cfg(target_os = "linux")]
    {
        let (_, record) = ipc_ctl(Ipc::Memory, id, Query::ById).unwrap();
        let key = bu_sys::sysinfo::ipc_key(&record) as i32;
        assert_eq!(ipc_find(Ipc::Memory, key.into()).unwrap(), id);
    }
    #[cfg(target_os = "macos")]
    let _ = ipc_find;
    ipc_ctl(Ipc::Memory, id, Query::Remove).unwrap();
}
