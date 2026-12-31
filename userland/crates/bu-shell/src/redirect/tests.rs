//! After a command with redirections, every descriptor is what it was before.
use super::*;
use crate::{input::Input, read_commands, script::Script, Program};
use bu_sys::launch::inherit;
use std::{os::unix::fs::MetadataExt, process::Command};

static BASH: Program = Program {
    name: "bash",
    version: "",
    help: "",
    bash: true,
    dash: false,
    loadables: &[],
};
static PSH: Program = Program {
    name: "psh",
    bash: false,
    dash: false,
    ..BASH
};

/// The scripts use the numbers from 0 to this one.
const LAST: i32 = 20;
/// Copies of the standard streams are from this one up, and the looks end before it.
const COPIES: i32 = 100;

/// Numbers that look random, and are the same in every run.
struct Numbers(u64);
impl Numbers {
    fn below(&mut self, end: i32) -> i32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 33) as i32 % end
    }
}

/// The file of a descriptor, how it is open, and whether exec closes it. None if it is closed.
type Found = Option<(u64, u64, (bool, bool), bool)>;

fn look() -> Vec<Found> {
    let one = |fd| {
        let (_, closes) = sys::flags(fd).ok()?;
        let how = sys::access(fd).unwrap();
        let file = File::from(sys::duplicate_number(fd).unwrap());
        let file = file.metadata().unwrap();
        Some((file.dev(), file.ino(), how, closes))
    };
    (0..COPIES).map(one).collect()
}

/// A list of redirections, and the numbers that it changes.
fn list(numbers: &mut Numbers, bash: bool) -> (String, Vec<i32>) {
    let mut text = String::new();
    let mut changed = Vec::new();
    for _ in 0..=numbers.below(6) {
        let [to, from] = [(); 2].map(|()| numbers.below(LAST + 1));
        changed.push(to);
        text += &match numbers.below(if bash { 10 } else { 8 }) {
            0 | 1 => format!(" {to}>&-"),
            2 => format!(" {to}<&-"),
            3 => format!(" {to}>new"),
            4 => format!(" {to}<f{from}"),
            5 => format!(" {to}<>f{from}"),
            6 => format!(" {to}>&{from}"),
            7 => format!(" {to}<&{from}"),
            8 => format!(" {to}<<<text"),
            _ => {
                changed.push(from);
                format!(" {to}>&{from}-")
            }
        };
    }
    (text, changed)
}

/// Give the numbers files of their own, or close them.
fn set_up(numbers: &mut Numbers) {
    for fd in 0..3 {
        sys::replace(COPIES + fd, fd).unwrap();
    }
    for fd in 3..=LAST {
        sys::close(fd);
        let kind = numbers.below(4);
        if kind == 0 {
            continue;
        }
        let name = CString::new(format!("f{fd}")).unwrap();
        let file = sys::open(&name, sys::O_RDWR | sys::O_CREAT).unwrap();
        let from = file.into_raw_fd();
        sys::replace(from, fd).unwrap();
        if from != fd {
            sys::close(from);
        }
        inherit(fd, kind == 1).unwrap();
    }
}

/// The part that runs in a process of its own, as it changes the descriptors.
fn run_lists() {
    for fd in 0..3 {
        assert_eq!(sys::duplicate(fd, COPIES).unwrap(), COPIES + fd);
    }
    for program in [&BASH, &PSH] {
        let mut numbers = Numbers(0x5eed_1234_5678_9abc);
        for round in 0..5000 {
            set_up(&mut numbers);
            let mut shell = Shell::new(program, program.name.into(), Vec::new());
            // The shell has a script open too, at a number that these use.
            let mut own = Script::open(b"f3").unwrap();
            sys::close(own.fd);
            own.fd = sys::duplicate(0, sys::FIRST_COPY).unwrap();
            let hidden = own.fd;
            shell.scripts.push(own);
            let (one, _) = list(&mut numbers, program.bash);
            let (two, changed) = list(&mut numbers, program.bash);
            let kind = numbers.below(5);
            let text = match kind {
                0 => format!("true{one}"),
                1 => format!("{{ true{two}; }}{one}"),
                2 => format!("f() {{ true{two}; }}; f{one}"),
                3 => format!("{{ {{ true; }}{two}; read -r x{two}; }}{one}"),
                _ => format!("{{ command exec{two}; }}{one}"),
            };
            let mut before = look();
            read_commands(&mut shell, Input::text(text.clone().into(), 1), "-c");
            assert!(shell.saved.is_empty(), "{text}");
            let now = shell.scripts[0].fd;
            let mut after = look();
            assert!(after[now as usize].is_some(), "{text}");
            // It can have moved.
            before[hidden as usize] = None;
            after[now as usize] = None;
            for fd in 0..before.len() {
                // `exec` changes them for good, unless they are of the command around it.
                let lasts = kind == 4 && changed.contains(&(fd as i32));
                assert!(
                    lasts || before[fd] == after[fd],
                    "{}, round {round}, descriptor {fd}: {text}\n{:?}\n{:?}",
                    program.name,
                    before[fd],
                    after[fd]
                );
            }
        }
    }
}

#[test]
fn redirections_end_with_the_command() {
    const PLACE: &str = "BU_SHELL_REDIRECTIONS";
    if std::env::var_os(PLACE).is_some() {
        return run_lists();
    }
    let place = std::env::temp_dir().join(format!("bu-shell-redirections-{}", std::process::id()));
    fs::create_dir(&place).unwrap();
    for number in 0..=LAST {
        fs::write(place.join(format!("f{number}")), "text\n").unwrap();
    }
    let name = "redirect::tests::redirections_end_with_the_command";
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(PLACE, "1")
        .current_dir(&place)
        .output()
        .unwrap();
    fs::remove_dir_all(&place).unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    let told = errors.find("panicked").map_or("", |place| &errors[place..]);
    assert!(output.status.success(), "{told}");
}
