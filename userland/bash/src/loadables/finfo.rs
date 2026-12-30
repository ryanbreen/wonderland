//! `finfo` and `fdflags`.
use super::{
    fail, failed, has, options, reason,
    stat::{status, symbolic},
    tell, value,
};
use bu_shell::loadable::{loadable, usage, write_out, Bytes, Flow, Loadable, Shell};
use bu_sys::{
    accounts::Table,
    shell::{flags, set_flags, STATUS_FLAGS},
    Status,
};

pub const FINFO: Loadable = loadable(
    "finfo",
    finfo,
    "finfo [-acdgiflmnopsuACGMPU] file [file...]",
    "Print what the system knows of files.",
    "Without an option, this prints all in some lines. A FILE that is a symbolic link\n\
     is not followed. Of several options, only one counts.\n\n\
     Options:\n\
    \x20 -a, -A   The time of the last use, in seconds or in words\n\
    \x20 -c, -C   The time of the last change of the status\n\
    \x20 -d       The device\n\
    \x20 -f       The device and the number of the file\n\
    \x20 -g, -G   The group, as a number or by name\n\
    \x20 -i       The number of the file\n\
    \x20 -l       What a symbolic link names\n\
    \x20 -m, -M   The time of the last change of the contents\n\
    \x20 -n       The number of the links\n\
    \x20 -o       The permissions in octal digits\n\
    \x20 -P MASK  Those of the octal MASK\n\
    \x20 -p       The permissions in letters\n\
    \x20 -s       The size\n\
    \x20 -u, -U   The owner, as a number or by name\n\n\
     Exit status:\n\
     0, or 1 if the last FILE is not there or an option is wrong.\n",
)
.plain();

fn finfo(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-acdgiflmnopsuACGMPU] file [file...]";
    const KNOWN: &[u8] = b"acdgiflmnopsuACGMU";
    let (mut asked, mut mask) = (Vec::new(), None);
    let mut rest = &args[1..];
    while let Some(group) = rest.first().and_then(|word| word.strip_prefix(b"-")) {
        if group.is_empty() {
            break;
        }
        rest = &rest[1..];
        if group == b"-" {
            break;
        }
        for (i, letter) in group.iter().enumerate() {
            if *letter == b'P' {
                let mut own = &group[i + 1..];
                if own.is_empty() {
                    let Some((next, after)) = rest.split_first() else {
                        tell(shell, &[b"finfo: option requires an argument -- P"]);
                        usage(shell, "finfo", LINE);
                        return Ok(1);
                    };
                    (own, rest) = (next, after);
                }
                let own = std::str::from_utf8(own).ok();
                let own = own.and_then(|own| u32::from_str_radix(own, 8).ok());
                mask = Some(own.unwrap_or(0));
                break;
            }
            if !KNOWN.contains(letter) {
                tell(shell, &[b"finfo: illegal option -- ", &[*letter]]);
                usage(shell, "finfo", LINE);
                return Ok(1);
            }
            asked.push(*letter);
        }
    }
    if rest.is_empty() {
        usage(shell, "finfo", LINE);
        return Ok(1);
    }
    let mut result = 0;
    for name in rest {
        let status = match name.strip_prefix(b"/dev/fd/") {
            // The file of a number, and not the link that the system may have there.
            Some(_) => status(name, false),
            None => status(name, true),
        };
        let status = match status {
            Ok(status) => status,
            Err(error) => {
                result = failed(shell, &[b"finfo: ", name, b": cannot stat"], &error);
                continue;
            }
        };
        result = 0;
        let text = if asked.is_empty() && mask.is_none() {
            all(shell, &status)
        } else {
            let text = match one(shell, name, &status, &asked, mask) {
                Ok(text) => text,
                Err(error) => {
                    tell(shell, &[b"finfo: ", reason(&error).as_bytes()]);
                    continue;
                }
            };
            [&text[..], b"\n"].concat()
        };
        if write_out(shell, b"finfo", &text)? != 0 {
            return Ok(1);
        }
    }
    Ok(result)
}

fn name_of(table: Table, id: u32) -> Bytes {
    table.name_of(id).unwrap_or_else(|| b"unknown".to_vec())
}

fn time(shell: &Shell, seconds: i64) -> Bytes {
    shell.format_time(seconds, b"%a %b %e %H:%M:%S %Y")
}

/// What the strongest of the options asks for. A capital letter asks for words, whatever letter
/// it is.
fn one(
    shell: &Shell,
    name: &[u8],
    status: &Status,
    asked: &[u8],
    mask: Option<u32>,
) -> std::io::Result<Bytes> {
    let words = asked.iter().any(u8::is_ascii_uppercase);
    let has = |letter: u8| asked.iter().any(|own| own.to_ascii_lowercase() == letter);
    let number = |n: String| Ok(n.into_bytes());
    let moment = |seconds: i64| {
        if words {
            Ok(time(shell, seconds))
        } else {
            number(seconds.to_string())
        }
    };
    if has(b'a') {
        moment(status.st_atime)
    } else if has(b'm') {
        moment(status.st_mtime)
    } else if has(b'c') {
        moment(status.st_ctime)
    } else if has(b'd') {
        number(status.st_dev.to_string())
    } else if has(b'i') {
        number(status.st_ino.to_string())
    } else if has(b'f') {
        number(format!("{}:{}", status.st_dev, status.st_ino))
    } else if has(b'n') {
        number(status.st_nlink.to_string())
    } else if has(b'l') {
        let link = std::fs::read_link(super::path(name))?;
        Ok(link.into_os_string().into_encoded_bytes())
    } else if has(b'p') {
        number(symbolic(status.st_mode, true))
    } else if has(b'o') {
        number(format!("{:o}", status.st_mode & 0o6777))
    } else if let Some(mask) = mask {
        number(format!("{:o}", status.st_mode & 0o7777 & mask))
    } else if has(b'u') {
        if words {
            Ok(name_of(Table::Users, status.st_uid))
        } else {
            number(status.st_uid.to_string())
        }
    } else if has(b'g') {
        if words {
            Ok(name_of(Table::Groups, status.st_gid))
        } else {
            number(status.st_gid.to_string())
        }
    } else {
        number(status.st_size.to_string())
    }
}

fn all(shell: &Shell, status: &Status) -> Bytes {
    let kind = match status.st_mode & bu_sys::S_IFMT {
        bu_sys::S_IFDIR => "S_IFDIR ",
        bu_sys::S_IFLNK => "S_IFLNK ",
        bu_sys::S_IFIFO => "S_IFIFO ",
        bu_sys::S_IFCHR => "S_IFCHR ",
        bu_sys::S_IFBLK => "S_IFBLK ",
        bu_sys::S_IFSOCK => "S_IFSOCK ",
        bu_sys::S_IFREG => "S_IFREG ",
        _ => "",
    };
    let device = status.st_rdev;
    let (major, minor) = (::stat::major(device), ::stat::minor(device));
    let mut text = format!(
        "Device (major/minor): {device} ({major}/{minor})\nInode: {}\nMode: ({:o}) {kind}{}\n\
         Link count: {}\nUid of owner: {} (",
        status.st_ino,
        status.st_mode,
        symbolic(status.st_mode, false),
        status.st_nlink,
        status.st_uid,
    )
    .into_bytes();
    text.extend(name_of(Table::Users, status.st_uid));
    text.extend(format!(")\nGid of owner: {} (", status.st_gid).bytes());
    text.extend(name_of(Table::Groups, status.st_gid));
    text.extend(format!(")\nDevice type: {device}\nFile size: {}\n", status.st_size).bytes());
    for (what, seconds) in [
        ("access", status.st_atime),
        ("modify", status.st_mtime),
        ("status change", status.st_ctime),
    ] {
        text.extend(format!("File last {what} time: ").bytes());
        text.extend(time(shell, seconds));
        text.push(b'\n');
    }
    text
}

pub const FDFLAGS: Loadable = loadable(
    "fdflags",
    fdflags,
    "fdflags [-v] [-s flags_string] [fd ...]",
    "Print or change the flags of open descriptors.",
    "Without an FD, this prints those of every one that is open. The names are those\n\
     of the options of open(2) in small letters, such as append and nonblock, and\n\
     cloexec, for one that programs do not get.\n\n\
     Options:\n\
    \x20 -s FLAGS  Turn flags on or off: names behind a plus or a minus sign, with\n\
    \x20           commas between them\n\
    \x20 -v        Print each flag, with its sign\n\n\
     Exit status:\n\
     0, or 1 if an FD is no number.\n",
);

fn fdflags(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (options, words) = options!(shell, args, b"s:v", "[-v] [-s flags_string] [fd ...]");
    let changes = value(&options, b's');
    let mut numbers = Vec::new();
    let mut result = 0;
    for word in words {
        let digits = !word.is_empty() && word.iter().all(u8::is_ascii_digit);
        let number = std::str::from_utf8(word).ok().filter(|_| digits);
        match number.and_then(|text| text.parse::<i32>().ok()) {
            Some(number) => numbers.push(number),
            None => result = fail(shell, &[b"fdflags: ", word, b": invalid file descriptor"]),
        }
    }
    if words.is_empty() && changes.is_none() {
        let most = bu_sys::shell::most_open().min(1 << 16) as i32;
        numbers = (0..most).filter(|&fd| shell.unusable(fd).is_ok()).collect();
    }
    let mut text = String::new();
    for number in numbers {
        let found = shell.unusable(number).and_then(|()| flags(number));
        let (now, closes) = match found {
            Ok(found) => found,
            Err(error) => {
                write_out(shell, b"fdflags", std::mem::take(&mut text).as_bytes())?;
                let number = number.to_string();
                let subject = [&b"fdflags: can't get status for fd "[..], number.as_bytes()];
                failed(shell, &subject, &error);
                continue;
            }
        };
        if let Some(changes) = changes {
            change(shell, number, changes, now, closes);
            continue;
        }
        let verbose = has(&options, b'v');
        let mut names = Vec::new();
        let own = STATUS_FLAGS.iter();
        let own = own.map(|(name, bits)| (*name, now & bits == *bits));
        for (name, on) in own.chain([("cloexec", closes)]) {
            if verbose {
                names.push(format!("{}{name}", if on { '+' } else { '-' }));
            } else if on {
                names.push(name.to_owned());
            }
        }
        text += &format!("{number}:{}\n", names.join(","));
    }
    Ok(write_out(shell, b"fdflags", text.as_bytes())?.max(result))
}

/// Set the flags that have a sign.
fn change(shell: &Shell, number: i32, changes: &[u8], now: i32, closes: bool) {
    let (mut next, mut close) = (now, closes);
    for word in changes.split(|&b| b == b',') {
        let (on, name) = match word {
            [b'+', name @ ..] => (true, name),
            [b'-', name @ ..] => (false, name),
            _ => {
                let known = STATUS_FLAGS.iter().any(|(own, _)| own.as_bytes() == word);
                if !known && word != b"cloexec" && !word.is_empty() {
                    fail(shell, &[b"fdflags: invalid flag `", word, b"'"]);
                }
                continue;
            }
        };
        if name == b"cloexec" {
            close = on;
        } else if let Some((_, bits)) = STATUS_FLAGS.iter().find(|(own, _)| own.as_bytes() == name)
        {
            next = if on { next | bits } else { next & !bits };
        } else {
            fail(shell, &[b"fdflags: invalid flag `", name, b"'"]);
        }
    }
    let name = number.to_string();
    if next != now {
        if let Err(error) = set_flags(number, next) {
            let subject = [&b"fdflags: can't set status for fd "[..], name.as_bytes()];
            failed(shell, &subject, &error);
        }
    }
    if close != closes {
        if let Err(error) = bu_sys::launch::inherit(number, close) {
            let subject = [&b"fdflags: can't set status for fd "[..], name.as_bytes()];
            failed(shell, &subject, &error);
        }
    }
}
