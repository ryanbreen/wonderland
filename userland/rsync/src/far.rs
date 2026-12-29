//! The other computer: how it is named, how its rsync is started, and which arguments that one gets.
use crate::{
    link::{From, To},
    options::{Delete, Errors, Names, Options, Other},
    say::{Quit, Say},
};
use bu_rsync::plan::can;
use std::{
    fs::File,
    os::fd::OwnedFd,
    process::{Child, Command, Stdio},
};

/// An argument that names something on another computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The user with an `@`, and the host.
    pub host: Vec<u8>,
    pub path: Vec<u8>,
    /// `HOST::MODULE` or `rsync://`.
    pub daemon: bool,
}
/// Read HOST:PATH. A slash ahead of the colon makes it the name of a file here.
pub fn host(arg: &[u8]) -> Option<Place> {
    if arg.len() > 8 && arg[..8].eq_ignore_ascii_case(b"rsync://") {
        return Some(Place { host: Vec::new(), path: arg[8..].to_vec(), daemon: true });
    }
    let user = arg.iter().position(|b| *b == b'@').map_or(0, |at| at + 1);
    let end = match arg.get(user) {
        // The address of a host can have colons of its own.
        Some(b'[') => user + arg[user..].iter().position(|b| *b == b']')? + 1,
        _ => arg.iter().position(|b| *b == b':')?,
    };
    if arg.get(end) != Some(&b':') || arg[..end].contains(&b'/') {
        return None;
    }
    let name: Vec<u8> = arg[..end].iter().filter(|b| !matches!(b, b'[' | b']')).copied().collect();
    let path = &arg[end + 1..];
    let daemon = path.starts_with(b":");
    Some(Place { host: name, path: path.strip_prefix(b":").unwrap_or(path).to_vec(), daemon })
}

/// The arguments of a server.
#[derive(Debug, Default)]
pub struct Arguments {
    /// `--server`, `--sender`, and the letters.
    pub first: Vec<Vec<u8>>,
    pub rest: Vec<Vec<u8>>,
}

/// Whether a client wants its lists in parts.
pub fn wants_parts(o: &Options, pull: bool) -> bool {
    let whole = o.prune || o.delay || matches!(o.delete, Delete::Before | Delete::After);
    o.recursive && o.parts != Some(false) && !(pull && whole)
}

/// What a server at the other end is started with. PULL means that it sends. QUOTE changes a value, or a
/// path if the second argument is true, so that a shell leaves it as it is.
pub fn arguments(o: &Options, pull: bool, paths: &[Vec<u8>], quote: impl Fn(&[u8], bool) -> Vec<u8>) -> Arguments {
    let mut first = vec![b"--server".to_vec()];
    if pull {
        first.push(b"--sender".to_vec());
    }
    let mut letters = String::from("-");
    let mut letter = |yes: bool, letter: char| {
        if yes {
            letters.push(letter);
        }
    };
    let push = !pull;
    letter(o.secluded == Some(true), 's');
    (0..o.verbose).for_each(|_| letter(true, 'v'));
    letter(o.quiet, 'q');
    letter(o.backup, 'b');
    letter(o.update, 'u');
    letter(o.dry, 'n');
    letter(o.links, 'l');
    letter(o.dirs == Some(true) && !o.recursive && !(o.dirs_by_list && (pull || o.delete == Delete::No)), 'd');
    letter(pull && o.copy_links, 'L');
    letter(pull && o.copy_dirlinks, 'k');
    letter(push && o.keep_dirlinks, 'K');
    letter(push && o.prune, 'm');
    letter(push && o.omit_dir_times && !(o.backup && o.backup_dir.is_none()), 'O');
    letter(push && o.omit_link_times, 'J');
    (0..if push { o.fuzzy } else { 0 }).for_each(|_| letter(true, 'y'));
    letter(o.whole == Some(true), 'W');
    letter(o.hard_links, 'H');
    letter(o.owner, 'o');
    letter(o.group, 'g');
    letter(o.devices, 'D');
    letter(o.times, 't');
    (0..o.atimes).for_each(|_| letter(true, 'U'));
    letter(o.perms, 'p');
    letter(push && o.executability && !o.perms, 'E');
    letter(o.acls, 'A');
    (0..o.xattrs).for_each(|_| letter(true, 'X'));
    letter(o.recursive, 'r');
    letter(o.checksum, 'c');
    letter(o.cvs, 'C');
    letter(o.ignore_times, 'I');
    letter(o.is_relative(), 'R');
    (0..o.one_system).for_each(|_| letter(true, 'x'));
    letter(o.sparse, 'S');
    letter(o.compress_letter && matches!(o.compress_choice.as_deref(), None | Some("zlib")), 'z');
    if o.protocol.unwrap_or(32) >= 30 {
        letters.push_str("e.");
        if wants_parts(o, pull) {
            letters.push('i');
        }
        letters.push_str("LsfxCIvu");
    }
    if letters.len() > 1 {
        first.push(letters.into_bytes());
    }

    let mut rest: Vec<Vec<u8>> = Vec::new();
    let flag = |rest: &mut Vec<Vec<u8>>, yes: bool, name: &str| {
        if yes {
            rest.push(name.as_bytes().to_vec());
        }
    };
    let value = |rest: &mut Vec<Vec<u8>>, name: &str, value: Option<Vec<u8>>| {
        if let Some(value) = value {
            rest.push([name.as_bytes(), b"=", &quote(&value, false)].concat());
        }
    };
    let number = |n: Option<i64>| n.map(|n| n.to_string().into_bytes());
    let pair = |rest: &mut Vec<Vec<u8>>, name: &str, value: &Option<Vec<u8>>| {
        if let Some(value) = value {
            rest.extend([name.as_bytes().to_vec(), quote(value, false)]);
        }
    };
    if let Some(iconv) = &o.iconv {
        let theirs = iconv.splitn(2, |b| *b == b',').nth(1).unwrap_or(iconv);
        // What converts the arguments cannot be one of them.
        let list = if o.secluded == Some(true) { &mut first } else { &mut rest };
        value(list, "--iconv", Some(theirs.to_vec()));
    }
    flag(&mut rest, push && !o.recursive && o.dirs == Some(true) && o.delete != Delete::No, "--no-r");
    flag(&mut rest, o.devices && !o.specials, "--no-specials");
    flag(&mut rest, !o.devices && o.specials, "--specials");
    flag(&mut rest, o.list_only && !o.no_dest, "--list-only");
    value(&mut rest, "--compress-level", number(o.compress_level.map(i64::from)));
    if push {
        let format = match () {
            () if o.itemize > 1 => Some("%i%I"),
            () if o.itemize > 0 => Some("%i"),
            () if o.out_format.as_ref().is_some_and(|format| crate::report::has(Some(format), b'o')) => Some("%o"),
            () if o.verbose == 0 && (o.out_format.is_some() || o.info[crate::info::NAME] > 0) => Some("X"),
            () => None,
        };
        value(&mut rest, "--log-format", format.map(|text| text.as_bytes().to_vec()));
    }
    flag(&mut rest, o.errors == Errors::All, "--msgs2stderr");
    flag(&mut rest, o.errors == Errors::Client, "--no-msgs2stderr");
    if let Some(n) = o.block_size {
        rest.push(format!("-B{n}").into_bytes());
    }
    value(&mut rest, "--timeout", number(Some(o.timeout as i64).filter(|n| *n > 0)));
    value(&mut rest, "--bwlimit", number(o.bwlimit.map(|n| n as i64)));
    pair(&mut rest, "--backup-dir", &o.backup_dir);
    value(&mut rest, "--suffix", o.suffix.clone().filter(|suffix| suffix != if o.backup_dir.is_some() { &b""[..] } else { b"~" }));
    value(&mut rest, "--checksum-choice", o.sum_choice.clone().map(String::into_bytes));
    if o.compress > 0 || o.compress_choice.is_some() {
        match o.compress_choice.as_deref() {
            Some("zlibx") => flag(&mut rest, true, "--new-compress"),
            Some("zlib") => flag(&mut rest, true, "--old-compress"),
            name => value(&mut rest, "--compress-choice", name.map(|name| name.as_bytes().to_vec())),
        }
    }
    if pull {
        value(&mut rest, "--skip-compress", o.skip_compress.clone());
    } else {
        value(&mut rest, "--max-delete", number(o.max_delete.map(|n| if n > 0 { n } else { -1 })));
        value(&mut rest, "--min-size", number(o.min_size));
        value(&mut rest, "--max-size", number(o.max_size));
        let when = match o.delete {
            Delete::No => None,
            Delete::Some if o.delete_excluded => None,
            Delete::Some => Some("--delete"),
            Delete::Before => Some("--delete-before"),
            Delete::During => Some("--delete-during"),
            Delete::Delay => Some("--delete-delay"),
            Delete::After => Some("--delete-after"),
        };
        flag(&mut rest, when.is_some(), when.unwrap_or_default());
        flag(&mut rest, o.delete_excluded, "--delete-excluded");
        flag(&mut rest, o.force, "--force");
        flag(&mut rest, o.super_user == Some(true), "--super");
        flag(&mut rest, o.size_only, "--size-only");
        flag(&mut rest, o.stats, "--stats");
    }
    value(&mut rest, "--max-alloc", o.max_alloc.clone());
    flag(&mut rest, o.delete_missing, "--delete-missing-args");
    flag(&mut rest, pull && o.ignore_missing && !o.delete_missing, "--ignore-missing-args");
    if push {
        match o.window {
            0 => {}
            n if n > 0 => value(&mut rest, "--modify-window", number(Some(n))),
            n => rest.push(format!("-@{n}").into_bytes()),
        }
    }
    value(&mut rest, "--checksum-seed", number(o.seed.map(i64::from)));
    if push {
        if !o.inplace {
            pair(&mut rest, "--partial-dir", &o.partial_dir.clone().filter(|dir| !o.delay || dir != crate::options::DELAYED));
        }
        flag(&mut rest, o.partial && o.partial_dir.is_none() && !o.inplace, "--partial");
        flag(&mut rest, o.delay, "--delay-updates");
    }
    flag(&mut rest, o.ignore_errors, "--ignore-errors");
    flag(&mut rest, o.copy_unsafe, "--copy-unsafe-links");
    flag(&mut rest, o.safe_links, "--safe-links");
    flag(&mut rest, o.numeric, "--numeric-ids");
    if push {
        value(&mut rest, "--usermap", Some(o.users.join(&b','))
            .filter(|map| !map.is_empty()));
        value(&mut rest, "--groupmap", Some(o.groups.join(&b',')).filter(|map| !map.is_empty()));
        flag(&mut rest, o.ignore_existing, "--ignore-existing");
        flag(&mut rest, o.existing, "--existing");
        pair(&mut rest, "--temp-dir", &o.temp_dir);
        flag(&mut rest, o.fsync, "--fsync");
        for (name, dir) in o.other.iter().flat_map(|other| o.others.iter().map(|dir| (other.name(), dir))) {
            pair(&mut rest, name, &Some(dir.clone()));
        }
    }
    value(&mut rest, "--info", o.info.told(pull).map(String::into_bytes));
    if o.append > 0 {
        (0..o.append).for_each(|_| flag(&mut rest, true, "--append"));
    } else {
        flag(&mut rest, o.inplace, "--inplace");
    }
    flag(&mut rest, push && o.write_devices, "--write-devices");
    match &o.files_from {
        Some(Names::There(_, name)) => pair(&mut rest, "--files-from", &Some(name.clone())),
        Some(Names::Here(_)) if pull => rest.push(b"--files-from=-".to_vec()),
        _ => {}
    }
    // Names that the client sends have a NUL behind each.
    flag(&mut rest, pull && match o.files_from {
        Some(Names::Here(_)) => true,
        Some(Names::There(..)) => o.from0,
        None => false,
    } || !pull && o.from0 && matches!(o.files_from, Some(Names::There(..))), "--from0");
    flag(&mut rest, o.no_implied && o.is_relative(), "--no-implied-dirs");
    flag(&mut rest, o.remove_source, if o.remove_sent { "--remove-sent-files" } else { "--remove-source-files" });
    flag(&mut rest, push && o.preallocate, "--preallocate");
    flag(&mut rest, pull && o.copy_devices, "--copy-devices");
    flag(&mut rest, o.open_noatime, "--open-noatime");
    flag(&mut rest, push && o.mkpath, "--mkpath");
    // The other side takes the names of a list to be paths.
    let list = matches!((&o.files_from, pull), (Some(Names::Here(_)), true) | (Some(Names::There(..)), _));
    flag(&mut rest, list && !o.is_relative(), "--no-relative");
    rest.extend(o.extra.iter().map(|option| quote(option, false)));
    rest.push(b".".to_vec());
    rest.extend(paths.iter().map(|path| {
        let path = match &path[..] {
            b"" => b".".to_vec(),
            [b'-', ..] => [b"./", &path[..]].concat(),
            path => path.to_vec(),
        };
        quote(&path, true)
    }));
    Arguments { first, rest }
}

/// Put a backslash ahead of what a shell would take for its own. In a PATH a wildcard keeps its meaning.
pub fn quote(text: &[u8], path: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, b) in text.iter().enumerate() {
        let own = match b {
            b'\\' => !(path && text.get(i + 1).is_some_and(|next| b"*?[]".contains(next))),
            b'*' | b'?' | b'[' | b']' => !path,
            b => b" \t!\"#$&'();<>`{|}".contains(b),
        };
        if own {
            out.push(b'\\');
        }
        out.push(*b);
    }
    out
}

/// The words of a command, with quotes. A quote in a word that such quotes hold is written twice.
fn words(command: &[u8]) -> Result<Vec<Vec<u8>>, Quit> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut held = None;
    let mut rest = command.iter().peekable();
    while let Some(b) = rest.next() {
        match (held, b) {
            (Some(quote), b) if *b == quote => {
                if rest.peek() == Some(&b) {
                    rest.next();
                    word.get_or_insert_default().push(quote);
                } else {
                    held = None;
                }
            }
            (None, b'\'' | b'"') => {
                held = Some(*b);
                word.get_or_insert_default();
            }
            (None, b' ') => words.extend(word.take()),
            (_, b) => word.get_or_insert_default().push(*b),
        }
    }
    if held.is_some() {
        let text = format!("Missing trailing-{} in remote-shell command.", if held == Some(b'"') { "\"" } else { "'" });
        return Err(Quit::saying(1, "main.c(547)", text));
    }
    words.extend(word);
    Ok(words)
}

/// Start the program at the other end, and give the streams from and to it.
pub fn start(o: &Options, place: &Place, args: &Arguments, role: &str, say: &Say) -> Result<(Child, To, From), Quit> {
    let shell = o.rsh.clone().or_else(|| {
        std::env::var_os("RSYNC_RSH").map(std::os::unix::ffi::OsStringExt::into_vec).filter(|shell: &Vec<u8>| !shell.is_empty())
    });
    let mut command = words(&shell.unwrap_or_else(|| b"ssh".to_vec()))?;
    let (user, host) = match place.host.iter().rposition(|b| *b == b'@') {
        Some(at) => (Some(&place.host[..at]), &place.host[at + 1..]),
        None => (None, &place.host[..]),
    };
    let is_ssh = command.first().is_some_and(|name| name == b"ssh" || name.ends_with(b"/ssh"));
    if is_ssh && matches!(o.family, 4 | 6) {
        command.push(vec![b'-', b'0' + o.family]);
    }
    if let Some(user) = user {
        command.extend([b"-l".to_vec(), user.to_vec()]);
    }
    command.push(host.to_vec());
    command.push(o.rsync_path.clone().unwrap_or_else(|| b"rsync".to_vec()));
    command.extend(args.first.iter().cloned());
    if o.secluded != Some(true) {
        command.extend(args.rest.iter().cloned());
    }
    if o.verbose > 1 {
        let show = |words: &[Vec<u8>]| {
            let mut line = Vec::new();
            for word in words {
                let quoted = !word.iter().all(|b| b.is_ascii_alphanumeric() || b"+,-./=@_".contains(b));
                line.extend_from_slice(if quoted { b" \"" } else { b" " });
                line.extend_from_slice(&say.name(word));
                line.extend_from_slice(if quoted { b"\"" } else { b"" });
            }
            line
        };
        // The number leaves the shell and the host out.
        let count = command.len();
        let line = [b"opening connection using:", &show(&command)[..], format!("  ({count} args)\n").as_bytes()].concat();
        say.show(&line);
        crate::begin::tell_charset(o, role, say);
        if o.secluded == Some(true) {
            let count = format!("  ({} args)\n", args.rest.len());
            say.show(&[b"protected args:", &show(&args.rest)[..], count.as_bytes()].concat());
        }
    }
    say.flush();
    let mut child = Command::new(bu_sys::os_str(&command[0]));
    child.args(command[1..].iter().map(|arg| bu_sys::os_str(arg)));
    let mut child = child.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| {
        let name = crate::say::Shown(&command[0]).to_string();
        let (reason, number) = (bu_sys::errno::reason(&e), e.raw_os_error().unwrap_or(0));
        say.end(role, &Quit::saying(14, "pipe.c(85)", format!("rsync: [{role}] Failed to exec {name}: {reason} ({number})")));
        let text = format!("rsync: connection unexpectedly closed (0 bytes received so far) [{role}]");
        Quit::saying(14, crate::link::LOST, text)
    })?;
    let ends = child.stdin.take().zip(child.stdout.take());
    let (to, from) = ends.ok_or_else(|| Quit::new(14, "pipe.c(85)"))?;
    Ok((child, To::File(File::from(OwnedFd::from(to))), From::File(File::from(OwnedFd::from(from)))))
}

/// The flags of the server that a client's letters ask for.
pub fn answers(o: &Options) -> u32 {
    let letters = o.letters.as_deref().unwrap_or_default();
    let parts = o.recursive && !o.prune && !o.delay && !matches!(o.delete, Delete::Before | Delete::After);
    let known = [
        ('i', if parts { can::PARTS } else { 0 }), ('f', can::SAFE_LIST), ('x', can::LINK_XATTRS), ('C', can::SEED_FIRST),
        ('I', can::FORTY), ('v', can::NAMES), ('u', can::ID0),
    ];
    let asked = known.iter().filter(|(letter, _)| letters.contains(*letter));
    asked.fold(can::LINK_TIMES | can::FOUR, |all, (_, bit)| all | bit)
}

#[cfg(test)]
mod tests {
    use super::{arguments, host, quote, words, Place};
    use crate::options::Options;

    #[test]
    fn hosts_and_paths() {
        let place = |host: &[u8], path: &[u8], daemon| Some(Place { host: host.into(), path: path.into(), daemon });
        for (arg, wanted) in [
            (&b"h:a b"[..], place(b"h", b"a b", false)), (b"u@h:", place(b"u@h", b"", false)),
            (b"[::1]:d", place(b"::1", b"d", false)), (b"u@[::1]:d", place(b"u@::1", b"d", false)),
            (b":x", place(b"", b"x", false)), (b"h::m/x", place(b"h", b"m/x", true)), (b"./a:b", None), (b"/a:b", None),
            (b"ab", None),
        ] {
            assert_eq!(host(arg), wanted, "{arg:?}");
        }
        assert_eq!(words(b"ssh  -p '2 2' \"a\"\"b\"").unwrap(), [&b"ssh"[..], b"-p", b"2 2", b"a\"b"]);
        assert!(words(b"ssh 'x").is_err());
    }
    /// What rsync 3.5.0 starts the other end with.
    #[test]
    fn the_arguments_of_a_server() {
        for (line, pull, wanted) in [
            ("-avvbdlLHkKpEAXogtUUOJSnWxxCIzcumsy -R x", false, "--server -svvbunlKmJyWHogDtUUpAXrcCIRxxSze.iLsfxCIvu . d"),
            ("-avvbdlLHkKpEAXogtUUOJSnWxxCIzcumsy -R x", true, "--server --sender -svvbunlLkWHogDtUUpAXrcCIRxxSze.LsfxCIvu . d"),
            ("-dO -E -l -R -c -b x", false, "--server -bldEcRe.LsfxCIvu . d"),
            ("-d --delete x", false, "--server -de.LsfxCIvu --no-r --delete . d"),
            ("-qzdO x", false, "--server -qdOze.LsfxCIvu . d"),
            ("-r --protocol=29 --stats x", false, "--server -r --stats . d"),
            ("-rv --info=name0,stats3 x", false, "--server -vre.iLsfxCIvu --info=NAME0,STATS3 . d"),
            ("-rP --info=flist0 x", false, "--server -re.iLsfxCIvu --log-format=X --partial . d"),
            ("-r --info=progress2 x", false, "--server -re.iLsfxCIvu . d"),
            ("-r --files-from=/dev/null x", true, "--server --sender -rRe.iLsfxCIvu --files-from=- --from0 . d"),
            ("-r --partial --append-verify --devices x", false, "--server -Dre.iLsfxCIvu --no-specials --append --append . d"),
            ("-r --delay-updates --delete-delay --delete-excluded --partial-dir=pp x", false,
             "--server -re.iLsfxCIvu --delete-delay --delete-excluded --partial-dir pp --delay-updates . d"),
        ] {
            let o = Options::read(line.split(' ').map(|arg| arg.as_bytes().to_vec())).unwrap();
            let args = arguments(&o, pull, &[b"d".to_vec()], quote);
            let all: Vec<String> =
                args.first.iter().chain(&args.rest).map(|arg| String::from_utf8_lossy(arg).into_owned()).collect();
            assert_eq!(all.join(" "), wanted, "{line}");
        }
        assert_eq!(quote(b"a b*$'\\?\\n", true), b"a\\ b*\\$\\'\\?\\\\n");
        assert_eq!(quote(b"a*~", false), b"a\\*~");
    }
}
