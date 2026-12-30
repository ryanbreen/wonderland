//! The names that a system has: hosts, manual pages, processes, services, and more. They are read
//! from files each time. A file that is not there, or too large to be one that people write, gives
//! no names. A caller that must not wait for a dead disk runs these in a process of their own.
use crate::Bytes;
use std::{
    ffi::OsStr,
    fs,
    io::Read,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// The most of a file that counts.
const MOST: u64 = 4 << 20;
/// How deep files can include others.
const DEPTH: usize = 8;

/// The text of a regular file. A pipe or a device could wait for ever.
fn read(path: &Path) -> Bytes {
    let mut text = Vec::new();
    if fs::metadata(path).is_ok_and(|file| file.is_file()) {
        if let Ok(file) = fs::File::open(path) {
            // What there is up to an error counts.
            let _ = file.take(MOST).read_to_end(&mut text);
        }
    }
    text
}

fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|&b| b == b'\n')
}

/// The words of a line, up to a comment.
fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    let line = line.split(|&b| b == b'#').next().unwrap_or_default();
    line.split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty())
}

/// The names in a directory.
pub fn names_in(path: &Path) -> Vec<Bytes> {
    let files = fs::read_dir(path).into_iter().flatten().flatten();
    files.map(|file| file.file_name().into_vec()).collect()
}

pub fn in_order(mut names: Vec<Bytes>) -> Vec<Bytes> {
    names.sort_unstable();
    names.dedup();
    names
}

fn path_of(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}

// ---- Hosts.

/// Whether a host's name can stand in a line and as an argument as it is. A file can have anything
/// for one, and a name with a dash at its start would be an option.
pub fn is_host(name: &[u8]) -> bool {
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"._-:%".contains(b);
    !name.is_empty() && name[0] != b'-' && name.iter().all(plain)
}

/// The files that `Include` names. Only a star in the last part stands for others.
fn included(name: &[u8], home: &Path, base: &Path) -> Vec<PathBuf> {
    let path = match name.strip_prefix(b"~/") {
        Some(rest) => home.join(path_of(rest)),
        None => base.join(path_of(name)),
    };
    let last = path
        .file_name()
        .map_or(Vec::new(), |name| name.as_bytes().to_vec());
    let Some(star) = last.iter().position(|&b| b == b'*') else {
        return vec![path];
    };
    let (start, end) = (&last[..star], &last[star + 1..]);
    let folder = path.parent().unwrap_or(base);
    let fits = |name: &Bytes| {
        let long = name.len() >= start.len() + end.len();
        long && !name.starts_with(b".") && name.starts_with(start) && name.ends_with(end)
    };
    let names = in_order(names_in(folder)).into_iter().filter(fits);
    names.map(|name| folder.join(path_of(&name))).collect()
}

/// The hosts that ssh_config(5) has a name for.
fn config_hosts(path: &Path, home: &Path, base: &Path, depth: usize, names: &mut Vec<Bytes>) {
    let text = read(path);
    for line in lines(&text) {
        // An equals sign can stand after the keyword, and quotes around a word.
        let line: Bytes = line.iter().filter(|b| **b != b'"').copied().collect();
        let at = line.iter().position(|&b| b == b'=');
        let line: Bytes = match at {
            Some(at) if words(&line[..at]).count() == 1 => {
                [&line[..at], b" ", &line[at + 1..]].concat()
            }
            _ => line,
        };
        let mut words = words(&line);
        let keyword = words.next().unwrap_or_default().to_ascii_lowercase();
        if keyword == b"host" {
            // A pattern is no host.
            names.extend(words.filter(|name| is_host(name)).map(<[u8]>::to_vec));
        } else if keyword == b"include" && depth > 0 {
            for name in words {
                for path in included(name, home, base) {
                    config_hosts(&path, home, base, depth - 1, names);
                }
            }
        }
    }
}

/// The hosts of a file of known_hosts(5), but for those that it has only as a hash.
fn known_hosts(text: &[u8], names: &mut Vec<Bytes>) {
    for line in lines(text) {
        let mut words = words(line);
        let mut own = words.next().unwrap_or_default();
        if own.starts_with(b"@") {
            if own == b"@revoked" {
                continue;
            }
            own = words.next().unwrap_or_default();
        }
        for name in own.split(|&b| b == b',') {
            // With a port it is [NAME]:PORT.
            let name = match name.strip_prefix(b"[") {
                Some(rest) => rest.split(|&b| b == b']').next().unwrap_or_default(),
                None => name,
            };
            if is_host(name) {
                names.push(name.to_vec());
            }
        }
    }
}

/// The names of the hosts that ssh knows. `config` is the file that `-F` names.
pub fn ssh_hosts(home: &Path, etc: &Path, config: Option<&Path>) -> Vec<Bytes> {
    let mut names = Vec::new();
    let own = home.join(".ssh");
    let whole = etc.join("ssh");
    match config {
        Some(config) => config_hosts(config, home, &own, DEPTH, &mut names),
        None => {
            config_hosts(&own.join("config"), home, &own, DEPTH, &mut names);
            config_hosts(&whole.join("ssh_config"), home, &whole, DEPTH, &mut names);
        }
    }
    for file in [
        own.join("known_hosts"),
        own.join("known_hosts2"),
        whole.join("ssh_known_hosts"),
    ] {
        known_hosts(&read(&file), &mut names);
    }
    in_order(names)
}

// ---- Manual pages.

/// The endings that a page can have when it is compressed.
const PACKED: [&[u8]; 6] = [b".gz", b".xz", b".bz2", b".zst", b".lzma", b".Z"];

/// The folders with manual pages. An empty part of `MANPATH` stands for those of the system.
pub fn manual_folders(manpath: Option<&[u8]>, path: &[u8]) -> Vec<PathBuf> {
    let colon = |b: &u8| *b == b':';
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut add = |folder: PathBuf| {
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    };
    let parts = manpath.filter(|text| !text.is_empty()).unwrap_or(b":");
    for part in parts.split(colon) {
        if !part.is_empty() {
            add(path_of(part).into());
            continue;
        }
        for program in path.split(colon).filter(|folder| folder.starts_with(b"/")) {
            if let Some(above) = path_of(program).parent() {
                add(above.join("share/man"));
                add(above.join("man"));
            }
        }
        for folder in ["/usr/local/share/man", "/usr/share/man"] {
            add(folder.into());
        }
    }
    folders
}

/// The names of the pages, of one section or of all, that start with a text.
pub fn pages(folders: &[PathBuf], section: Option<&[u8]>, typed: &[u8]) -> Vec<Bytes> {
    let mut names = Vec::new();
    for folder in folders {
        for part in names_in(folder) {
            let Some(own) = part.strip_prefix(b"man") else {
                continue;
            };
            // Section 3 has 3ssl too, and 3ssl is in the folder of section 3.
            let fits = |section: &[u8]| section.first() == own.first();
            if own.is_empty() || !section.is_none_or(fits) {
                continue;
            }
            for mut name in names_in(&folder.join(path_of(&part))) {
                if !name.starts_with(typed) {
                    continue;
                }
                if let Some(end) = PACKED.iter().find(|end| name.ends_with(end)) {
                    name.truncate(name.len() - end.len());
                }
                let Some(dot) = name.iter().rposition(|&b| b == b'.').filter(|at| *at > 0) else {
                    continue;
                };
                if section.is_none_or(|section| name[dot + 1..].starts_with(section)) {
                    name.truncate(dot);
                    if name.starts_with(typed) {
                        names.push(name);
                    }
                }
            }
        }
    }
    in_order(names)
}

/// The sections that the folders have.
pub fn sections(folders: &[PathBuf]) -> Vec<Bytes> {
    let names = folders.iter().flat_map(|folder| names_in(folder));
    let names = names.filter_map(|name| name.strip_prefix(b"man").map(<[u8]>::to_vec));
    in_order(
        names
            .filter(|name| !name.is_empty() && name[0].is_ascii_alphanumeric())
            .collect(),
    )
}

// ---- Makefiles.

/// The targets of a Makefile. This reads the file and runs nothing, where `make -qp` would run each
/// `$(shell ...)` in it. A target with a variable, a pattern, or a dot at its start is left out.
pub fn targets(folder: &Path, files: &[&[u8]]) -> Vec<Bytes> {
    let mut names = Vec::new();
    let own = ["GNUmakefile", "makefile", "Makefile"].map(str::as_bytes);
    let first = own.iter().find(|name| folder.join(path_of(name)).is_file());
    let files: Vec<_> = if files.is_empty() {
        first.into_iter().copied().collect()
    } else {
        files.to_vec()
    };
    for file in files {
        targets_of(&folder.join(path_of(file)), folder, DEPTH, &mut names);
    }
    in_order(names)
}

fn targets_of(path: &Path, folder: &Path, depth: usize, names: &mut Vec<Bytes>) {
    let text = read(path);
    let mut define = false;
    let mut lines = lines(&text);
    while let Some(line) = lines.next() {
        let mut line = line.to_vec();
        while line.ends_with(b"\\") {
            line.pop();
            line.push(b' ');
            line.extend(lines.next().unwrap_or_default());
        }
        let first = words(&line).next().unwrap_or_default();
        match first {
            b"define" => define = true,
            b"endef" => define = false,
            _ => {}
        }
        if define || line.starts_with(b"\t") {
            continue;
        }
        if matches!(first, b"include" | b"-include" | b"sinclude") && depth > 0 {
            for name in words(&line).skip(1).filter(|name| !name.contains(&b'$')) {
                targets_of(&folder.join(path_of(name)), folder, depth - 1, names);
            }
            continue;
        }
        let line = line.split(|&b| b == b'#').next().unwrap_or_default();
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            continue;
        };
        // NAME := VALUE and NAME ::= VALUE set variables, and so does a line with = before the colon.
        let rest = &line[colon..];
        let sets = rest.starts_with(b":=") || rest.starts_with(b"::=") || rest.starts_with(b":::=");
        if sets || line[..colon].contains(&b'=') {
            continue;
        }
        let plain = |name: &&[u8]| {
            !name.starts_with(b".") && !name.iter().any(|b| b"$%()=&".contains(b) || *b < b' ')
        };
        names.extend(words(&line[..colon]).filter(plain).map(<[u8]>::to_vec));
    }
}

// ---- Services.

/// The services that Breenix's init knows: a name in brackets starts the lines of each.
pub fn services(root: &Path) -> Vec<Bytes> {
    let mut files = vec![root.join("etc/breenix/services")];
    let more = root.join("run/breenix/services.d");
    files.extend(names_in(&more).iter().map(|name| more.join(path_of(name))));
    let mut names = Vec::new();
    for file in files {
        for line in lines(&read(&file)) {
            let line = line.trim_ascii();
            let name = line
                .strip_prefix(b"[")
                .and_then(|rest| rest.strip_suffix(b"]"));
            names.extend(name.filter(|name| !name.is_empty()).map(<[u8]>::to_vec));
        }
    }
    in_order(names)
}

/// The kinds of units that have a file.
const UNITS: [&[u8]; 9] = [
    b".service",
    b".socket",
    b".target",
    b".timer",
    b".mount",
    b".path",
    b".slice",
    b".automount",
    b".swap",
];

/// The files of units, and with `templates` also those that need a name after the @.
pub fn units(root: &Path, templates: bool) -> Vec<Bytes> {
    let folders = ["etc", "run", "usr/local/lib", "usr/lib", "lib"];
    let names = folders.map(|folder| names_in(&root.join(folder).join("systemd/system")));
    let is_unit = |name: &Bytes| {
        let whole = UNITS.iter().any(|end| name.ends_with(end));
        whole && (templates || !name.windows(2).any(|pair| pair == b"@."))
    };
    in_order(names.into_iter().flatten().filter(is_unit).collect())
}

// ---- Processes and disks.

fn root() -> bu_proc::Proc {
    bu_proc::Proc::new("/")
}

pub fn process_ids() -> Vec<Bytes> {
    let mut pids = root().pids().unwrap_or_default();
    pids.sort_unstable();
    let own = std::process::id();
    let pids = pids.into_iter().filter(|pid| *pid != own);
    pids.map(|pid| pid.to_string().into_bytes()).collect()
}

pub fn process_names() -> Vec<Bytes> {
    let all = root().select(|_| true).unwrap_or_default();
    let own = std::process::id();
    let all = all.into_iter().filter(|stat| stat.pid != own);
    in_order(all.map(|stat| stat.comm).collect())
}

/// The folders where something is mounted.
pub fn mounts() -> Vec<Bytes> {
    let all = bu_mount::mounts().unwrap_or_default().into_iter();
    in_order(all.map(|mount| mount.target.into_vec()).collect())
}

/// What fstab(5) can mount: the folders, and the sources that are a path.
pub fn table(root: &Path) -> Vec<Bytes> {
    let text = read(&root.join("etc/fstab"));
    let rows = lines(&text).map(|line| words(line).take(2).collect::<Vec<_>>());
    let names = rows.flatten().filter(|name| name.starts_with(b"/"));
    in_order(names.map(<[u8]>::to_vec).collect())
}

/// The kinds of file systems that the kernel has, and those that it can load.
pub fn filesystems(root: &Path) -> Vec<Bytes> {
    let text = read(&root.join("proc/filesystems"));
    let mut names: Vec<Bytes> = lines(&text)
        .filter_map(|line| words(line).last().map(<[u8]>::to_vec))
        .collect();
    let usual = [
        "btrfs", "ext2", "ext3", "ext4", "iso9660", "nfs", "tmpfs", "vfat", "xfs",
    ];
    names.extend(usual.map(|name| name.as_bytes().to_vec()));
    in_order(names)
}

/// The disks and their parts, but for those that are empty, as most loop devices are.
pub fn disks(root: &Path) -> Vec<Bytes> {
    let folder = root.join("sys/class/block");
    let has_data = |name: &Bytes| {
        let size = read(&folder.join(path_of(name)).join("size"));
        !name.starts_with(b"ram") && size.iter().any(|b| matches!(b, b'1'..=b'9'))
    };
    let names = names_in(&folder).into_iter().filter(has_data);
    in_order(names.map(|name| [b"/dev/", &name[..]].concat()).collect())
}

pub fn interfaces(root: &Path) -> Vec<Bytes> {
    let folder = root.join("sys/class/net");
    // The kernel has files of its own there too.
    let mut names = names_in(&folder);
    names.retain(|name| folder.join(path_of(name)).is_dir());
    if !names.is_empty() {
        return in_order(names);
    }
    let text = read(&root.join("proc/net/dev"));
    let names = lines(&text).filter_map(|line| {
        let at = line.iter().position(|&b| b == b':')?;
        Some(line[..at].trim_ascii().to_vec())
    });
    in_order(names.filter(|name| !name.is_empty()).collect())
}

/// The shells that shells(5) lists.
pub fn shells(root: &Path) -> Vec<Bytes> {
    let text = read(&root.join("etc/shells"));
    let names = lines(&text).filter_map(|line| words(line).next());
    in_order(names.map(<[u8]>::to_vec).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with these files, whose names say which test it is for.
    fn folder(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("bu-complete-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (file, text) in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap_or(&root)).expect("a folder");
            fs::write(path, text).expect("a file");
        }
        root
    }

    fn shown(names: &[Bytes]) -> String {
        String::from_utf8_lossy(&names.join(&b' ')).into_owned()
    }

    #[test]
    fn the_hosts_of_ssh_are_found() {
        let root = folder("hosts", &[
            ("home/.ssh/config", "Host web1 web2 *.dev !bad\nhost=\"db\"\nInclude conf.d/*.conf\nHost $(x) -oProxyCommand=x\n"),
            ("home/.ssh/conf.d/a.conf", "Host inner\nInclude ~/.ssh/config\n"),
            ("home/.ssh/conf.d/b.txt", "Host other\n"),
            ("home/.ssh/known_hosts", "|1|aa=|bb= ssh-ed25519 A\n[far.example]:2222,10.0.0.1 ssh-ed25519 A\n@revoked gone ssh-rsa A\n@cert-authority *.x,ca ssh-rsa A\n"),
            ("etc/ssh/ssh_config", "Host whole # comment\n"),
        ]);
        let names = ssh_hosts(&root.join("home"), &root.join("etc"), None);
        assert_eq!(
            shown(&names),
            "10.0.0.1 ca db far.example inner web1 web2 whole"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn the_targets_of_a_makefile_are_found() {
        let text = "VAR = a:b\nURL := x\nall build: main.o \\\n  other.o\n\techo not: this\nclean:: # c\n\
            .PHONY: all\n%.o: %.c\n$(X): y\nx: Y = 1\ndefine Z\nno: way\nendef\n$(shell touch bad)\ninclude more.mk\n";
        let root = folder(
            "make",
            &[
                ("Makefile", text),
                ("more.mk", "extra:\n"),
                ("other.mk", "one two: three\n"),
            ],
        );
        assert_eq!(shown(&targets(&root, &[])), "all build clean extra x");
        assert_eq!(shown(&targets(&root, &[b"other.mk"])), "one two");
        assert!(!root.join("bad").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pages_have_sections() {
        let root = folder(
            "pages",
            &[
                ("man1/printf.1.gz", ""),
                ("man1/ps.1", ""),
                ("man3/printf.3", ""),
                ("man3/ssl.new.3ssl.xz", ""),
                ("cat1/x.1", ""),
            ],
        );
        let folders = [root.clone()];
        assert_eq!(shown(&pages(&folders, None, b"p")), "printf ps");
        assert_eq!(shown(&pages(&folders, Some(b"3"), b"")), "printf ssl.new");
        assert_eq!(shown(&pages(&folders, Some(b"3ssl"), b"")), "ssl.new");
        assert_eq!(shown(&sections(&folders)), "1 3");
        let folders = manual_folders(Some(b"/a:"), b"/x/bin:y");
        let folders: Vec<_> = folders
            .iter()
            .map(|folder| folder.to_string_lossy())
            .collect();
        assert_eq!(
            folders,
            [
                "/a",
                "/x/share/man",
                "/x/man",
                "/usr/local/share/man",
                "/usr/share/man"
            ]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn services_and_units_are_found() {
        let root = folder(
            "services",
            &[
                (
                    "etc/breenix/services",
                    "# a\n[sshd]\nrun = /sbin/sshd\n[cron]\n",
                ),
                ("run/breenix/services.d/x", "[late]\n"),
                ("usr/lib/systemd/system/a.service", ""),
                ("etc/systemd/system/a.service", ""),
                ("usr/lib/systemd/system/getty@.service", ""),
                ("usr/lib/systemd/system/x.wants", ""),
                (
                    "etc/fstab",
                    "/dev/vda1 / ext4 rw 0 1\nLABEL=x /home ext4 rw 0 2\n",
                ),
                (
                    "proc/net/dev",
                    "Inter-|   Receive\n face |bytes\n    lo: 1\n  eth0: 2\n",
                ),
                ("etc/shells", "# x\n/bin/sh\n/bin/bash\n"),
                ("sys/class/block/vda/size", "204800\n"),
                ("sys/class/block/loop0/size", "0\n"),
                ("sys/class/block/ram0/size", "8192\n"),
            ],
        );
        assert_eq!(shown(&services(&root)), "cron late sshd");
        assert_eq!(shown(&units(&root, false)), "a.service");
        assert_eq!(shown(&units(&root, true)), "a.service getty@.service");
        assert_eq!(shown(&table(&root)), "/ /dev/vda1 /home");
        assert_eq!(shown(&interfaces(&root)), "eth0 lo");
        assert_eq!(shown(&shells(&root)), "/bin/bash /bin/sh");
        assert_eq!(shown(&disks(&root)), "/dev/vda");
        let _ = fs::remove_dir_all(root);
    }
}
