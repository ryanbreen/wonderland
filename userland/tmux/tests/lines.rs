//! A client in control mode that does random things reads every line it gets: each block closes once, no news stands in one, and
//! every command has its answer, also when the client reads slowly.
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % limit
    }
}

fn tmux(folder: &Path, words: &[&str]) -> Command {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tmux"));
    child
        .arg("-S")
        .arg(folder.join("s"))
        .args(["-f", "/dev/null"])
        .args(words);
    child
        .env_remove("TMUX")
        .env("HOME", folder)
        .env("SHELL", "/bin/sh")
        .env("TERM", "xterm-256color")
        .env("LC_ALL", "C.UTF-8")
        .current_dir(folder);
    child
}

fn run(folder: &Path, words: &[&str]) {
    let _ = tmux(folder, words)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
}

const NEWS: [&str; 21] = [
    "%client-detached",
    "%client-session-changed",
    "%config-error",
    "%extended-output",
    "%layout-change",
    "%output",
    "%pane-mode-changed",
    "%paste-buffer-changed",
    "%paste-buffer-deleted",
    "%session-changed",
    "%session-renamed",
    "%session-window-changed",
    "%sessions-changed",
    "%subscription-changed",
    "%unlinked-window-add",
    "%unlinked-window-close",
    "%unlinked-window-renamed",
    "%window-add",
    "%window-close",
    "%window-pane-changed",
    "%window-renamed",
];
/// What programs and files tell comes after the block of the command that waited for them.
const LATER: [&str; 5] = [
    "told",
    "later",
    "'exit 3' returned 3",
    "/missing: No such file or directory",
    "-: Bad file descriptor",
];
/// These say what a command does, and stand in its block, as the original's do.
const WITHIN: [&str; 3] = ["%continue", "%message", "%pause"];
/// Text in a pane that looks like more than it is.
const FALSE: [&str; 4] = ["%exit", "%end 1 1 1", "%window-add @99", "%error 1 1 1"];

const LINES: [&str; 34] = [
    "new-window -d",
    "new-window -d cat",
    "split-window -d",
    "split-window -dh -t '{end}' cat",
    "select-window -n",
    "rename-window another",
    "list-windows",
    "if-shell -F '#{e|>:#{session_windows},3}' 'kill-window -t \"{end}\"'",
    "run-shell 'echo told'",
    "run-shell -b 'echo later'",
    "run-shell 'exit 3'",
    "if-shell true 'list-sessions' 'list-clients'",
    "if-shell -b false 'x' 'display-message -p other'",
    "no-such-command",
    "display-message \"unfinished",
    "list-panes ; list-windows ; list-sessions",
    "list-panes ; kill-session -t nobody ; list-sessions",
    "capture-pane -p -t %0",
    "show-buffer -b false",
    "set-buffer -b one text",
    "delete-buffer -b one",
    "refresh-client -A '%1:pause'",
    "refresh-client -A '%1:continue'",
    "refresh-client -A '%1:off'",
    "refresh-client -A '%1:on'",
    "refresh-client -f pause-after=1",
    "refresh-client -f '!pause-after'",
    "refresh-client -C 90x30",
    "refresh-client -B 'name:%*:#{pane_width}'",
    "resize-pane -t %1 -x 20",
    "send-keys -t %0 text Enter",
    "display-message to-the-client",
    "load-buffer -b two missing",
    "source-file -",
];

/// What the client has understood so far.
#[derive(Default)]
struct Reader {
    open: Option<String>,
    over: bool,
    last: u64,
    wanted: VecDeque<String>,
}

impl Reader {
    fn line(&mut self, line: &str) -> Result<(), String> {
        let word = line.split(' ').next().unwrap_or_default();
        if self.over {
            return Err("something after the end".to_owned());
        }
        if let Some(block) = &self.open {
            if line.strip_prefix("%end ").or(line.strip_prefix("%error ")) == Some(block) {
                self.open = None;
                return Ok(());
            }
            if FALSE.contains(&line) {
                return Ok(());
            }
            if NEWS.contains(&word) || word == "%begin" || word == "%end" || word == "%error" {
                return Err("this stands in a block".to_owned());
            }
            // The answers come in the order of the commands.
            if let Some(number) = line.strip_prefix("answer-") {
                let wanted = self.wanted.pop_front();
                if wanted.as_deref() != Some(number) {
                    return Err(format!("the answer of {wanted:?} is missing"));
                }
            }
            return Ok(());
        }
        match word {
            "%begin" => {
                let block = &line["%begin ".len()..];
                let number: u64 = block
                    .split(' ')
                    .nth(1)
                    .and_then(|number| number.parse().ok())
                    .ok_or("no number")?;
                if number <= self.last {
                    return Err("the numbers do not grow".to_owned());
                }
                self.last = number;
                self.open = Some(block.to_owned());
            }
            "%exit" => self.over = true,
            _ if NEWS.contains(&word)
                || WITHIN.contains(&word)
                || LATER.iter().any(|end| line.ends_with(end)) => {}
            _ => return Err("this stands in no block".to_owned()),
        }
        Ok(())
    }
}

/// How long the client waits before it reads on, and how much it reads then.
struct Slow<R>(R, Arc<AtomicU64>);

impl<R: Read> Read for Slow<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let wait = self.1.load(Ordering::Relaxed);
        if wait == 0 {
            return self.0.read(buffer);
        }
        std::thread::sleep(Duration::from_millis(wait));
        let most = buffer.len().min(700);
        self.0.read(&mut buffer[..most])
    }
}

fn play(seed: u64, steps: usize) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        % 1_000_000_000;
    let folder = std::env::temp_dir().join(format!("l-{seed}-{}-{now}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    let text = FALSE.join("\n") + "\n";
    fs::write(folder.join("false"), &text).unwrap();
    run(
        &folder,
        &[
            "new-session",
            "-d",
            "-s",
            "a",
            "cat false; exec cat",
            ";",
            "split-window",
            "-d",
            "i=0; while :; do i=$((i+1)); echo \"line $i of many\"; done",
        ],
    );
    run(&folder, &["load-buffer", "-b", "false", "false"]);
    let mut child = tmux(&folder, &["-C", "attach-session", "-t", "a"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    let wait = Arc::new(AtomicU64::new(0));
    let from = BufReader::new(Slow(child.stdout.take().unwrap(), wait.clone()));
    let (tell, hear) = mpsc::channel::<String>();
    let (done, is_done) = mpsc::channel();
    let reads = std::thread::spawn(move || {
        let mut reader = Reader::default();
        let mut before = VecDeque::new();
        for line in from.split(b'\n') {
            let line = String::from_utf8_lossy(&line.unwrap()).into_owned();
            reader.wanted.extend(hear.try_iter());
            let result = reader.line(&line);
            if line == "answer-last" {
                let _ = done.send(());
            }
            before.push_back(line);
            if before.len() > 12 {
                before.pop_front();
            }
            result.map_err(|why| format!("{why}: {before:#?}"))?;
        }
        if reader.over && reader.open.is_none() && reader.wanted.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "it ended too early, without {:?}: {before:#?}",
                reader.wanted
            ))
        }
    });
    let mut random = Random(seed);
    let mut say = |line: &str| to.write_all(format!("{line}\n").as_bytes());
    for step in 0..steps {
        if random.below(12) == 0 {
            wait.store([0, 0, 1, 4][random.below(4)], Ordering::Relaxed);
        }
        let line = LINES[random.below(LINES.len())];
        // Someone else does something at the same time.
        if random.below(10) == 0 {
            run(
                &folder,
                &[
                    ["new-window", "-d", "-t", "a:"],
                    ["rename-session", "-t", "a:", "a"],
                    ["select-pane", "-t", "a:.+", "-Z"],
                ][random.below(3)],
            );
        }
        if say(line).is_err() {
            break;
        }
        if random.below(3) == 0 {
            let _ = tell.send(step.to_string());
            if say(&format!("display-message -p answer-{step}")).is_err() {
                break;
            }
        }
    }
    wait.store(0, Ordering::Relaxed);
    let _ = tell.send("last".to_owned());
    let _ = match seed % 3 {
        0 => say("display-message -p answer-last ; detach-client"),
        // The answer of what stands behind it still comes.
        1 => say("detach-client ; display-message -p answer-last"),
        // An empty line ends the client at once, whatever else it wanted.
        _ => {
            let _ = say("display-message -p answer-last");
            let _ = is_done.recv_timeout(Duration::from_secs(100));
            say("")
        }
    };
    let result = reads.join().unwrap();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().unwrap();
    run(&folder, &["kill-server"]);
    let _ = fs::remove_dir_all(&folder);
    if let Err(why) = result {
        panic!("seed {seed}: {why}");
    }
    // Commands have failed, which the original's client tells only if nobody detached it.
    assert_eq!(status.code(), Some(i32::from(seed % 3 == 2)), "seed {seed}");
}

#[test]
fn a_random_client_understands_every_line() {
    let steps = std::env::var("STEPS")
        .ok()
        .and_then(|steps| steps.parse().ok())
        .unwrap_or(300);
    let seeds = std::env::var("SEED")
        .ok()
        .and_then(|seed| seed.parse().ok())
        .map_or(1..4, |seed| seed..seed + 1);
    let threads: Vec<_> = seeds
        .map(|seed| std::thread::spawn(move || play(seed, steps)))
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}
