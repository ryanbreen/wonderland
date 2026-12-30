//! `accept`: one connection that comes to a port.
use super::{fail, failed, options, stopped, value};
use bu_shell::loadable::{
    give, is_free, loadable, number, unset, usage, Bytes, Flow, Loadable, Shell,
};
use bu_sys::{
    screen::poll_input,
    socket::{self, Kind, Setting},
};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

pub const ACCEPT: Loadable = loadable(
    "accept",
    accept,
    "accept [-b address] [-t timeout] [-v varname] [-r addrvar ] port",
    "Wait for a connection to a port of this machine.",
    "The variable ACCEPT_FD gets the number of a descriptor that reads from it and\n\
     writes to it. Programs of the shell get the descriptor too. To end the connection,\n\
     close it with: exec {ACCEPT_FD}>&-\n\n\
     Options:\n\
    \x20 -b ADDRESS  Take connections only at this IPv4 address of the machine\n\
    \x20 -r NAME     Give this variable the address where the connection comes from\n\
    \x20 -t SECONDS  Wait no longer, and unset the variables then\n\
    \x20 -v NAME     Use this variable instead of ACCEPT_FD, and another one than for -r\n\n\
     Exit status:\n\
     0, or not 0 if no connection came, or an option or the port is wrong.\n",
);

fn accept(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-b address] [-t timeout] [-v varname] [-r addrvar ] port";
    let (options, words) = options!(shell, args, b"b:t:v:r:", LINE);
    let mut limit = None;
    if let Some(text) = value(&options, b't') {
        limit = seconds(text);
        if limit.is_none() {
            let reason = b": invalid timeout specification";
            return Ok(fail(shell, &[b"accept: ", text, reason]));
        }
    }
    let Some(word) = words.first() else {
        return Ok(usage(shell, "accept", LINE));
    };
    let port = number(word).and_then(|port| u16::try_from(port).ok());
    let Some(port) = port else {
        return Ok(fail(shell, &[b"accept: ", word, b": invalid port number"]));
    };
    let mut address = Ipv4Addr::UNSPECIFIED;
    if let Some(text) = value(&options, b'b') {
        let own = std::str::from_utf8(text)
            .ok()
            .and_then(|text| text.parse().ok());
        let Some(own) = own else {
            return Ok(fail(shell, &[b"accept: invalid address: ", text]));
        };
        address = own;
    }
    let name = value(&options, b'v').unwrap_or(b"ACCEPT_FD");
    let remote = value(&options, b'r');
    // Before a connection, which would be lost.
    for name in [Some(name), remote].into_iter().flatten() {
        if !is_free(shell, "accept", name) {
            return Ok(1);
        }
    }
    if let Some(remote) = remote.filter(|&remote| remote == name) {
        let reason = b": the descriptor and the address need two variables";
        return Ok(fail(shell, &[b"accept: ", remote, reason]));
    }
    let listener = match listen(SocketAddr::from((address, port))) {
        Ok(listener) => listener,
        Err((what, error)) => return Ok(failed(shell, &[b"accept: ", what], &error)),
    };
    let end = limit.map(|limit| Instant::now().checked_add(limit));
    const LONGEST: Duration = Duration::from_secs(1);
    let (stream, from) = loop {
        if shell.traps.ending_work().is_some() {
            return Ok(stopped(shell));
        }
        if shell.traps.waiting().next().is_some() {
            // The same number on all systems.
            const EINTR: i32 = 4;
            let error = io::Error::from_raw_os_error(EINTR);
            for name in [Some(name), remote].into_iter().flatten() {
                unset(shell, "accept", name)?;
            }
            return Ok(failed(shell, &[b"accept: select failure"], &error));
        }
        let left = end
            .flatten()
            .map(|end| end.saturating_duration_since(Instant::now()));
        let wait = left.map_or(LONGEST, |left| left.min(LONGEST));
        match poll_input(Some(listener.as_fd()), wait) {
            Ok(false) if left.is_some_and(|left| left <= wait) => {
                for name in [Some(name), remote].into_iter().flatten() {
                    unset(shell, "accept", name)?;
                }
                return Ok(1);
            }
            Ok(true) => {}
            Err(error) if error.kind() != io::ErrorKind::Interrupted => {
                return Ok(failed(shell, &[b"accept: select failure"], &error));
            }
            _ => continue,
        }
        match listener.accept() {
            Ok(done) => break done,
            // It went away again.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Ok(failed(shell, &[b"accept: client accept failure"], &error)),
        }
    };
    let given = stream
        .set_nonblocking(false)
        .and_then(|()| give(OwnedFd::from(stream)));
    let given = match given {
        Ok(given) => given,
        Err(error) => return Ok(failed(shell, &[b"accept"], &error)),
    };
    let from = from.ip().to_string();
    let texts = [(remote, from), (Some(name), given.to_string())];
    for (name, text) in texts {
        let Some(name) = name else { continue };
        let done = shell.try_assign(name, text.into());
        if !matches!(done, Ok(true)) {
            // Nobody else would know of it.
            bu_sys::shell::close(given);
            return done.map(|_| 1);
        }
    }
    Ok(0)
}

/// A listener that does not wait, or what failed.
fn listen(address: SocketAddr) -> Result<TcpListener, (&'static [u8], io::Error)> {
    let own = socket::create(address, Kind::Stream);
    let own = own.map_err(|error| (&b"cannot create socket"[..], error))?;
    // A port whose last connection ended a moment ago is free too.
    let set = socket::set(own.as_fd(), Setting::ReuseAddress, 1);
    let bound = set.and_then(|()| socket::set_local(own.as_fd(), address));
    bound.map_err(|error| (&b"socket bind failure"[..], error))?;
    let ready = socket::set_listening(own.as_fd(), 1).and_then(|()| {
        let listener = TcpListener::from(own);
        listener.set_nonblocking(true)?;
        Ok(listener)
    });
    ready.map_err(|error| (&b"listen failure"[..], error))
}

/// A time with at most one point and only digits else.
fn seconds(text: &[u8]) -> Option<Duration> {
    let text = std::str::from_utf8(text).ok()?;
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    if [whole, part].concat().bytes().any(|b| !b.is_ascii_digit()) {
        return None;
    }
    let seconds = format!("0{whole}.{part}0").parse().ok()?;
    Some(Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX))
}
