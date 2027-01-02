//! `exec`: a program that runs in a window beside the one that is there, and takes what that one writes or types to it.
use crate::{
    model::{Context, Exec, Id, Session},
    server::{EXEC, WINDOW},
};
use bu_mux::{
    program::{self, Typed},
    text,
};
use bu_sys::{events::Interest, OpenFlags};
use std::{
    fs::File,
    os::fd::{AsFd, OwnedFd},
    process::{Command, Stdio},
};

/// Tokens for the program's own terminal, and for the pipe that brings what goes to the window and its program too.
const OUTPUT: u64 = 1 << 40;

/// How the words of `exec` say what the program's three files are, and the program.
pub fn pattern(words: &[String]) -> (String, Vec<String>) {
    let Some(first) = words.first() else {
        return (String::new(), Vec::new());
    };
    let end = first.find(|c| !".!:|".contains(c)).unwrap_or(first.len());
    // After the bar comes the program, and there are three files at most.
    let end = first[..end].find('|').map_or(end, |at| at + 1).min(
        first
            .char_indices()
            .filter(|(at, c)| *at < end && *c != '|')
            .nth(3)
            .map_or(end, |(at, _)| at),
    );
    let (files, program) = first.split_at(end);
    let mut rest = words[1..].to_vec();
    if !program.is_empty() {
        rest.insert(0, program.to_owned());
    }
    (if files == "|" { "!..|" } else { files }.to_owned(), rest)
}

impl Session {
    pub fn exec(&mut self, context: &Context, words: &[String]) {
        let Some(id) = context.window else { return };
        if words.is_empty() {
            let running = self
                .windows
                .get(&id)
                .and_then(|window| window.exec.as_ref())
                .map_or("(none)".to_owned(), |exec| {
                    format!(
                        "{}{} {}",
                        String::from_utf8_lossy(&exec.files),
                        if exec.typed_to && exec.files[0] != b'.' {
                            "|"
                        } else {
                            ""
                        },
                        exec.words.join(" ")
                    )
                });
            return self.say(context, &format!("Filter running: {running}"));
        }
        let (files, words) = pattern(words);
        if words.is_empty() {
            return self.complain(context, "exec: no program was given");
        }
        if !self.may_write(context) {
            return;
        }
        if self
            .windows
            .get(&id)
            .is_none_or(|window| window.program.is_none())
        {
            return self.complain(context, "exec: no program is in this window");
        }
        if self
            .windows
            .get(&id)
            .is_some_and(|window| window.exec.is_some())
        {
            return self.say(context, "Filter already running in this window");
        }
        if let Err(message) = self.start_exec(id, &files, words) {
            self.say(context, &message);
        }
    }

    fn start_exec(&mut self, id: Id, pattern: &str, words: Vec<String>) -> Result<(), String> {
        let failed = |error: std::io::Error| {
            format!(
                "Cannot exec '{}': {}",
                words[0],
                bu_diag::file_error(&error)
            )
        };
        let mut files = *b"...";
        for (file, given) in files
            .iter_mut()
            .zip(pattern.bytes().filter(|byte| *byte != b'|'))
        {
            *file = given;
        }
        let environment = self.window_environment(id);
        let Some(window) = self.windows.get_mut(&id) else {
            return Ok(());
        };
        let Some(own) = &window.program else {
            return Ok(());
        };
        let os = |text: &str| bu_sys::os_string(text::to_bytes(text));
        let mut child = Command::new(os(&words[0]));
        child
            .args(words[1..].iter().map(|word| os(word)))
            .env_clear()
            .current_dir(os(&window.folder));
        for (name, value) in environment {
            child.env(os(&name), os(&value));
        }
        let (master, slave) = bu_sys::process::terminal_pair().map_err(failed)?;
        let _ = bu_sys::terminal::set_window_size(
            master.as_fd(),
            &crate::windows::winsize(window.vt.size()),
        );
        let mut feeds = None;
        let mut gives = None;
        let mut output = None;
        for (at, kind) in files.into_iter().enumerate() {
            let stdio: Stdio = match kind {
                b'!' => own.try_clone().map_err(failed)?.into(),
                b':' if at == 0 => {
                    let (read, write) = std::io::pipe().map_err(failed)?;
                    feeds = Some(File::from(OwnedFd::from(write)));
                    read.into()
                }
                b':' => {
                    if output.is_none() {
                        let (read, write) = std::io::pipe().map_err(failed)?;
                        (gives, output) = (Some(File::from(OwnedFd::from(read))), Some(write));
                    }
                    match &output {
                        Some(write) => write.try_clone().map_err(failed)?.into(),
                        None => Stdio::null(),
                    }
                }
                _ => continue,
            };
            match at {
                0 => child.stdin(stdio),
                1 => child.stdout(stdio),
                _ => child.stderr(stdio),
            };
        }
        drop(output);
        bu_sys::launch::give_terminal(&mut child, slave, files.map(|kind| kind == b'.'))
            .map_err(failed)?;
        bu_sys::launch::new_session(&mut child, files[0] == b'.');
        bu_sys::launch::ordinary(&mut child, 0, None);
        bu_sys::launch::usual_signals(&mut child);
        if files[0] != b'.' && files[1] == b'.' {
            bu_sys::launch::controlling_stdout(&mut child);
        }
        // The program shares the terminal's other end, and expects to wait at it from the start.
        let shares = files.contains(&b'!');
        if shares {
            let _ = bu_sys::change_status(own.as_fd(), 0, OpenFlags::NONBLOCK as i32);
        }
        let started = match child.spawn() {
            Ok(started) => started,
            Err(error) => {
                let _ = bu_sys::nonblocking(own.as_fd());
                return Err(failed(error));
            }
        };
        drop(child);
        for file in [Some(&master), feeds.as_ref(), gives.as_ref()]
            .into_iter()
            .flatten()
        {
            let _ = bu_sys::nonblocking(file.as_fd());
        }
        window.typed.careful = shares;
        window.typed.mute = window.held || files[0] == b'!';
        window
            .typed
            .watch(own, &mut self.poller, WINDOW | u64::from(id));
        let mut typed = Typed::default();
        typed
            .join(&master, &mut self.poller, EXEC | u64::from(id))
            .map_err(failed)?;
        if let Some(gives) = &gives {
            let _ = self
                .poller
                .add(gives.as_fd(), EXEC | OUTPUT | u64::from(id), Interest::Read);
        }
        let typed_to = files[0] == b'.' || pattern.ends_with('|');
        window.exec = Some(Exec {
            program: Some(master),
            pid: started.id() as i32,
            words,
            files,
            typed_to,
            typed,
            feeds,
            waiting: Vec::new(),
            gives,
        });
        Ok(())
    }

    /// Read what the program wrote. The answer is whether the window is still there.
    pub fn read_exec(&mut self, id: Id, token: u64) -> bool {
        let Some(exec) = self
            .windows
            .get_mut(&id)
            .and_then(|window| window.exec.as_mut())
        else {
            return false;
        };
        let from = if token & OUTPUT != 0 {
            &mut exec.gives
        } else {
            &mut exec.program
        };
        let Some(file) = from else { return true };
        let mut buffer = vec![0; 1 << 14];
        let (used, there) = program::read(file, &mut buffer);
        if !there {
            let _ = self.poller.remove(file.as_fd());
            *from = None;
        }
        if used > 0 {
            if token & OUTPUT != 0 {
                self.write_window(id, &buffer[..used]);
            }
            self.feed_window(id, &buffer[..used]);
        }
        self.windows.contains_key(&id)
    }

    pub fn flush_exec(&mut self, id: Id) {
        let Some(exec) = self
            .windows
            .get_mut(&id)
            .and_then(|window| window.exec.as_mut())
        else {
            return;
        };
        let Some(program) = &mut exec.program else {
            return;
        };
        exec.typed.flush(program);
        exec.typed
            .watch(program, &mut self.poller, EXEC | u64::from(id));
    }

    /// Whether what was typed went to the program beside the one of the window.
    pub fn type_to_exec(&mut self, id: Id, bytes: &[u8]) -> bool {
        let Some(exec) = self
            .windows
            .get_mut(&id)
            .and_then(|window| window.exec.as_mut())
            .filter(|exec| exec.typed_to)
        else {
            return false;
        };
        let Some(program) = &mut exec.program else {
            return false;
        };
        exec.typed.write(program, bytes);
        exec.typed
            .watch(program, &mut self.poller, EXEC | u64::from(id));
        true
    }

    /// The program gets a copy of what the window shows.
    pub fn copy_to_exec(&mut self, id: Id, bytes: &[u8]) {
        use std::io::Write;
        let Some(exec) = self
            .windows
            .get_mut(&id)
            .and_then(|window| window.exec.as_mut())
        else {
            return;
        };
        let Some(feeds) = &mut exec.feeds else { return };
        exec.waiting.extend_from_slice(bytes);
        while !exec.waiting.is_empty() {
            match feeds.write(&exec.waiting) {
                Ok(count) if count > 0 => {
                    exec.waiting.drain(..count);
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && exec.waiting.len() < 1 << 24 =>
                {
                    return
                }
                _ => {
                    exec.feeds = None;
                    exec.waiting.clear();
                    return;
                }
            }
        }
    }

    pub fn exec_ended(&mut self, pid: i32) -> bool {
        let Some(id) = self
            .windows
            .values()
            .find(|window| window.exec.as_ref().is_some_and(|exec| exec.pid == pid))
            .map(|window| window.id)
        else {
            return false;
        };
        // What it wrote last.
        for token in [0, OUTPUT] {
            for _ in 0..256 {
                let Some(exec) = self
                    .windows
                    .get(&id)
                    .and_then(|window| window.exec.as_ref())
                else {
                    break;
                };
                let file = if token == 0 {
                    &exec.program
                } else {
                    &exec.gives
                };
                let waits = file.as_ref().is_some_and(|file| {
                    bu_sys::terminal::poll_inputs(&[file.as_fd()], 0)
                        .is_ok_and(|ready| ready == [true])
                });
                if !waits || !self.read_exec(id, token) {
                    break;
                }
            }
        }
        self.close_exec(id);
        true
    }

    pub fn close_exec(&mut self, id: Id) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let Some(exec) = window.exec.take() else {
            return;
        };
        for file in [&exec.program, &exec.gives].into_iter().flatten() {
            let _ = self.poller.remove(file.as_fd());
        }
        if exec.pid > 1 {
            let _ = bu_sys::signal::kill(-exec.pid, bu_sys::signal::SIGHUP);
        }
        if exec.files.contains(&b'!') {
            (window.typed.careful, window.typed.mute) = (false, window.held);
            if let Some(own) = &window.program {
                let _ = bu_sys::nonblocking(own.as_fd());
                window
                    .typed
                    .watch(own, &mut self.poller, WINDOW | u64::from(id));
            }
        }
        self.redraw_window(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_come_before_the_program() {
        for (line, files, words) in [
            ("!.. cat -A", "!..", "cat -A"),
            ("|less", "!..|", "less"),
            ("! stty 19200", "!", "stty 19200"),
            (":sed -n", ":", "sed -n"),
            ("/bin/sh", "", "/bin/sh"),
            ("!..| less", "!..|", "less"),
            ("... ./x", "...", "./x"),
        ] {
            let given: Vec<String> = line.split(' ').map(str::to_owned).collect();
            assert_eq!(
                pattern(&given),
                (
                    files.to_owned(),
                    words.split(' ').map(str::to_owned).collect()
                ),
                "{line}"
            );
        }
    }
}
