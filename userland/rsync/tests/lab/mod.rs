//! A folder for one test, and copies in it that end in time.
use std::{
    fs::{self, File, FileTimes},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

pub const RSYNC: &str = env!("CARGO_BIN_EXE_rsync");

pub struct Lab(pub PathBuf);
impl Lab {
    /// A folder with an empty `src` and `dst`.
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("rsync-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for folder in ["src", "dst"] {
            fs::create_dir(dir.join(folder)).unwrap();
        }
        Self(dir)
    }
    /// Write a file, and make its folders. It is as many years old as AGE says.
    pub fn write(&self, name: &str, data: &[u8], age: u64) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 - age * 31_536_000);
        File::options().write(true).open(&path).unwrap().set_times(FileTimes::new().set_modified(time)).unwrap();
    }
    /// What a file holds. No file is there: "-".
    pub fn read(&self, name: &str) -> String {
        let path = self.0.join(name);
        let data = if path.is_file() { fs::read(path).ok() } else { None };
        data.map_or_else(|| "-".to_owned(), |data| String::from_utf8_lossy(&data).into_owned())
    }
    pub fn exists(&self, name: &str) -> bool {
        self.0.join(name).symlink_metadata().is_ok()
    }
    pub fn mode(&self, name: &str, mode: u32) {
        fs::set_permissions(self.0.join(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    pub fn start(&self, args: &[&str]) -> Child {
        let mut command = Command::new(RSYNC);
        command.args(args).current_dir(&self.0).env("LC_ALL", "C").env_remove("RSYNC_RSH");
        let said = File::options().append(true).create(true).open(self.0.join("said")).unwrap();
        command.stdin(Stdio::null()).stdout(said.try_clone().unwrap()).stderr(said).spawn().unwrap()
    }
    /// The status of a copy, or -1 when a signal ended it.
    pub fn end(&self, mut child: Child, seconds: u64) -> i32 {
        let start = Instant::now();
        while start.elapsed().as_secs() < seconds {
            if let Some(status) = child.try_wait().unwrap() {
                return status.code().unwrap_or(-1);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("a copy does not end: {}", self.read("said"));
    }
    /// The status of a copy, and what it said.
    pub fn rsync(&self, args: &[&str]) -> (i32, String) {
        let _ = fs::remove_file(self.0.join("said"));
        let status = self.end(self.start(args), 20);
        (status, self.read("said"))
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = Command::new("chmod").args(["-R", "u+rwx"]).arg(&self.0).status();
        let _ = fs::remove_dir_all(&self.0);
    }
}
