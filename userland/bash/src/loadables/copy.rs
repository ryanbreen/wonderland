//! `cat`, `head`, and `tee`.
use super::{fail, failed, has, is_stop, options, reason, stopped, tell};
use bu_shell::loadable::{
    finish, ignore_interrupt, loadable, open, put, take, Bytes, Flow, Loadable, Shell,
};
use bu_sys::shell::{seek_back, O_APPEND, O_CREAT, O_RDONLY, O_TRUNC, O_WRONLY};
use std::os::fd::{AsRawFd, OwnedFd};

/// So much is read at once.
const ROOM: usize = 1 << 16;

pub const CAT: Loadable = loadable(
    "cat",
    cat,
    "cat [-] [file ...]",
    "Print files one after another.",
    "Without a FILE, and for a FILE that is -, this reads standard input. There are\n\
     no options.\n\n\
     Exit status:\n\
     That of the last FILE that could be opened: 0, or 1 after an error. If none\n\
     could be, 1.\n",
)
.plain();

fn cat(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let input = [b"-".to_vec()];
    let files = if args.len() > 1 { &args[1..] } else { &input };
    let mut status = 1;
    let mut room = vec![0; ROOM];
    for file in files {
        let own: OwnedFd;
        let (from, name) = if file == b"-" {
            (0, &b"standard input"[..])
        } else {
            match open(shell, file, O_RDONLY)? {
                Ok(opened) => own = opened,
                Err(error) if is_stop(&error) => return Ok(stopped(shell)),
                Err(error) => {
                    let reason = reason(&error);
                    tell(
                        shell,
                        &[b"cat: cannot open ", file, b": ", reason.as_bytes()],
                    );
                    continue;
                }
            }
            (own.as_raw_fd(), &file[..])
        };
        status = 0;
        loop {
            let count = match take(shell, from, &mut room)? {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if is_stop(&error) => return Ok(stopped(shell)),
                Err(error) => {
                    let reason = reason(&error);
                    tell(
                        shell,
                        &[b"cat: read error:  ", name, b": ", reason.as_bytes()],
                    );
                    status = 1;
                    break;
                }
            };
            if let Err(error) = put(shell, &room[..count], 1)? {
                if shell.traps.interrupting_work().is_some() {
                    return Ok(stopped(shell));
                }
                tell(shell, &[b"cat: write error: ", reason(&error).as_bytes()]);
                return Ok(1);
            }
        }
    }
    Ok(status)
}

pub const HEAD: Loadable = loadable(
    "head",
    head,
    "head [-n num] [file ...]",
    "Print the first lines of files.",
    "Without a FILE, this reads standard input, and nothing behind the last line that\n\
     it prints. A line with the name comes before each of several files.\n\n\
     Options:\n\
    \x20 -n NUM  Print so many lines, 10 without this option. -NUM means the same\n\n\
     Exit status:\n\
     0, also if a FILE is not there, or not 0 after a wrong option or a failed\n\
     write.\n",
);

fn head(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-n num] [file ...]";
    // An option of digits alone is a number of lines.
    let mut words = args.to_vec();
    let mut place = 1;
    while let Some(word) = words.get_mut(place) {
        if word.len() < 2 || word[0] != b'-' || word == b"--" {
            break;
        }
        if word[1].is_ascii_digit() {
            word.insert(1, b'n');
        }
        place += if word == b"-n" { 2 } else { 1 };
    }
    let (options, files) = options!(shell, &words, b"n:", LINE);
    let mut most = 10;
    for (_, text) in options {
        let trimmed = text.trim_ascii_start();
        let trimmed = trimmed.strip_prefix(b"+").unwrap_or(trimmed);
        let digits = trimmed.iter().take_while(|b| b.is_ascii_digit()).count();
        let number = std::str::from_utf8(&trimmed[..digits]).ok();
        let number = number.and_then(|text| text.parse::<i64>().ok());
        let Some(number) = number.filter(|&n| n > 0 && n < i64::MAX) else {
            fail(shell, &[b"head: bad line count: ", text]);
            return Ok(2);
        };
        most = number;
    }
    if files.is_empty() {
        return first_lines(shell, 0, most, true);
    }
    let mut shown = false;
    for file in files {
        let own = match open(shell, file, O_RDONLY)? {
            Ok(own) => own,
            Err(error) if is_stop(&error) => return Ok(stopped(shell)),
            Err(error) => {
                failed(shell, &[b"head: ", file], &error);
                continue;
            }
        };
        if files.len() > 1 {
            let start: &[u8] = if shown { b"\n==> " } else { b"==> " };
            let result = put(shell, &[start, file, b" <==\n"].concat(), 1)?;
            if result.is_err() {
                return Ok(finish(shell, b"head", result));
            }
            shown = true;
        }
        let status = first_lines(shell, own.as_raw_fd(), most, false)?;
        if status != 0 {
            return Ok(status);
        }
    }
    Ok(0)
}

/// Print lines. From a file that others read on, nothing more than those is taken.
fn first_lines(shell: &mut Shell, from: i32, mut left: i64, shared: bool) -> Flow<i32> {
    let seeks = !shared || seek_back(from, 0).is_ok();
    let mut room = vec![0; if seeks { ROOM } else { 1 }];
    let mut text = Vec::new();
    while left > 0 {
        let count = match take(shell, from, &mut room)? {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if is_stop(&error) => return Ok(stopped(shell)),
            // As in the original, a directory and a closed input have no lines.
            Err(_) => break,
        };
        let mut end = count;
        for (i, _) in room[..count]
            .iter()
            .enumerate()
            .filter(|(_, &b)| b == b'\n')
        {
            left -= 1;
            if left == 0 {
                end = i + 1;
                break;
            }
        }
        if shared && end < count {
            // It could seek before.
            let _ = seek_back(from, count - end);
        }
        text.extend_from_slice(&room[..end]);
        if seeks || room[0] == b'\n' || text.len() == ROOM {
            let result = put(shell, &text, 1)?;
            if result.is_err() {
                return Ok(finish(shell, b"head", result));
            }
            text.clear();
        }
    }
    let result = put(shell, &text, 1)?;
    Ok(finish(shell, b"head", result))
}

pub const TEE: Loadable = loadable(
    "tee",
    tee,
    "tee [-ai] [file ...]",
    "Copy standard input to standard output and to files.",
    "Options:\n\
    \x20 -a  Add to the files instead of writing over them\n\
    \x20 -i  Ignore the interrupt key\n\n\
     Exit status:\n\
     0, or 1 if a file could not be opened or written.\n",
);

fn tee(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (options, files) = options!(shell, args, b"ai", "[-ai] [file ...]");
    let mut status = 0;
    let how = if has(&options, b'a') {
        O_APPEND
    } else {
        O_TRUNC
    };
    let mut to: Vec<(Option<OwnedFd>, &[u8])> = vec![(None, b"stdout")];
    for file in files {
        match open(shell, file, O_WRONLY | O_CREAT | how)? {
            Ok(own) => to.push((Some(own), file)),
            Err(error) if is_stop(&error) => return Ok(stopped(shell)),
            Err(error) => status = failed(shell, &[b"tee: ", file, b": cannot open"], &error),
        }
    }
    if !has(&options, b'i') {
        return spread(shell, to, status);
    }
    ignore_interrupt(shell, true);
    let result = spread(shell, to, status);
    ignore_interrupt(shell, false);
    result
}

fn spread(shell: &mut Shell, mut to: Vec<(Option<OwnedFd>, &[u8])>, first: i32) -> Flow<i32> {
    let mut status = first;
    let mut room = vec![0; ROOM];
    while !to.is_empty() {
        let count = match take(shell, 0, &mut room)? {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if is_stop(&error) => return Ok(stopped(shell)),
            Err(error) => {
                failed(shell, &[b"tee: read error"], &error);
                break;
            }
        };
        let mut place = 0;
        while let Some((file, name)) = to.get(place) {
            let number = file.as_ref().map_or(1, AsRawFd::as_raw_fd);
            let Err(error) = put(shell, &room[..count], number)? else {
                place += 1;
                continue;
            };
            if shell.traps.interrupting_work().is_some() {
                return Ok(stopped(shell));
            }
            // The others still get the text.
            let name = [b"tee: ", *name].concat();
            shell.error_about(&name, &bu_diag::write_error(&error));
            status = 1;
            to.remove(place);
        }
    }
    Ok(status)
}
