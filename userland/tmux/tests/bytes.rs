//! No pane can end the server, whatever its program writes and a user does: the server answers after each step.
#[path = "../../crates/bu-mux/tests/wild/mod.rs"]
mod wild;

use bu_sys::{console::Access, terminal::Winsize};
use libvt::TermEmu;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::PermissionsExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use wild::{wild, Random};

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

/// The program of each pane: it leaves its terminal to the test, and tells its name.
const HOLD: &str = "stty raw -echo; tty >> ttys; exec sleep 1000";

const DOES: [&str; 26] = [
    "split-window -d 'HOLD'",
    "split-window -dh 'HOLD'",
    "new-window 'HOLD'",
    "select-window -n",
    "select-pane -t :.+",
    "resize-pane -Z",
    "resize-pane -y 1",
    "resize-pane -x 1",
    "resize-pane -U 9",
    "select-layout tiled",
    "select-layout even-vertical",
    "swap-pane -D",
    "resize-window -x 1 -y 1",
    "resize-window -x 90 -y 30",
    "set-option -w window-size latest",
    "clear-history",
    "clear-history -H",
    "display-popup -c CLIENT -E -w 9 -h 3 'HOLD'",
    "display-popup -c CLIENT -E -B -w 1 -h 1 'HOLD'",
    "display-popup -c CLIENT -C",
    "refresh-client -t CLIENT",
    "capture-pane -epJ -S -",
    "respawn-pane -k 'HOLD'",
    "join-pane -s :.1 -t :.0",
    "break-pane -d",
    "set-option -g history-limit 50",
];
const COPIES: [&str; 26] = [
    "history-top",
    "history-bottom",
    "page-up",
    "page-down",
    "halfpage-up",
    "scroll-down",
    "scroll-up",
    "cursor-up",
    "cursor-down",
    "cursor-left",
    "cursor-right",
    "begin-selection",
    "rectangle-toggle",
    "other-end",
    "copy-selection",
    "copy-line",
    "select-word",
    "select-line",
    "next-word",
    "previous-word",
    "end-of-line",
    "top-line",
    "next-paragraph",
    "search-backward x",
    "search-forward a",
    "refresh-from-pane",
];

fn play(seed: u64) {
    let folder = std::env::temp_dir().join(format!("w-{seed}-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    // One client gives commands, and hears what they print. The other one is a terminal that has sixels.
    let mut control = tmux(
        &folder,
        &["-C", "new-session", "-s", "a", "-x", "80", "-y", "24", HOLD],
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    let (mut commands, answers) = (
        control.stdin.take().unwrap(),
        BufReader::new(control.stdout.take().unwrap()),
    );
    let (told, hears) = mpsc::channel();
    std::thread::spawn(move || {
        for line in answers.split(b'\n').map_while(Result::ok) {
            if let Some(step) = line.strip_prefix(b"step ") {
                let _ = told.send(String::from_utf8_lossy(step).parse().unwrap_or(0));
            }
        }
    });
    let (master, slave) = bu_sys::process::terminal_pair().unwrap();
    let (master, slave) = (File::from(master), File::from(slave));
    let name = format!(
        "/dev/{}",
        bu_sys::identity::session::terminal_name(slave.as_raw_fd())
            .unwrap()
            .to_string_lossy()
    );
    let vt = Arc::new(Mutex::new(TermEmu::new_pane(80, 24)));
    let resize = |(w, h): (usize, usize), (x, y): (usize, usize)| {
        vt.lock().unwrap().resize(w, h);
        let size = Winsize {
            ws_row: h as u16,
            ws_col: w as u16,
            ws_xpixel: (w * x) as u16,
            ws_ypixel: (h * y) as u16,
        };
        bu_sys::terminal::set_window_size(master.as_fd(), &size).unwrap();
    };
    resize((80, 24), (10, 20));
    let mut client = tmux(&folder, &["attach-session"]);
    client
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave);
    bu_sys::launch::new_session(&mut client, true);
    let (mut from, own) = (master.try_clone().unwrap(), vt.clone());
    let pictures = Arc::new(AtomicUsize::new(0));
    let seen = pictures.clone();
    std::thread::spawn(move || {
        let mut buffer = [0; 65536];
        while let Ok(count @ 1..) = from.read(&mut buffer) {
            let mut vt = own.lock().unwrap();
            vt.feed(&buffer[..count]);
            seen.fetch_add(usize::from(!vt.strips().is_empty()), Ordering::Relaxed);
            let replies: Vec<u8> = vt.replies.drain(..).collect();
            drop(vt);
            let _ = from.write_all(&replies);
        }
    });
    let mut client = client.spawn().unwrap();
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let (start, mut steps) = (Instant::now(), Vec::new());
    let (mut step, mut popups) = (0_usize, Vec::<Child>::new());
    let count = loop {
        step += 1;
        let mut lines = Vec::new();
        for _ in 0..random.below(4) {
            let line = match random.below(9) {
                0..4 => DOES[random.below(DOES.len())]
                    .replace("HOLD", HOLD)
                    .replace("CLIENT", &name),
                4 => "copy-mode".to_owned(),
                5..8 => format!(
                    "send-keys -X -N {} {}",
                    1 + random.below(30),
                    COPIES[random.below(COPIES.len())]
                ),
                _ => "send-keys -X cancel".to_owned(),
            };
            // A popup keeps the client that asks for it waiting until it ends.
            match line.strip_prefix("display-popup ") {
                Some(words) => {
                    popups.retain_mut(|popup| !matches!(popup.try_wait(), Ok(Some(_))));
                    let mut asks = tmux(&folder, &["source-file", "-"]);
                    let mut asks = asks
                        .stdin(Stdio::piped())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .unwrap();
                    let _ = writeln!(asks.stdin.take().unwrap(), "display-popup {words}");
                    popups.push(asks);
                    steps.push(line);
                }
                None => lines.push(line),
            }
        }
        if random.below(8) == 0 {
            let side = |random: &mut Random, usual: usize| {
                if random.below(3) == 0 {
                    1 + random.below(3)
                } else {
                    1 + random.below(usual)
                }
            };
            let size = (side(&mut random, 120), side(&mut random, 50));
            steps.push(format!("the client has {size:?}"));
            resize(size, (random.below(30), random.below(50)));
        }
        let ttys = fs::read_to_string(folder.join("ttys")).unwrap_or_default();
        // The last ones are those that are probably still there.
        let ttys: Vec<&str> = ttys.lines().rev().take(4).collect();
        if !ttys.is_empty() {
            let (tty, bytes) = (ttys[random.below(ttys.len())], wild(&mut random));
            steps.push(format!(
                "to {tty}: {:?}",
                String::from_utf8_lossy(&bytes[..bytes.len().min(300)])
            ));
            // A terminal whose pane is gone would keep us waiting forever on macOS.
            let opened =
                bu_sys::console::open(Path::new(tty), Access::Write, cfg!(target_os = "macos"));
            if let Ok(mut tty) = opened {
                let _ = tty.write_all(&bytes);
            }
        }
        // Too many panes have no room.
        if step % 40 == 0 {
            lines.extend([format!("new-window '{HOLD}'"), "kill-window -a".to_owned()]);
        }
        steps.push(format!("{lines:?}"));
        lines.push(format!("display-message -p 'step {step}'"));
        let _ = commands.write_all((lines.join("\n") + "\n").as_bytes());
        loop {
            match hears.recv_timeout(Duration::from_secs(60)) {
                Ok(heard) if heard == step => break,
                Ok(_) => {}
                Err(error) => panic!(
                    "seed {seed}, step {step}: {error}, after {:#?}",
                    &steps[steps.len().saturating_sub(8)..]
                ),
            }
        }
        if start.elapsed() > wild::time() {
            break step;
        }
    };
    let _ = commands.write_all(b"kill-server\n");
    let _ = (control.wait(), client.wait());
    let waiting = popups.len();
    for mut popup in popups {
        let _ = popup.wait();
    }
    let _ = fs::remove_dir_all(&folder);
    println!(
        "seed {seed}: {count} steps, {waiting} popups left, {} reads with pictures",
        pictures.load(Ordering::Relaxed)
    );
}

#[test]
fn the_server_answers_whatever_comes() {
    let threads: Vec<_> = (0..3)
        .map(|thread| std::thread::spawn(move || play(wild::seed() + thread)))
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}
