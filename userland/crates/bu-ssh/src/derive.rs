//! The key for a file in the format of OpenSSH, made from its passphrase. The function that makes
//! it is bcrypt_pbkdf, which no specification describes. It is in a program of its own, a port of
//! the original, that this one knows only by its manual page. The passphrase, the salt, and the key
//! go through pipes, and nowhere else.
use super::wire::Put;
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const NAME: &str = "bcrypt-pbkdf";
const HOME: &str = "https://github.com/ryanbreen/bcrypt-pbkdf";
/// The most rounds that a file can ask for. ssh-keygen asks for 16, and these take a minute or so.
pub const MOST: u32 = 10_000;

/// What the function gets beside the passphrase: the salt, the number of rounds, and how many
/// bytes to make.
pub type Wants<'a> = (&'a [u8], u32, usize);

/// Whether nobody but root and the user can put something else in the place of a file.
fn safe(path: &Path) -> bool {
    path.ancestors().enumerate().all(|(up, path)| {
        let Ok(status) = fs::metadata(path) else {
            return false;
        };
        let own = [0, bu_sys::user_ids().0].contains(&status.uid());
        // In a folder such as /tmp, others can add files, but not take away this one's folder.
        own && (bu_sys::tight(path, &status) || up > 1 && status.mode() & 0o1000 != 0)
    })
}
/// The program, by the folders of PATH.
fn program(path: &[PathBuf]) -> Result<PathBuf, String> {
    let mut open = None;
    // An empty name is the current folder, where a stranger's files can be.
    for folder in path.iter().filter(|folder| folder.is_absolute()) {
        let file = folder.join(NAME);
        let there = file.metadata();
        if !there.is_ok_and(|there| there.is_file() && there.mode() & 0o111 != 0) {
            continue;
        }
        // It can be a link to a file elsewhere.
        let folder = fs::canonicalize(folder).map(|own| own.join(NAME));
        if let (Ok(link), Ok(whole)) = (folder, fs::canonicalize(&file)) {
            if safe(&link) && safe(&whole) {
                // By this path, no link that others can change leads elsewhere later.
                return Ok(whole);
            }
        }
        open.get_or_insert(file);
    }
    Err(match open {
        Some(file) => format!(
            "its passphrase needs the program {NAME}, and others can change {}",
            file.display()
        ),
        None => format!(
            "its passphrase needs the program {NAME}, which is not in your PATH: get it from {HOME}"
        ),
    })
}

/// What makes the key of a file from its passphrase.
pub struct Maker {
    program: PathBuf,
}
impl Maker {
    /// Find the program before anyone types a passphrase for it. The error says what is missing.
    pub fn new((_, rounds, _): Wants) -> Result<Self, String> {
        if rounds > MOST {
            return Err(format!(
                "its passphrase needs {rounds} rounds, and no more than {MOST} are supported"
            ));
        }
        let path = env::var_os("PATH").unwrap_or_default();
        let path: Vec<_> = env::split_paths(&path).collect();
        let program = program(&path)?;
        Ok(Self { program })
    }
    pub fn make(&self, (salt, rounds, size): Wants, password: &[u8]) -> Result<Vec<u8>, String> {
        // Without room, the passphrase would stay where the request was before.
        let mut request = Vec::with_capacity(16 + password.len() + salt.len());
        for number in [
            rounds,
            size as u32,
            password.len() as u32,
            salt.len() as u32,
        ] {
            request.number(number);
        }
        request.extend(password);
        request.extend(salt);
        let mut made = vec![0; size + 1];
        let done = run(&self.program, &request, &mut made);
        bu_sys::wipe(&mut request);
        let done = done.unwrap_or_else(|error| Err(bu_diag::file_error(&error).to_string()));
        match done {
            Ok(got) if got == size => {
                made.truncate(size);
                Ok(made)
            }
            done => {
                bu_sys::wipe(&mut made);
                let why = done.err().unwrap_or("its answer has a wrong length".into());
                Err(format!("{}: {why}", self.program.display()))
            }
        }
    }
}
/// Give the program its request, and take what it says. The answer is how much that is, or why it
/// does not count.
fn run(program: &Path, request: &[u8], made: &mut [u8]) -> io::Result<Result<usize, String>> {
    let mut command = Command::new(program);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = command.stderr(Stdio::piped()).spawn()?;
    // The end of its input is the end of the request. One that does not read all of it says why.
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(request);
    }
    let mut got = 0;
    let mut heard = Ok(());
    if let Some(mut output) = child.stdout.take() {
        while got < made.len() {
            match output.read(&mut made[got..]) {
                Ok(0) => break,
                Ok(size) => got += size,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    heard = Err(error);
                    break;
                }
            }
        }
    }
    let mut said = Vec::new();
    if let Some(errors) = child.stderr.take() {
        let _ = errors.take(512).read_to_end(&mut said);
    }
    let status = child.wait()?;
    heard?;
    if status.success() {
        return Ok(Ok(got));
    }
    let said = super::config::shown(said.trim_ascii());
    Ok(Err(match said.is_empty() {
        true => status.to_string(),
        false => said,
    }))
}

#[test]
fn only_a_program_that_nobody_else_can_change() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    let base = env::temp_dir().join(format!("ssh-derive-{}", std::process::id()));
    let base = {
        fs::create_dir_all(&base).unwrap();
        fs::canonicalize(&base).unwrap()
    };
    let [good, open, linked] = ["good", "open", "linked"].map(|name| base.join(name));
    for folder in [&good, &open, &linked] {
        fs::create_dir_all(folder).unwrap();
        mode(folder, 0o755).unwrap();
    }
    for folder in [&good, &open] {
        fs::write(folder.join(NAME), "#!/bin/sh\n").unwrap();
        mode(&folder.join(NAME), 0o755).unwrap();
    }
    mode(&open, 0o777).unwrap();
    std::os::unix::fs::symlink(open.join(NAME), linked.join(NAME)).unwrap();
    let find =
        |path: &[&PathBuf]| program(&path.iter().map(|one| (*one).clone()).collect::<Vec<_>>());
    let own = Ok(good.join(NAME));
    assert_eq!(find(&[&good]), own);
    assert_eq!(find(&[&open, &linked, &good]), own);
    let by_link = base.join("link");
    std::os::unix::fs::symlink(&good, &by_link).unwrap();
    assert_eq!(find(&[&by_link]), own);
    let refused = |path: &[&PathBuf]| find(path).unwrap_err();
    assert!(refused(&[&open]).contains("others can change"));
    assert!(refused(&[&linked]).contains("others can change"));
    assert!(refused(&[&PathBuf::new(), &PathBuf::from("."), &base]).contains(HOME));
    mode(&good.join(NAME), 0o644).unwrap();
    assert!(refused(&[&good]).contains(HOME));
    fs::remove_dir_all(&base).unwrap();
}
