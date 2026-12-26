//! The end of an argument is hidden from whoever lists the processes, and only while the process
//! has one thread. So this has no test harness, which would start a second one.
#[cfg(not(target_os = "breenix"))]
fn main() {
    use std::{env, os::unix::ffi::OsStrExt, process::Command};
    let last = env::args_os().last().unwrap();
    if last.as_bytes() != b"--secret" {
        let child = Command::new(env::current_exe().unwrap())
            .args(["open", "--", "--secret"])
            .status()
            .unwrap();
        assert!(child.success());
        return;
    }
    // The child is this program again. It hides the secret and lists itself.
    bu_sys::conceal(1, b"secret");
    bu_sys::conceal(2, b"another end");
    // The strings are left alone while there is a second thread, which could read them.
    #[cfg(not(target_os = "freebsd"))]
    {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let other = std::thread::spawn(move || wait.recv());
        bu_sys::conceal(3, b"open");
        drop(go);
        assert!(other.join().unwrap().is_err());
    }
    #[cfg(target_os = "linux")]
    let own = {
        let list = std::fs::read("/proc/self/cmdline").unwrap();
        let list = list.strip_suffix(b"\0").unwrap_or(&list);
        list.split(|&b| b == 0).collect::<Vec<_>>().join(&b' ')
    };
    #[cfg(not(target_os = "linux"))]
    let own = bu_sys::procinfo::arguments(std::process::id())
        .unwrap()
        .join(&b' ');
    assert!(
        own.ends_with(b" open -- --******"),
        "{}",
        String::from_utf8_lossy(&own)
    );
    assert_eq!(env::args_os().count(), 4);
}

#[cfg(target_os = "breenix")]
fn main() {}
