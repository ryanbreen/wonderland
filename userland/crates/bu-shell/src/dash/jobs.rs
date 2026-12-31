//! The jobs of dash: how it shows them, and the built-ins `bg`, `fg`, `jobs`,
//! `kill`, and `wait`.
use super::builtins::{fail, natural, options};
use crate::{
    ast::Bytes,
    builtins::{number, write_out},
    shell::{Flow, Shell},
    traps,
};
use bu_diag::{file_error, NOT_FOUND};
use bu_jobs::{death, Job, Missing, State};
use bu_sys::{
    shell as sys,
    signal::{kill as send, SIGCONT, SIGHUP, SIGKILL, SIGTERM},
};

/// The column where the text of a job begins.
const TEXT: usize = 33;

/// The jobs that stopped or ended since the last call, before a prompt. One
/// that ended leaves the list.
pub fn news(shell: &mut Shell) -> Bytes {
    shell.poll_jobs();
    show(
        shell,
        |job| job.changed,
        |shell, job| line(shell, job, false),
    )
}

/// Show the jobs that `wanted` chooses, the current one first.
fn show(
    shell: &mut Shell,
    wanted: impl Fn(&Job) -> bool,
    line: impl Fn(&Shell, &Job) -> Bytes,
) -> Bytes {
    let mut text = Bytes::new();
    for number in by_use(shell) {
        let Some(index) = shell.jobs.index(number) else {
            continue;
        };
        let job = &shell.jobs.list[index];
        if job.hidden || !wanted(job) {
            continue;
        }
        text.extend(line(shell, job));
        shell.jobs.list[index].changed = false;
        if shell.jobs.list[index].ended() {
            shell.jobs.remove(index);
        }
    }
    text
}

/// The numbers of the jobs. Suspended jobs come first, and the last used one
/// of each kind.
fn by_use(shell: &Shell) -> Vec<usize> {
    let suspended = |number: &usize| {
        let index = shell.jobs.index(*number);
        index.is_some_and(|i| matches!(shell.jobs.list[i].state(), State::Stopped(_)))
    };
    let newest = shell.jobs.recent.iter().rev().copied();
    let (mut first, rest): (Vec<_>, Vec<_>) = newest.partition(suspended);
    first.extend(rest);
    first
}

fn described(state: State) -> String {
    match state {
        State::Stopped(_) => "Stopped".to_owned(),
        State::Ended(Some(status)) if state.status() > 128 && status.code().is_none() => {
            death(status)
        }
        state => state.text(),
    }
}

/// The line about a job, or with `long` one for each of its processes.
pub fn line(shell: &Shell, job: &Job, long: bool) -> Bytes {
    let start = format!("[{}] {} ", job.number, shell.jobs.mark(job));
    let state = described(job.state());
    if !long {
        let mut text = format!("{:<TEXT$}", start + &state).into_bytes();
        text.extend(joined(job));
        text.push(b'\n');
        return text;
    }
    let mut out = Bytes::new();
    let mut texts = job.text.split(|&b| b == 0);
    for (index, process) in job.processes.iter().enumerate() {
        let first = match index {
            0 => format!("{start}{} {state}", process.pid),
            _ => format!("{:width$}{}", "", process.pid, width = start.len()),
        };
        out.extend(format!("{first:<TEXT$}").as_bytes());
        out.extend(texts.next().unwrap_or_default());
        if index + 1 < job.processes.len() {
            out.extend(b" |");
        }
        out.push(b'\n');
    }
    out
}

/// The number for a new job, which is the lowest that is free. One that a job
/// has whose end `wait` told of is free too, and takes that job away.
pub fn take_number(shell: &mut Shell) -> usize {
    let mut number = 1;
    while let Some(index) = shell.jobs.index(number) {
        let job = &shell.jobs.list[index];
        if job.waited && job.ended() {
            shell.jobs.remove(index);
            break;
        }
        number += 1;
    }
    number
}

/// The command of a job.
fn joined(job: &Job) -> Bytes {
    let mut texts = job.text.split(|&b| b == 0);
    // Without job control there are no texts.
    let count = job.processes.len().max(texts.clone().count());
    let parts: Vec<_> = (0..count)
        .map(|_| texts.next().unwrap_or_default())
        .collect();
    parts.join(&b" | "[..])
}

/// Find a job by its ID. Every failure ends the built-in.
fn find(shell: &mut Shell, id: &[u8]) -> Flow<usize> {
    let found = match id.strip_prefix(b"%") {
        // This shell finds a job only by the start of its text.
        Some(name) if !name.starts_with(b"?") => shell.jobs.find(id, joined),
        _ => Err(Missing::Job),
    };
    let missing = |what: &str| [what.as_bytes(), b": ", id].concat();
    match (found, id) {
        (Ok(index), _) => Ok(index),
        (Err(Missing::Job), b"%" | b"%%" | b"%+") => fail(shell, b"No current job"),
        (Err(Missing::Job), b"%-") => fail(shell, b"No previous job"),
        (Err(Missing::Job), _) => fail(shell, &missing("No such job")),
        (Err(Missing::Ambiguous), _) => fail(shell, &[id, b": ambiguous"].concat()),
    }
}

pub fn jobs(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, ids) = options(shell, args, b"lp")?;
    let how = letters.last().copied();
    let line = |shell: &Shell, job: &Job| match how {
        Some(b'p') => format!("{}\n", job.first()).into_bytes(),
        letter => line(shell, job, letter.is_some()),
    };
    shell.poll_jobs();
    let mut text = Bytes::new();
    if ids.is_empty() {
        text = show(shell, |_| true, line);
    }
    for id in ids {
        let index = find(shell, id)?;
        let number = shell.jobs.list[index].number;
        text.extend(show(shell, |job| job.number == number, line));
    }
    write_out(shell, b"jobs", &text)
}

/// Find the job of an operand of `bg` or `fg`, which must have a group.
fn resumable(shell: &mut Shell, id: Option<&Bytes>) -> Flow<usize> {
    let index = find(shell, id.map_or(b"%+", |id| &id[..]))?;
    let job = &shell.jobs.list[index];
    if job.group.is_none() {
        let own = format!("%{}", job.number).into_bytes();
        let id = id.unwrap_or(&own);
        let text = [b"job ", &id[..], b" not created under job control"].concat();
        return fail(shell, &text);
    }
    Ok(index)
}

pub fn fg(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, ids) = options(shell, args, b"")?;
    let ids: Vec<_> = match ids.is_empty() {
        true => vec![None],
        false => ids.iter().map(Some).collect(),
    };
    for id in ids {
        shell.poll_jobs();
        let index = resumable(shell, id)?;
        let line = [&joined(&shell.jobs.list[index])[..], b"\n"].concat();
        write_out(shell, b"fg", &line)?;
        let mut job = shell.jobs.take(index);
        job.terminal = shell.terminal.has_group(sys::own_group());
        if let Some(group) = job.group.filter(|_| job.terminal) {
            if shell.interactive {
                shell.terminal.set_modes(job.modes.take());
            }
            shell.terminal.give_to(group);
        }
        // This fails only if the job has ended.
        let _ = job.resume();
        if let Some(group) = job.group.filter(|_| job.terminal) {
            shell.pass_keys(group);
        }
        shell.finish_foreground(job)?;
    }
    Ok(shell.status)
}

pub fn bg(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, ids) = options(shell, args, b"")?;
    let ids: Vec<_> = match ids.is_empty() {
        true => vec![None],
        false => ids.iter().map(Some).collect(),
    };
    for id in ids {
        shell.poll_jobs();
        let index = resumable(shell, id)?;
        let job = &shell.jobs.list[index];
        let (number, pid) = (job.number, job.last());
        let start = format!("[{number}] ");
        let line = [start.as_bytes(), &joined(job), b"\n"].concat();
        write_out(shell, b"bg", &line)?;
        // This fails only if the job has ended.
        let _ = shell.jobs.list[index].resume();
        shell.jobs.touch(number);
        shell.background = Some(pid);
    }
    Ok(0)
}

pub fn wait(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, ids) = options(shell, args, b"")?;
    shell.poll_jobs();
    if ids.is_empty() {
        let jobs = shell.jobs.list.iter().filter(|job| !job.hidden);
        let numbers: Vec<_> = jobs.map(|job| job.number).collect();
        shell.own.quiet = true;
        let mut waits = numbers.into_iter();
        let woken = waits.find_map(|number| shell.wait_job(number, None, true).err());
        shell.own.quiet = false;
        if let Some(signal) = woken {
            return Ok(128 + signal);
        }
        for job in &mut shell.jobs.list {
            job.waited |= job.ended();
        }
        return Ok(0);
    }
    let mut status = 0;
    for id in ids {
        let index = if id.starts_with(b"%") {
            Some(find(shell, id)?)
        } else {
            let pid = natural(shell, id)?;
            shell.jobs.list.iter().position(|job| job.last() == pid)
        };
        let Some(index) = index else {
            status = NOT_FOUND.into();
            continue;
        };
        let number = shell.jobs.list[index].number;
        status = match shell.wait_job(number, None, true) {
            Ok(status) => status,
            Err(signal) => return Ok(128 + signal),
        };
        if let Some(index) = shell.jobs.index(number) {
            shell.jobs.list[index].waited = true;
        }
    }
    Ok(status)
}

const USAGE: &[u8] = b"usage: kill [-s signal | -signal] pid | job ...\n       kill -l [status]";

/// A signal from its number or its name, which has no prefix here.
fn signal(word: &[u8]) -> Option<i32> {
    if word.iter().all(u8::is_ascii_digit) {
        return number(word)
            .filter(|&n| n < 64 && !word.is_empty())
            .map(|n| n as i32);
    }
    let upper = word.to_ascii_uppercase();
    traps::parse(word).filter(|_| !upper.starts_with(b"SIG") && upper != b"EXIT")
}

pub fn kill(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if args.len() < 2 {
        return fail(shell, USAGE);
    }
    let mut words = &args[1..];
    let mut chosen = SIGTERM;
    let option = words[0].strip_prefix(b"-").filter(|name| !name.is_empty());
    if let Some(number) = option.and_then(signal) {
        chosen = number;
        words = &words[1..];
    } else if option.is_some() {
        let mut lists = false;
        while let Some(mut letters) = words.first().and_then(|word| word.strip_prefix(b"-")) {
            if letters.is_empty() {
                break;
            }
            words = &words[1..];
            if letters == b"-" {
                break;
            }
            while let Some((letter, rest)) = letters.split_first() {
                letters = rest;
                match letter {
                    b'l' => lists = true,
                    b's' => {
                        let mut name = std::mem::take(&mut letters);
                        if name.is_empty() {
                            let Some((next, rest)) = words.split_first() else {
                                return fail(shell, b"No arg for -s option");
                            };
                            (name, words) = (next, rest);
                        }
                        let Some(number) = signal(name) else {
                            let text = b"invalid signal number or name: ";
                            return fail(shell, &[&text[..], name].concat());
                        };
                        chosen = number;
                    }
                    _ => return fail(shell, &[b"Illegal option -", &[*letter][..]].concat()),
                }
            }
        }
        if lists {
            return list_signals(shell, words.first());
        }
    }
    if words.is_empty() {
        return fail(shell, USAGE);
    }
    let mut status = 0;
    for word in words {
        let sent = if word.starts_with(b"%") {
            shell.poll_jobs();
            let index = find(shell, word)?;
            let job = &mut shell.jobs.list[index];
            // Without job control there is no group, and the signal goes nowhere.
            let sent = send(-job.leader(), chosen);
            // A stopped job could not act on these.
            let held = [SIGHUP, SIGTERM].contains(&chosen);
            if held && matches!(job.state(), State::Stopped(_)) {
                let _ = job.signal(SIGCONT);
            }
            if sent.is_ok() && (held || [SIGCONT, SIGKILL].contains(&chosen)) {
                job.resumed(None);
            }
            sent
        } else {
            let digits = word.strip_prefix(b"-").unwrap_or(word);
            let pid = natural(shell, digits)?;
            let pid = if digits.len() < word.len() { -pid } else { pid };
            let sent = send(pid, chosen);
            if sent.is_ok() && [SIGCONT, SIGKILL].contains(&chosen) {
                for job in &mut shell.jobs.list {
                    job.resumed(Some(pid));
                }
            }
            sent
        };
        if let Err(error) = sent {
            // The same number everywhere, which std does not name.
            const ESRCH: i32 = 3;
            let reason = match error.raw_os_error() {
                Some(ESRCH) => "No such process".to_owned(),
                _ => file_error(&error),
            };
            shell.error(format!("{reason}\n").as_bytes());
            status = 1;
        }
    }
    Ok(status)
}

/// `kill -l`: the names, or the one that a status stands for.
fn list_signals(shell: &mut Shell, word: Option<&Bytes>) -> Flow<i32> {
    let name = |number| match number {
        // The signal of a fault of the coprocessor has no name here.
        16 => "16\n".to_owned(),
        _ => format!("{}\n", traps::name(number)),
    };
    let Some(word) = word else {
        let names: String = (1..=64).map(name).collect();
        return write_out(shell, b"kill", format!("0\n{names}").as_bytes());
    };
    let status = natural(shell, word)?;
    let number = if status > 128 { status - 128 } else { status };
    if !(1..=64).contains(&number) {
        let text = format!("invalid signal number or exit status: {status}");
        return fail(shell, text.as_bytes());
    }
    write_out(shell, b"kill", name(number).as_bytes())
}
