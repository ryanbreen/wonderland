//! What becomes of a terminal, whichever way a client or its server ends. The tests of tmux and of screen have this in common.
use bu_sys::{signal, terminal::Winsize, Termios};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::{OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

/// What happens to a client, one after the other.
#[derive(Clone, Copy)]
pub enum Step {
    Keys(&'static [u8]),
    Client(i32),
    Server(i32),
    /// Another client of the same server.
    Other(&'static [&'static str]),
    /// Wait until the terminal is as it was before, or is not.
    Before(bool),
    /// Time for something that cannot be seen from outside.
    Wait(u64),
    /// From now on the terminal takes no output, until the last step is done.
    Full,
    /// Nobody takes the terminal after this.
    Last,
}
use Step::*;

pub struct Program {
    pub command: fn(&Path, &[&str]) -> Command,
    /// The process of the server for the sockets in this folder.
    pub server: fn(&Path) -> Option<i32>,
}

pub struct Scene {
    pub name: &'static str,
    /// What there is before, from another terminal or none.
    pub first: &'static [&'static str],
    pub words: &'static [&'static str],
    /// The terminal takes no output until the last step is done.
    pub slow: bool,
    pub steps: &'static [Step],
}

/// Ends that are the same whatever the client is there for.
pub const KILLED: [(&str, &[Step]); 4] = [
    ("TERM", &[Client(signal::SIGTERM)]),
    ("HUP", &[Client(signal::SIGHUP)]),
    ("kill -9 of the client", &[Client(signal::SIGKILL)]),
    ("kill -9 of the server", &[Server(signal::SIGKILL)]),
];

pub fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("e-{name}-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

pub fn wait_for(what: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if what() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// What a terminal got, and whether it takes more.
#[derive(Default)]
struct Output {
    bytes: Mutex<Vec<u8>>,
    waits: AtomicBool,
    last: Mutex<Option<usize>>,
}

impl Output {
    /// Each switch of a mode, as `?1049h` says it.
    fn switches(&self) -> Vec<(String, bool)> {
        let bytes = self.bytes.lock().unwrap();
        let text = String::from_utf8_lossy(&bytes);
        let mut all = Vec::new();
        for part in text.split("\x1b[?").skip(1) {
            let end = part
                .find(|c: char| !c.is_ascii_digit() && c != ';')
                .unwrap_or(part.len());
            if !part[end..].starts_with(['h', 'l']) {
                continue;
            }
            all.extend(
                part[..end]
                    .split(';')
                    .map(|mode| (mode.to_owned(), part[end..].starts_with('h'))),
            );
        }
        all
    }

    fn times_taken(&self) -> usize {
        self.switches()
            .iter()
            .filter(|(mode, on)| *on && mode == "1049")
            .count()
    }

    /// The modes that a shell would find on: the other screen, the mouse, the focus, and pastes in brackets.
    fn left_on(&self) -> Vec<&'static str> {
        let all = self.switches();
        [
            "1049", "1000", "1002", "1003", "1004", "1005", "1006", "2004",
        ]
        .into_iter()
        .filter(|mode| {
            all.iter()
                .rfind(|(own, _)| own == mode)
                .is_some_and(|(_, on)| *on)
        })
        .collect()
    }
}

fn modes(terminal: &File) -> Termios {
    bu_sys::terminal_attributes(terminal.as_fd()).unwrap()
}

/// Write until nothing more fits.
fn fill(terminal: &File) {
    let path = Path::new("/dev")
        .join(bu_sys::identity::session::terminal_name(terminal.as_raw_fd()).unwrap());
    let mut more = File::options()
        .write(true)
        .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32 | bu_sys::terminal::O_NOCTTY)
        .open(path)
        .unwrap();
    // Who read before may still take something.
    for _ in 0..3 {
        while more.write(&[b'x'; 512]).is_ok() {}
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn run(program: &Program, folder: &Path, words: &[&str]) {
    let status = (program.command)(folder, words)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{words:?}: {status}");
}

/// Play one scene, and say what is wrong at its end.
pub fn play(program: &Program, scene: &Scene) -> Result<(), String> {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let folder = folder(&format!("ends{}", COUNT.fetch_add(1, Ordering::Relaxed)));
    if !scene.first.is_empty() {
        run(program, &folder, scene.first);
    }
    // On macOS, making two at the same moment can fail.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let (master, slave) = {
        let _one = ONE.lock().unwrap();
        bu_sys::process::terminal_pair().unwrap()
    };
    let (mut master, slave) = (File::from(master), File::from(slave));
    bu_sys::terminal::set_window_size(
        master.as_fd(),
        &Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    let before = modes(&slave);
    let output = Arc::new(Output {
        waits: AtomicBool::new(scene.slow),
        ..Output::default()
    });
    let (mut from, own) = (master.try_clone().unwrap(), output.clone());
    std::thread::spawn(move || {
        let mut buffer = [0; 4096];
        loop {
            if own.waits.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            match from.read(&mut buffer) {
                Ok(count @ 1..) => own.bytes.lock().unwrap().extend(&buffer[..count]),
                _ => return,
            }
        }
    });
    if scene.slow {
        fill(&slave);
    }
    // A shell leads the session, as in life: some systems take the terminal from everyone when its leader ends.
    let client = (program.command)(&folder, scene.words);
    let mut child = Command::new("/bin/sh");
    child
        .args([
            "-c",
            "sh -c 'echo $$ > pid; exec \"$@\"' - \"$@\"; echo > end; exec sleep 100",
            "-",
        ])
        .arg(client.get_program())
        .args(client.get_args());
    for (name, value) in client.get_envs() {
        if let Some(value) = value {
            child.env(name, value);
        } else {
            child.env_remove(name);
        }
    }
    child
        .current_dir(&folder)
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap());
    bu_sys::launch::new_session(&mut child, true);
    let mut child = child.spawn().unwrap();
    let result = through(
        program,
        scene,
        &folder,
        &mut master,
        (&slave, before),
        &output,
    );
    output.waits.store(false, Ordering::SeqCst);
    let result = result.and_then(|()| {
        if !wait_for(|| folder.join("end").exists()) {
            return Err("the client is still there".to_owned());
        }
        let is_back = wait_for(|| modes(&slave) == before);
        // Whoever comes later must not change it again.
        std::thread::sleep(Duration::from_millis(50));
        if !is_back || modes(&slave) != before {
            return Err("the terminal is not as it was".to_owned());
        }
        if !wait_for(|| output.left_on().is_empty()) {
            return Err(format!("the terminal still has {:?}", output.left_on()));
        }
        if output
            .last
            .lock()
            .unwrap()
            .is_some_and(|count| count != output.times_taken())
        {
            return Err("the terminal was taken again".to_owned());
        }
        Ok(())
    });
    let left = client_of(&folder).filter(|_| !folder.join("end").exists());
    if let Some(client) = left {
        let _ = signal::kill(client, signal::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
    if let Some(server) = (program.server)(&folder) {
        let _ = signal::kill(server, signal::SIGKILL);
    }
    let _ = fs::remove_dir_all(&folder);
    result
}

fn client_of(folder: &Path) -> Option<i32> {
    fs::read_to_string(folder.join("pid"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn through(
    program: &Program,
    scene: &Scene,
    folder: &Path,
    master: &mut File,
    (slave, before): (&File, Termios),
    output: &Output,
) -> Result<(), String> {
    if !wait_for(|| modes(slave) != before) {
        return Err("the terminal was never taken".to_owned());
    }
    // The keys have to be bound, and the signals to be waited for.
    std::thread::sleep(Duration::from_millis(if scene.slow { 20 } else { 200 }));
    for (at, step) in scene.steps.iter().enumerate() {
        match *step {
            Keys(keys) => master.write_all(keys).unwrap(),
            Client(signal) => {
                signal::kill(client_of(folder).ok_or("there is no client")?, signal).unwrap()
            }
            Server(signal) => {
                let server = (program.server)(folder).ok_or("there is no server")?;
                signal::kill(server, signal).unwrap();
            }
            Other(words) => run(program, folder, words),
            Before(is_before) => {
                if !wait_for(|| (modes(slave) == before) == is_before) {
                    return Err(format!("nothing happened at step {at}"));
                }
            }
            Wait(time) => std::thread::sleep(Duration::from_millis(time)),
            Full => {
                output.waits.store(true, Ordering::SeqCst);
                fill(slave);
            }
            Last => *output.last.lock().unwrap() = Some(output.times_taken()),
        }
    }
    Ok(())
}

/// Play all scenes at the same time. The answer has the names of those that fail.
pub fn play_all(program: &'static Program, scenes: Vec<Scene>) {
    let threads: Vec<_> = scenes
        .into_iter()
        .map(|scene| {
            std::thread::spawn(move || {
                play(program, &scene)
                    .err()
                    .map(|why| format!("{}: {why}", scene.name))
            })
        })
        .collect();
    let wrong: Vec<String> = threads
        .into_iter()
        .filter_map(|thread| thread.join().unwrap())
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}
