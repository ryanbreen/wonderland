//! Plays a list of calls against rules, for the comparison with another library of PAM.
//! Each line of the input is one step, and each step gives one line:
//!
//! start SERVICE [USER]   set ITEM [VALUE]   answer TEXT   end-of-answers
//! call a|c|d|m|k|o|x [silent|nonull|expired]...   env   state   end
//!
//! In texts, \xHH is a byte. The module pam_answer.so answers as its arguments say.
#![forbid(unsafe_code)]
use bu_pam::{Call, Code, Ended, Flags, Handle, Item, Module, Phase, Secret, Talk};
use std::{
    collections::VecDeque,
    io::{BufRead, Write},
    sync::Mutex,
    time::Duration,
};

static CALLS: Mutex<String> = Mutex::new(String::new());

fn answer(call: &mut Call) -> Code {
    let (word, mut flags) = match call.phase {
        Phase::Authenticate => ("a", 0),
        Phase::Establish => ("c", 2),
        Phase::Delete => ("c", 4),
        Phase::Account => ("m", 0),
        Phase::Open => ("o", 0),
        Phase::Close => ("x", 0),
        Phase::Check => ("p", 0x4000),
        Phase::Update => ("k", 0x2000),
    };
    for (on, bit) in [(call.flags.silent, 0x8000), (call.flags.no_empty, 1), (call.flags.expired_only, 0x20)] {
        flags |= if on { bit } else { 0 };
    }
    let text = |start: &str| {
        call.args.iter().rev().find_map(|arg| arg.strip_prefix(start.as_bytes())).map(|v| String::from_utf8_lossy(v))
    };
    let code = text(&format!("{word}=")).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    let mut calls = CALLS.lock().unwrap();
    *calls += &format!("{}{word}/{flags:x} ", text("id=").unwrap_or("?".into()));
    if call.args.iter().any(|arg| arg == b"show") {
        for arg in call.args {
            *calls += &format!("<{}>", String::from_utf8_lossy(arg));
        }
    }
    Code::ALL[code]
}
static ANSWER: Module =
    Module::new("pam_answer.so").auth(answer, answer).account(answer).session(answer, answer).password(answer);

fn find(name: &str) -> Option<&'static Module> {
    if name == ANSWER.name { Some(&ANSWER) } else { bu_pam::find(name) }
}

#[derive(Default)]
struct Script {
    answers: VecDeque<Vec<u8>>,
    said: String,
}
impl Talk for Script {
    fn ask(&mut self, hidden: bool, prompt: &[u8]) -> Result<Secret, Ended> {
        self.said += &format!(" {}<{}>", if hidden { 1 } else { 2 }, prompt.escape_ascii());
        self.answers.pop_front().map(Secret).ok_or(Ended)
    }
    fn tell(&mut self, is_error: bool, text: &[u8]) {
        self.said += &format!(" {}<{}>", if is_error { 3 } else { 4 }, text.escape_ascii());
    }
    fn wait(&mut self, time: Duration) {
        let quarter = (time.as_millis() + 1) as f64 / 1000.0;
        self.said += &format!(" wait<{quarter:.1}>");
    }
}

fn plain(text: &str) -> Vec<u8> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("\\x") {
        found.extend(before.bytes());
        found.push(u8::from_str_radix(&after[..2], 16).unwrap());
        rest = &after[2..];
    }
    found.extend(rest.bytes());
    found
}

fn state() -> String {
    let mask = bu_sys::replace_umask(0);
    bu_sys::replace_umask(mask);
    let mut groups = bu_sys::accounts::session::groups();
    groups.sort_unstable();
    let limits = bu_sys::shell::limit(bu_sys::shell::Limit::Files).unwrap();
    let uid = std::fs::read_to_string("/proc/self/loginuid").unwrap_or_default();
    format!("umask {mask:o} groups {groups:?} files {:?} loginuid {}", limits.map(|l| l.unwrap_or(u64::MAX)), uid.trim())
}

fn main() {
    let mut pam = None;
    let mut talk = Script::default();
    let out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut words = line.splitn(3, ' ');
        let (what, first, second) = (words.next().unwrap(), words.next().unwrap_or(""), words.next());
        let code = |code: Code| (code as u8).to_string();
        let said = match what {
            "start" => {
                talk = Script::default();
                CALLS.lock().unwrap().clear();
                let user = second.map(plain);
                match Handle::start_with(std::path::Path::new("/"), "pamtry", first, user.as_deref(), find) {
                    Ok(new) => {
                        pam = Some(new);
                        "0".into()
                    }
                    Err(why) => {
                        pam = None;
                        code(why)
                    }
                }
            }
            "answer" => {
                talk.answers.push_back(plain(line.strip_prefix("answer ").unwrap_or("")));
                continue;
            }
            "state" => state(),
            _ => match &mut pam {
                None => "-".into(),
                Some(pam) => match what {
                    "set" => {
                        let item = match first {
                            "user" => Item::User,
                            "tty" => Item::Terminal,
                            "rhost" => Item::RemoteHost,
                            "ruser" => Item::RemoteUser,
                            "prompt" => Item::UserPrompt,
                            _ => Item::TokenType,
                        };
                        pam.set(item, second.map(plain).as_deref());
                        continue;
                    }
                    "env" => {
                        let user = pam.item(Item::User).and_then(bu_sys::accounts::database::user).map(|user| user.uid);
                        let mut all: Vec<_> = pam.variables(user).iter()
                            .map(|(name, value)| format!("{}={}", name.escape_ascii(), value.escape_ascii())).collect();
                        all.sort();
                        all.join(" ")
                    }
                    "user" => format!("{:?}", pam.item(Item::User).map(|u| u.escape_ascii().to_string())),
                    "call" => {
                        let has = |word| second.is_some_and(|all| all.split(' ').any(|own| own == word));
                        let flags = Flags { silent: has("silent"), no_empty: has("nonull"), expired_only: has("expired") };
                        let got = match first {
                            "a" => pam.authenticate(&mut talk, flags),
                            "c" | "d" => pam.credentials(&mut talk, first == "c", flags),
                            "m" => pam.account(&mut talk, flags),
                            "k" => pam.password(&mut talk, flags),
                            "o" => pam.open(&mut talk, flags),
                            _ => pam.close(&mut talk, flags),
                        };
                        let calls = std::mem::take(&mut *CALLS.lock().unwrap());
                        format!("{first}={} [{}]{}", code(got), calls.trim(), std::mem::take(&mut talk.said))
                    }
                    _ => "?".into(),
                },
            },
        };
        writeln!(&out, "{said}").unwrap();
        out.lock().flush().unwrap();
    }
}
