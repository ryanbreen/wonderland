//! A folder for the keys of a test, and the program in it.
#![allow(dead_code)]
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Stdio},
};

pub struct Home(pub PathBuf);
impl Home {
    pub fn new(name: &str) -> Self {
        let own = std::env::temp_dir().join(format!("gpg-{name}-{}", std::process::id()));
        fs::create_dir(&own).unwrap();
        Self(own.canonicalize().unwrap())
    }
    /// The status, what it wrote, and what it said.
    pub fn run(&self, args: &str, input: &[u8]) -> (i32, String, String) {
        let (code, out, err) = self.raw(args, input);
        (code, String::from_utf8(out).unwrap(), err)
    }
    /// The same for what is no text. The words of the arguments stand between spaces.
    pub fn raw(&self, args: &str, input: &[u8]) -> (i32, Vec<u8>, String) {
        let mut own = Command::new(env!("CARGO_BIN_EXE_gpg"));
        own.args(args.split_ascii_whitespace()).current_dir(&self.0);
        own.env("HOME", &self.0)
            .env_remove("GNUPGHOME")
            .env("LC_ALL", "C");
        own.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut own = own.spawn().unwrap();
        let mut stdin = own.stdin.take().unwrap();
        let own = std::thread::scope(|scope| {
            // Who asks for nothing may be gone already.
            scope.spawn(move || stdin.write_all(input));
            own.wait_with_output().unwrap()
        });
        (
            own.status.code().unwrap(),
            own.stdout,
            // A name in a message can be anything.
            String::from_utf8_lossy(&own.stderr).into_owned(),
        )
    }
    pub fn good(&self, args: &str, input: &[u8]) -> String {
        let (code, out, err) = self.run(args, input);
        assert_eq!(code, 0, "{args}: {err}");
        out
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(".gnupg").join(name)
    }
    pub fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.path(name)).unwrap()
    }
    pub fn mode(&self, name: &str) -> u32 {
        fs::metadata(self.0.join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
