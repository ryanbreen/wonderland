//! Commands whose last line of output the status line shows.
use crate::{
    model::{Id, Session, Timer},
    server::BACKTICK,
};
use bu_mux::text;
use bu_sys::events::Interest;
use std::{
    cell::Cell,
    io::Read,
    os::{fd::AsFd, unix::process::CommandExt},
    process::{ChildStdout, Command, Stdio},
    time::Duration,
};

pub struct Backtick {
    pub words: Vec<String>,
    lifespan: u64,
    refresh: u64,
    output: Option<ChildStdout>,
    pid: i32,
    /// The last whole line, and what came after it.
    line: String,
    partial: Vec<u8>,
    number: u64,
    /// Someone has seen it since it ran last. Otherwise it need not run again.
    wanted: Cell<bool>,
}

impl Backtick {
    pub fn shown(&self) -> &str {
        self.wanted.set(true);
        &self.line
    }

    fn take(&mut self, end: bool) -> bool {
        let lines = self.partial.iter().rposition(|&byte| byte == b'\n');
        let line = match lines {
            Some(at) => {
                let begin = self.partial[..at]
                    .iter()
                    .rposition(|&byte| byte == b'\n')
                    .map_or(0, |at| at + 1);
                let line = self.partial[begin..at].to_vec();
                self.partial.drain(..=at);
                line
            }
            None if end && !self.partial.is_empty() => std::mem::take(&mut self.partial),
            None => return false,
        };
        self.line = crate::windows::without_controls(&text::from_bytes(&line));
        true
    }
}

impl Session {
    pub fn add_backtick(&mut self, id: u32, lifespan: u64, refresh: u64, words: Vec<String>) {
        self.remove_backtick(id);
        self.backticks.insert(
            id,
            Backtick {
                words,
                lifespan,
                refresh,
                output: None,
                pid: 0,
                line: String::new(),
                partial: Vec::new(),
                number: 0,
                wanted: Cell::new(true),
            },
        );
        self.run_backtick(id);
    }

    pub fn remove_backtick(&mut self, id: u32) {
        let Some(tick) = self.backticks.remove(&id) else {
            return;
        };
        if let Some(output) = &tick.output {
            let _ = self.poller.remove(output.as_fd());
        }
        if tick.pid > 1 {
            let _ = bu_sys::signal::kill(-tick.pid, bu_sys::signal::SIGHUP);
        }
    }

    fn run_backtick(&mut self, id: u32) {
        let number = self.counted();
        let folder = self.folder.clone();
        let Some(tick) = self.backticks.get_mut(&id) else {
            return;
        };
        tick.number = number;
        tick.wanted.set(false);
        let os = |text: &str| bu_sys::os_string(text::to_bytes(text));
        let mut child = Command::new(os(&tick.words[0]));
        child
            .args(tick.words[1..].iter().map(|word| os(word)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .current_dir(os(&folder))
            .env_clear();
        for (name, value) in &self.environment {
            child.env(os(name), os(value));
        }
        bu_sys::launch::ordinary(&mut child, 0, None);
        bu_sys::launch::usual_signals(&mut child);
        // What cannot run says nothing.
        if let Ok(mut child) = child.spawn() {
            tick.pid = child.id() as i32;
            if let Some(output) = child.stdout.take() {
                let _ = bu_sys::nonblocking(output.as_fd());
                let _ = self
                    .poller
                    .add(output.as_fd(), BACKTICK | u64::from(id), Interest::Read);
                tick.output = Some(output);
            }
        }
        if tick.lifespan.max(tick.refresh) > 0 {
            let wait = if tick.lifespan > 0 {
                tick.lifespan
            } else {
                tick.refresh
            };
            self.after(Duration::from_secs(wait), Timer::Backtick(id, number));
        }
    }

    pub fn read_backtick(&mut self, id: Id) {
        let Some(tick) = self.backticks.get_mut(&id) else {
            return;
        };
        let Some(output) = &mut tick.output else {
            return;
        };
        let mut buffer = [0; 4096];
        let end = match output.read(&mut buffer) {
            Ok(0) => true,
            Ok(count) => {
                tick.partial.extend_from_slice(&buffer[..count]);
                false
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                return
            }
            Err(_) => true,
        };
        if end {
            let _ = self.poller.remove(output.as_fd());
            tick.output = None;
        }
        // One that never ends a line gets no more memory for it.
        if tick.partial.len() > 1 << 16 {
            tick.partial.drain(..1 << 15);
        }
        let changed = tick.take(end);
        if changed && (tick.refresh > 0 || tick.lifespan == 0) {
            self.redraw_all();
        }
    }

    pub fn refresh_backtick(&mut self, id: u32, number: u64) {
        let Some(tick) = self.backticks.get(&id).filter(|tick| tick.number == number) else {
            return;
        };
        // It is still at it, or nobody has looked.
        if tick.pid != 0 || !tick.wanted.get() {
            return self.after(
                Duration::from_secs(tick.lifespan.max(tick.refresh).max(1)),
                Timer::Backtick(id, number),
            );
        }
        self.run_backtick(id);
    }

    pub fn backtick_ended(&mut self, pid: i32) -> bool {
        let Some(id) = self
            .backticks
            .iter()
            .find(|(_, tick)| tick.pid == pid)
            .map(|(&id, _)| id)
        else {
            return false;
        };
        self.read_backtick(id);
        if let Some(tick) = self.backticks.get_mut(&id) {
            tick.pid = 0;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_counts() {
        let mut tick = Backtick {
            words: Vec::new(),
            lifespan: 0,
            refresh: 0,
            output: None,
            pid: 0,
            line: String::new(),
            partial: b"one\ntwo\nthr".to_vec(),
            number: 0,
            wanted: Cell::new(true),
        };
        assert!(tick.take(false));
        assert_eq!((tick.shown(), &tick.partial[..]), ("two", &b"thr"[..]));
        assert!(!tick.take(false) && tick.take(true));
        assert_eq!(tick.shown(), "thr");
    }
}
