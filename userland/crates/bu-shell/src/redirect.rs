//! Redirection, POSIX.1-2024 XCU 2.7. Each change is recorded, so the shell
//! can undo it after a built-in or compound command.
use crate::{
    ast::{Bytes, List, Part, Redirect, Target, Word},
    builtins::set_reference,
    expand,
    shell::{Flow, Opt, Saved, Shell, Substitution, Unwind},
    toggles::Toggle,
};
use bu_diag::file_error;
use bu_sys::{
    descriptor_path,
    shell::{self as sys, Fork},
    socket::{self, Kind},
    NamedPipe,
};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File, OpenOptions},
    io::{self, Seek, Write},
    os::{
        fd::{AsFd, AsRawFd, IntoRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::FileTypeExt},
    },
    path::Path,
};

/// Most pipes hold this much without a reader.
const PIPE_ROOM: usize = 4096;

/// Process substitutions use the numbers from this one down. A script with
/// more of them at once than there are numbers here gets others.
const LAST_END: i32 = 63;
const FIRST_END: i32 = 20;

impl Shell {
    /// Apply redirections in order. False means that one failed and its error
    /// is written. The caller undoes them with `restore`.
    pub fn redirect(&mut self, redirects: &[Redirect]) -> Flow<bool> {
        for redirect in redirects {
            if !self.redirect_one(redirect)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The same in a process that is there for this command only, which holds nothing of what it
    /// had before. The next one could wait for the end of that, or open a copy of it.
    pub fn redirect_for_good(&mut self, redirects: &[Redirect]) -> Flow<bool> {
        let scope = self.saved.len();
        for redirect in redirects {
            let opened = self.redirect_one(redirect);
            self.keep(scope);
            if !opened? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The name after an operator. Where bash is not strict, it is one field
    /// of an ordinary word, and there is none after an error.
    fn redirect_name(&mut self, word: &Word) -> Flow<Option<Bytes>> {
        if !self.lenient() {
            return self.expand_single(word).map(Some);
        }
        let mut fields = Vec::new();
        self.expand_fields(word, &mut fields)?;
        if fields.len() == 1 {
            return Ok(fields.pop());
        }
        self.error_about(&expand::written_all(&word.0), "ambiguous redirect");
        Ok(None)
    }

    /// Whether a redirection is sure to open none of the shell's own descriptors, and
    /// its word is settled.
    pub fn opens_apart(&mut self, target: &Target) -> Flow<bool> {
        let (Target::Read(word)
        | Target::Write { word, .. }
        | Target::Append(word)
        | Target::Both { word, .. }
        | Target::Duplicate { word, .. }) = target
        else {
            return Ok(false);
        };
        let name = self.settled_name(word)?;
        Ok(name.is_some_and(|name| {
            let number = name.strip_suffix(b"-").unwrap_or(&name);
            // `duplicate` itself refuses the shell's own.
            let copies = matches!(target, Target::Duplicate { .. }) && descriptor(number).is_some();
            copies || !can_name_descriptor(&name)
        }))
    }

    /// The first free number for `{name}`, and the variable that gets it.
    fn choose_number(&mut self, name: &[u8], file: i32, source: &[u8]) -> Flow<bool> {
        let number = match sys::duplicate(file, sys::FIRST_COPY) {
            Ok(number) => number,
            Err(error) => {
                self.error_about(source, &file_error(&error));
                return Ok(false);
            }
        };
        // The commands of the script can use it too.
        let kept = self.report(number, sys::replace(number, number));
        if !kept || !set_reference(self, name, number.to_string().into())? {
            sys::close(number);
            if kept {
                self.error_about(name, "cannot assign fd to variable");
            }
            return Ok(false);
        }
        if self.toggles.is(Toggle::VarRedirClose) {
            self.saved.push(Saved {
                fd: number,
                copy: None,
                closes: false,
                traced: false,
            });
        }
        Ok(true)
    }

    fn redirect_one(&mut self, redirect: &Redirect) -> Flow<bool> {
        let input = matches!(
            &redirect.target,
            Target::Read(_)
                | Target::ReadWrite(_)
                | Target::Here { .. }
                | Target::Text(_)
                | Target::Duplicate { output: false, .. }
        );
        let fd = redirect.fd.unwrap_or(if input { 0 } else { 1 });
        let both = |shell: &mut Self, done: bool| Ok(done && shell.duplicate(2, b"1"));
        let mut source = b"here-document".to_vec();
        let opened = match &redirect.target {
            Target::Here { body, .. } => {
                let text = match body.get().map(|word| self.expand_document(word)) {
                    // There an error does not end the shell of itself.
                    Some(Err(Unwind::Abort)) if self.dash => return Ok(false),
                    Some(text) => text?,
                    None => Vec::new(),
                };
                let opened = self.here_document(&text);
                opened.map_err(|error| (b"here-document".to_vec(), error))
            }
            Target::Text(word) => {
                let mut text = self.expand_text(word)?;
                text.push(b'\n');
                let opened = self.here_document(&text);
                opened.map_err(|error| (b"here-document".to_vec(), error))
            }
            Target::Duplicate { word, output } => {
                let Some(name) = self.redirect_name(word)? else {
                    return Ok(false);
                };
                if let Some(variable) = &redirect.variable {
                    return self.duplicate_chosen(variable, &name);
                }
                if self.dash && !crate::dash::is_descriptor(&name) {
                    self.line = self.own.read.max(1);
                    self.error(b"Syntax error: Bad fd number");
                    return Err(self.abort());
                }
                let number = name.strip_suffix(b"-").unwrap_or(&name);
                let number = number.iter().all(u8::is_ascii_digit);
                // The sign that moves a descriptor is not in an expansion.
                let moves = matches!(word.0.last(), Some(Part::Lit(end)) if end.ends_with(b"-"));
                if !number && *output && fd == 1 && self.bash && !moves {
                    // An older form of `&>`.
                    let target = Target::Both {
                        word: Word(vec![Part::Quoted(name)]),
                        append: false,
                    };
                    return self.redirect_one(&Redirect {
                        fd: None,
                        variable: None,
                        target,
                    });
                }
                return match name
                    .strip_suffix(b"-")
                    .filter(|n| self.bash && !n.is_empty())
                {
                    // `n-` moves the descriptor.
                    Some(from) => Ok(self.duplicate_as(fd, from, redirect) && {
                        let from = descriptor(from);
                        from.is_none_or(|from| from == fd || self.duplicate(from, b"-"))
                    }),
                    None => Ok(self.duplicate_as(fd, &name, redirect)),
                };
            }
            Target::Read(word)
            | Target::Write { word, .. }
            | Target::Append(word)
            | Target::Both { word, .. }
            | Target::ReadWrite(word) => {
                let Some(name) = self.redirect_name(word)? else {
                    return Ok(false);
                };
                if redirect.variable.is_some() {
                    source.clone_from(&name);
                }
                loop {
                    match self.open(&redirect.target, &name) {
                        // Opening a FIFO can wait for a long time.
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            let user = self.interactive && self.traps.interrupting().is_some();
                            let key = self.dash && self.traps.ending_work().is_some();
                            if user || key || self.traps.ending().is_some() {
                                self.run_traps()?;
                            }
                            if user {
                                return Err(Unwind::Interrupt);
                            }
                        }
                        result => break result.map_err(|error| (name, error)),
                    }
                }
            }
        };
        match opened {
            Ok(file) if redirect.variable.is_some() => {
                let name = redirect.variable.as_deref().unwrap_or_default();
                self.choose_number(name, file.as_raw_fd(), &source)
            }
            Ok(file) => {
                let from = file.into_raw_fd();
                // The file can open on the very number it is meant for.
                let done = if from == fd {
                    self.saved.push(Saved {
                        fd,
                        copy: None,
                        closes: false,
                        traced: false,
                    });
                    sys::replace(from, fd)
                } else {
                    let done = self.save(fd).and_then(|()| sys::replace(from, fd));
                    sys::close(from);
                    done
                };
                let done = self.report(fd, done);
                if let Target::Both { .. } = redirect.target {
                    return both(self, done);
                }
                Ok(done)
            }
            Err((name, error)) if self.dash => {
                let text = crate::dash::cannot_open(self, &redirect.target, &name, &error);
                self.error(&text);
                Ok(false)
            }
            Err((name, error)) => {
                let reason = if error.get_ref().is_some() {
                    bu_diag::file_error(&error)
                } else {
                    file_error(&error)
                };
                self.error_about(&name, &reason);
                Ok(false)
            }
        }
    }

    /// `{name}>&number` and `{name}>&-`.
    fn duplicate_chosen(&mut self, variable: &[u8], name: &[u8]) -> Flow<bool> {
        if name == b"-" {
            let place = self.place_of(variable)?;
            let value = place.and_then(|place| self.place_value(&place));
            let value = value.unwrap_or_default();
            // Unlike the word of a redirection, a value can have a sign.
            let Some(fd) = descriptor(value.strip_prefix(b"+").unwrap_or(&value)) else {
                self.error_about(variable, "ambiguous redirect");
                return Ok(false);
            };
            // Like the opening, the closing lasts.
            let scope = self.saved.len();
            let done = self.duplicate(fd, b"-");
            self.keep(scope);
            return Ok(done);
        }
        let from = name.strip_suffix(b"-").unwrap_or(name);
        let Some(fd) = descriptor(from) else {
            self.error_about(variable, "ambiguous redirect");
            return Ok(false);
        };
        if let Err(error) = self.unusable(fd) {
            self.error_about(from, &file_error(&error));
            return Ok(false);
        }
        let done = self.choose_number(variable, fd, from)?;
        if done && from.len() < name.len() {
            return Ok(self.duplicate(fd, b"-"));
        }
        Ok(done)
    }

    /// Start the commands of `<(...)` or `>(...)`, and return a name for the
    /// other end of their pipe.
    pub fn process(&mut self, list: &List, read: bool) -> Flow<String> {
        let (reader, writer) = self.pipe()?;
        let (own, other, stream) = if read {
            (reader, writer, 1)
        } else {
            (writer, reader, 0)
        };
        let named = match descriptor_path(own.as_raw_fd()) {
            Some(_) => Ok(None),
            None => NamedPipe::new().map(Some),
        };
        let named = match named {
            Ok(named) => named,
            Err(error) => {
                self.error_about(b"process substitution", &file_error(&error));
                return Err(self.abort());
            }
        };
        let mut job = self.new_job(std::rc::Rc::default());
        // In bash an interrupt reaches these commands with the shell.
        let place = (!self.bash).then_some((&mut job, false));
        let loops = if self.bash || self.dash {
            self.loops
        } else {
            0
        };
        match self.spawn(place)? {
            Fork::Child => {
                self.loops = loops;
                drop(own);
                let other = match &named {
                    // It waits until the command opens the name too.
                    Some(pipe) => {
                        let mut end = OpenOptions::new();
                        let end = end.read(!read).write(read).open(pipe.path());
                        match end {
                            Ok(end) => end.into(),
                            // The command ended first, and the name with it. These commands
                            // run all the same, with nobody at the other end.
                            Err(error) if error.kind() == io::ErrorKind::NotFound => other,
                            Err(_) => std::process::exit(1),
                        }
                    }
                    None => other,
                };
                let _ = sys::replace(other.as_raw_fd(), stream);
                drop(other);
                self.levels += 1;
                self.count_from_here(list);
                self.substitutes = true;
                self.finish_child(|shell| shell.list(list, true));
            }
            Fork::Parent(pid) => job.join(pid),
        }
        self.finish_process(job);
        drop(other);
        if let Some(pipe) = named {
            let name = pipe.path().to_string_lossy().into_owned();
            self.ends.push(Substitution::Named(pipe));
            return Ok(name);
        }
        let free = |fd: &i32| sys::access(*fd).is_err();
        let number = (FIRST_END..=LAST_END).rev().find(free);
        let kept = match number {
            Some(number) => sys::replace(own.as_raw_fd(), number).map(|()| number),
            None => sys::duplicate(own.as_raw_fd(), LAST_END)
                .and_then(|number| sys::replace(number, number).map(|()| number)),
        };
        match kept {
            Ok(number) => {
                self.ends.push(Substitution::Open(number));
                Ok(format!("/dev/fd/{number}"))
            }
            Err(error) => {
                self.error_about(b"process substitution", &file_error(&error));
                Err(self.abort())
            }
        }
    }

    /// Before `exec`, leave the names of process substitutions to a process
    /// that removes them after the program. Until then the program has the
    /// other end of its pipe, which is the result. A byte from there says that
    /// no program came, so that the names stay with the shell.
    pub fn hand_over_names(&mut self) -> Flow<Option<File>> {
        if !self.ends.iter().any(Substitution::stays) {
            return Ok(None);
        }
        let (reader, writer) = self.pipe()?;
        let mut job = self.new_job(std::rc::Rc::default());
        let shell = std::process::id();
        if let Fork::Child = self.spawn(Some((&mut job, false)))? {
            // Who reads what the program writes does not wait for this one, so
            // nothing else stays open. No handle of a number closes it later,
            // because the process ends here.
            let _ = sys::replace(reader.as_raw_fd(), 0);
            (1..3).for_each(sys::close);
            close_rest();
            let answer = loop {
                match sys::read(0, &mut [0]) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    answer => break answer,
                }
            };
            if matches!(answer, Ok(0)) {
                for end in &mut self.ends {
                    if let Substitution::Named(pipe) = end {
                        pipe.adopt(shell);
                    }
                }
                self.ends.clear();
            }
            std::process::exit(0);
        }
        let _ = sys::replace(writer.as_raw_fd(), writer.as_raw_fd());
        Ok(Some(File::from(writer)))
    }

    /// A descriptor that reads the text. What does not fit in a pipe is in a file in the other
    /// shells, so that a program can seek in it. In dash, and where no file can be, a process
    /// writes it to a pipe.
    fn here_document(&mut self, text: &Bytes) -> io::Result<File> {
        if text.len() > PIPE_ROOM && !self.dash {
            if let Ok(file) = nameless_file(text) {
                return Ok(file);
            }
        }
        let (reader, mut writer) = io::pipe()?;
        // Nobody reads yet, and a pipe can have less room than most. A process of its own writes
        // what does not fit. It ends with the last reader, and nobody has to wait for it.
        bu_sys::nonblocking(writer.as_fd())?;
        let mut rest = &text[..];
        while !rest.is_empty() {
            match writer.write(rest) {
                Ok(count) => rest = &rest[count..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        if rest.is_empty() {
            return Ok(File::from(OwnedFd::from(reader)));
        }
        let started = self.start_apart(false, |_| {
            // It holds nothing that a reader could wait for, and no reader of its own. No handle
            // of a number closes it later, because the process ends here.
            sys::close(reader.as_raw_fd());
            if sys::replace(writer.as_raw_fd(), 1).is_err() {
                sys::leave(1);
            }
            [0, 2].into_iter().for_each(sys::close);
            close_rest();
            sys::wait_again(1);
            // This fails if the reader ends early.
            let _ = crate::shell::write_all(1, rest);
            sys::leave(0)
        });
        match started {
            Some(_) => Ok(File::from(OwnedFd::from(reader))),
            None => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn report(&self, fd: i32, result: io::Result<()>) -> bool {
        if let Err(error) = &result {
            self.error_about(fd.to_string().as_bytes(), &file_error(error));
        }
        result.is_ok()
    }

    fn open(&self, target: &Target, name: &[u8]) -> io::Result<File> {
        use sys::{O_APPEND, O_CREAT, O_EXCL, O_RDONLY, O_RDWR, O_TRUNC, O_WRONLY};
        if self.restricted && !matches!(target, Target::Read(_)) {
            return Err(io::Error::other("restricted: cannot redirect output"));
        }
        if let Some((kind, host, port)) = remote(name).filter(|_| self.bash) {
            return self.connect(kind, host, port).map(File::from);
        }
        // A name has no NUL, because the input drops them.
        let path = CString::new(name)?;
        let open = |flags| sys::open(&path, flags).map(File::from);
        match target {
            Target::Read(_) => open(O_RDONLY),
            Target::Append(_) | Target::Both { append: true, .. } => {
                open(O_WRONLY | O_APPEND | O_CREAT)
            }
            Target::ReadWrite(_) => open(O_RDWR | O_CREAT),
            Target::Write { clobber: false, .. } | Target::Both { append: false, .. }
                if self.option(Opt::NoClobber) =>
            {
                // Only a regular file is protected, and only if it exists.
                match open(O_WRONLY | O_CREAT | O_EXCL) {
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    result => return result,
                }
                let regular = fs::metadata(OsStr::from_bytes(name)).map_or(true, |m| {
                    let kind = m.file_type();
                    !(kind.is_char_device()
                        || kind.is_block_device()
                        || kind.is_fifo()
                        || kind.is_socket()
                        || kind.is_dir())
                });
                if regular {
                    return Err(io::Error::other("cannot overwrite existing file"));
                }
                open(O_WRONLY)
            }
            _ => open(O_WRONLY | O_CREAT | O_TRUNC),
        }
    }

    /// Connect to a port of a host.
    fn connect(&self, kind: Kind, host: &[u8], port: &[u8]) -> io::Result<OwnedFd> {
        let unknown = |name: &[u8], reason| {
            const EINVAL: i32 = 22;
            self.error_about(name, reason);
            io::Error::from_raw_os_error(EINVAL)
        };
        let protocol: &[u8] = match kind {
            Kind::Datagram => b"udp",
            _ => b"tcp",
        };
        let number = match port {
            b"" => 0,
            _ => bu_inet::service(port, protocol)
                .map_err(|_| unknown(port, "Servname not supported for ai_socktype"))?,
        };
        let addresses = match host {
            b"" => Err(io::ErrorKind::NotFound.into()),
            _ => bu_inet::endpoints(host, number),
        };
        let addresses = addresses.map_err(|error| {
            // Without an answer from a name server, the reason differs.
            let text = file_error(&error);
            let wait = ["Try again", "Temporary failure"].map(|part| text.contains(part));
            let reason = match wait.contains(&true) {
                true => "Temporary failure in name resolution",
                false => "Name or service not known",
            };
            unknown(host, reason)
        })?;
        let mut last = io::Error::from(io::ErrorKind::NotFound);
        for address in addresses {
            // The system can lack a family that the host has an address of.
            let connected = socket::create(address, kind).and_then(|own| {
                socket::set_remote(own.as_fd(), address, None)?;
                Ok(own)
            });
            match connected {
                Ok(own) => return Ok(own),
                // A signal stops the wait, and the caller looks at it.
                Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
                Err(error) => last = error,
            }
        }
        let reason = file_error(&last);
        self.error_text(&[&self.name, &b": connect: "[..], reason.as_bytes(), b"\n"].concat());
        Err(last)
    }

    /// Do the same for a redirection. Where its word has an expansion, bash
    /// names the word, or a descriptor that is not the usual one.
    fn duplicate_as(&mut self, fd: i32, name: &[u8], redirect: &Redirect) -> bool {
        let from = descriptor(name);
        // A descriptor to itself changes nothing, not even if it is closed.
        if self.bash && from == Some(fd) {
            return true;
        }
        if let (true, Target::Duplicate { word, output }) = (self.lenient(), &redirect.target) {
            if let Some(error) = from.and_then(|from| self.unusable(from).err()) {
                let written = expand::written_all(&word.0);
                let subject = match written.strip_suffix(b"-").unwrap_or(&written) {
                    number if number.iter().all(u8::is_ascii_digit) => number.to_vec(),
                    _ if fd != i32::from(*output) => fd.to_string().into(),
                    _ => written,
                };
                self.error_about(&subject, &file_error(&error));
                return false;
            }
        }
        self.duplicate(fd, name)
    }

    /// Whether a script can use a descriptor. To it, the numbers of our own
    /// are closed, but in bash not the copy that keeps what a redirection replaces.
    pub fn unusable(&mut self, from: i32) -> io::Result<()> {
        let terminal = self.terminal.file.as_ref().map(File::as_raw_fd);
        let copied = self.bash && self.saved.iter().any(|saved| saved.copy == Some(from));
        let own = !copied && self.own_descriptors().any(|own| *own == from);
        if terminal == Some(from) || own {
            const EBADF: i32 = 9;
            return Err(io::Error::from_raw_os_error(EBADF));
        }
        sys::access(from).map(drop)
    }

    /// Make a descriptor a copy of the one that `name` gives, or close it.
    pub fn duplicate(&mut self, fd: i32, name: &[u8]) -> bool {
        if name == b"-" {
            let saved = self.save(fd);
            if saved.is_ok() {
                sys::close(fd);
                self.lose_trace(fd);
            }
            return self.report(fd, saved);
        }
        let Some(from) = descriptor(name) else {
            self.error_about(name, "ambiguous redirect");
            return false;
        };
        if let Err(error) = self.unusable(from) {
            self.error_about(name, &file_error(&error));
            return false;
        }
        if from == fd {
            return true;
        }
        let done = self.save(fd).and_then(|()| sys::replace(from, fd));
        self.report(fd, done)
    }

    /// Read from a pipe until `restore`.
    pub fn take_input(&mut self, reader: std::os::fd::OwnedFd) -> bool {
        let done = self.save(0);
        let done = done.and_then(|()| sys::replace(reader.as_raw_fd(), 0));
        self.report(0, done)
    }

    /// Copy a descriptor to a number that no redirection has, as the end of that one would take
    /// it away.
    fn copy_apart(&self, fd: i32) -> io::Result<i32> {
        let mut passed = Vec::new();
        let result = loop {
            match copy(fd) {
                Ok(number) if self.saved.iter().any(|saved| saved.fd == number) => {
                    passed.push(number);
                }
                result => break result,
            }
        };
        passed.into_iter().for_each(sys::close);
        result
    }

    /// Move what the shell itself has at a number that a script names.
    fn make_way(&mut self, fd: i32) -> io::Result<()> {
        if let Some(file) = &mut self.terminal.file {
            if file.as_raw_fd() == fd {
                *file = sys::duplicate_owned(file.as_fd())?.into();
            }
        }
        if self.own_descriptors().any(|own| *own == fd) {
            let number = self.copy_apart(fd)?;
            // Only one of them has it.
            for own in self.own_descriptors().filter(|own| **own == fd) {
                *own = number;
            }
            sys::close(fd);
        }
        Ok(())
    }

    /// Copy a descriptor before it changes.
    pub fn save(&mut self, fd: i32) -> io::Result<()> {
        self.make_way(fd)?;
        let (copy, closes) = match sys::flags(fd) {
            Ok((_, closes)) => (Some(self.copy_apart(fd)?), closes),
            Err(_) => (None, false),
        };
        self.saved.push(Saved {
            fd,
            copy,
            closes,
            traced: false,
        });
        Ok(())
    }

    /// Undo the redirections made since `scope`, the newest first.
    pub fn restore(&mut self, scope: usize) {
        while self.saved.len() > scope {
            let Some(saved) = self.saved.pop() else { break };
            let _ = self.make_way(saved.fd);
            match saved.copy {
                Some(copy) => {
                    let _ = sys::replace(copy, saved.fd);
                    if saved.closes {
                        let _ = bu_sys::launch::inherit(saved.fd, true);
                    }
                    if copy != saved.fd {
                        sys::close(copy);
                    }
                }
                None => sys::close(saved.fd),
            }
        }
    }

    /// Make the redirections since `scope` permanent, for `exec`.
    pub fn keep(&mut self, scope: usize) {
        for saved in self.saved.split_off(scope) {
            if let Some(copy) = saved.copy {
                sys::close(copy);
            }
            self.forget_end(saved.fd);
        }
    }
}

/// The parts of `/dev/tcp/HOST/PORT` or `/dev/udp/HOST/PORT`, which bash
/// connects to and no system has as a file.
fn remote(name: &[u8]) -> Option<(Kind, &[u8], &[u8])> {
    let rest = name.strip_prefix(b"/dev/")?;
    let (kind, rest) = match rest.strip_prefix(b"tcp/") {
        Some(rest) => (Kind::Stream, rest),
        None => (Kind::Datagram, rest.strip_prefix(b"udp/")?),
    };
    let slash = rest.iter().position(|&b| b == b'/')?;
    Some((kind, &rest[..slash], &rest[slash + 1..]))
}

/// Whether opening a name can give a descriptor of this process. Wherever a system has
/// them as files, as in `/dev/fd`, their names are numbers there. So a name without a
/// number leads to one only through a symbolic link.
fn can_name_descriptor(name: &[u8]) -> bool {
    let number = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    let ends = (1..=name.len()).filter(|&end| end == name.len() || name[end] == b'/');
    name.split(|&b| b == b'/').any(number)
        || ends
            .map(|end| Path::new(OsStr::from_bytes(&name[..end])))
            .any(Path::is_symlink)
}

/// The number of a descriptor, which has only digits. One that is too large is
/// that of no open file.
fn descriptor(text: &[u8]) -> Option<i32> {
    let digits = !text.is_empty() && text.iter().all(u8::is_ascii_digit);
    let text = std::str::from_utf8(text).ok().filter(|_| digits)?;
    Some(text.parse().unwrap_or(i32::MAX))
}

/// Copy an open descriptor out of the script's way.
pub fn copy(fd: i32) -> io::Result<i32> {
    // A low `ulimit -n` can leave only the script's own numbers.
    sys::duplicate(fd, sys::FIRST_COPY).or_else(|_| sys::duplicate(fd, 3))
}

/// Close every descriptor from 3 up. Where the system can neither do that nor list them, as
/// without `/proc`, it is each number that one can have, or the first million of them.
fn close_rest() {
    if bu_sys::accounts::session::close_from(3).is_err() {
        let most = sys::limit(sys::Limit::Files).ok().and_then(|[soft, _]| soft);
        let most = most.map_or(1 << 20, |most| most.min(1 << 20)) as i32;
        (3..most).for_each(sys::close);
    }
}

/// A file that has the text, and no name.
fn nameless_file(text: &Bytes) -> io::Result<File> {
    let directory = std::env::temp_dir();
    for attempt in 0.. {
        let name = format!("bu-shell-here-{}-{attempt}", std::process::id());
        let path = directory.join(name);
        let mut options = OpenOptions::new();
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = match options.read(true).write(true).create_new(true).open(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        // The name goes away at once, and the descriptor keeps the file.
        fs::remove_file(&path)?;
        file.write_all(text)?;
        file.rewind()?;
        return Ok(file);
    }
    unreachable!("the loop only ends by returning")
}

#[cfg(test)]
mod tests;
