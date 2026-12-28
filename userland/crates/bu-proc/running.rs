//! Programs that wait, under any name, for the tests of the commands that find a process by the
//! path of its program. They include this file.
use std::{
    fs,
    io::ErrorKind,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command},
};

pub struct Scratch(pub PathBuf);
impl Scratch {
    /// A folder with a copy of a program that waits, under the name `program`.
    pub fn new(program: &str) -> Self {
        let test = env!("CARGO_PKG_NAME");
        let name = format!("{test}-{program}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        fs::copy("/bin/sleep", path.join(program)).unwrap();
        Self(path)
    }
    /// Start the program at `path`, and tell it that its name is `name`.
    pub fn start(&self, path: &str, name: &str) -> Running {
        let mut command = Command::new(self.0.join(path));
        command.arg0(name).arg("60");
        loop {
            match command.spawn() {
                // What another test starts at the same time can still have the new file open.
                Err(e) if e.kind() == ErrorKind::ExecutableFileBusy => std::thread::yield_now(),
                child => return Running(child.unwrap()),
            }
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct Running(pub Child);
impl Running {
    pub fn id(&self) -> String {
        self.0.id().to_string()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
