//! A program that is asked for by its path is found by the file that runs, and a command of a
//! file that holds many, such as `bu`, by the name of its link too. Debian's pidof answers the
//! first test in the same way, but for its last line: of a link to a file that was replaced it
//! finds only what was started by the path of the link.
#![cfg(target_os = "linux")]
use std::{
    fs,
    os::unix::{fs::symlink, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command},
};

struct Scratch(PathBuf);
impl Scratch {
    /// A folder with a copy of a program that waits, under the name `program`.
    fn new(program: &str) -> Self {
        let path = std::env::temp_dir().join(format!("pidof-{program}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::copy("/bin/sleep", path.join(program)).unwrap();
        Self(path)
    }
    fn start(&self, path: &str, name: &str) -> Running {
        Running(Command::new(self.0.join(path)).arg0(name).arg("60").spawn().unwrap())
    }
    fn find(&self, path: &str) -> String {
        let program = env!("CARGO_BIN_EXE_pidof");
        let out = Command::new(program).arg(self.0.join(path)).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Running(Child);
impl Running {
    fn id(&self) -> String {
        self.0.id().to_string()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn replace(program: &Path) {
    let new = program.with_extension("new");
    fs::copy("/bin/sleep", &new).unwrap();
    fs::rename(new, program).unwrap();
}

#[test]
fn a_link_leads_to_the_file_that_runs() {
    let scratch = Scratch::new("nap");
    symlink("nap", scratch.0.join("doze")).unwrap();
    fs::copy("/bin/sleep", scratch.0.join("other")).unwrap();
    let running = scratch.start("doze", "anything");
    assert_eq!(scratch.find("doze"), running.id());
    assert_eq!(scratch.find("nap"), running.id());
    assert_eq!(scratch.find("other"), "");
    assert_eq!(scratch.find("missing"), "");
    replace(&scratch.0.join("nap"));
    assert_eq!(scratch.find("nap"), running.id());
    assert_eq!(scratch.find("doze"), running.id());
}

#[test]
fn commands_of_one_file_are_told_apart() {
    let scratch = Scratch::new("bu");
    for name in ["cron", "syslogd", "xz"] {
        symlink("bu", scratch.0.join(name)).unwrap();
    }
    let cron = scratch.start("cron", "cron");
    let syslogd = scratch.start("syslogd", "/usr/sbin/syslogd");
    for _ in 0..2 {
        assert_eq!(scratch.find("cron"), cron.id());
        assert_eq!(scratch.find("syslogd"), syslogd.id());
        assert_eq!(scratch.find("xz"), "");
        // An upgrade changes nothing of that.
        replace(&scratch.0.join("bu"));
    }
}
