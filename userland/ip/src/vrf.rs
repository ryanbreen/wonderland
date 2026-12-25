//! ip vrf: ip-vrf(8). A VRF is a link with a routing table, for the devices
//! that it is the master of. A process belongs to one by its control group,
//! vrf/NAME: a program that the kernel runs for the group, cgroups(7) and
//! bpf(2), puts each socket on the link.
use crate::args::*;
use crate::link::{Filter, Link};
use crate::{link, netns, Ip};
use bu_diag::file_error;
use bu_netcfg::netns::under;
use bu_netcfg::{lines, printable, refuse, Net, Result};
use bu_sys::cgroup;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

const HELP: &str = "Usage: ip vrf [show [NAME]]
       ip vrf identify [PID]
       ip vrf pids NAME
       ip vrf exec NAME COMMAND [ARGUMENT]...
";
/// The directory of the groups of each control group, and what precedes the
/// name of a VRF in the path of its group.
const GROUPS: &str = "vrf";
const MARK: &[u8] = b"/vrf/";
/// What follows the name of a network namespace in that of its directory.
const NS: &[u8] = b"-ns";
/// The attribute of a VRF link that holds its table.
const TABLE: u16 = 1;

impl Ip<'_> {
    pub fn vrfs(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("show") || is("list") || matches!(command, b"lst" | b"ls") {
            let name = words.next();
            if words.next().is_some() {
                return Err(refuse(HELP, 255));
            }
            self.vrf_show(name)
        } else if is("identify") {
            let process = words.next();
            if words.next().is_some() {
                return Err(refuse(HELP, 255));
            }
            self.vrf_identify(process)
        } else if is("exec") {
            let result = self.vrf_exec(words);
            if self.opt.batched {
                return netns::line(result);
            }
            result
        } else if is("pids") {
            self.vrf_processes(words)
        } else if is("help") {
            Err(refuse(HELP, 255))
        } else {
            Err(unknown(command, "vrf"))
        }
    }

    fn vrf_show(&mut self, name: Option<&[u8]>) -> Result<()> {
        if let Some(name) = name {
            let invalid = || say(&[b"Invalid VRF"], 255);
            let (_, table) = self.vrf_link(name)?.ok_or_else(invalid)?;
            let mut row = self.out.row();
            row.text(name);
            row.text(format!(" {table}"));
            row.put("name", name);
            row.put("table", table);
            self.out.emit(self.w, row)?;
            return self.out.close(self.w);
        }
        let filter = Filter {
            kind: Some(b"vrf".into()),
            ..Filter::default()
        };
        let links = self.links_matching(&filter)?;
        if !self.opt.json {
            writeln!(self.w, "Name              Table\n-----------------------")?;
            if links.is_empty() {
                writeln!(self.w, "No VRF has been configured")?
            }
        }
        for m in links {
            let l = Link::parse(&m)?;
            let mut row = self.out.row();
            let table = table(&l)?.unwrap_or(0);
            row.text(&link::pad(l.name(), 17));
            row.text(format!("{table:>5}"));
            row.put("name", l.name());
            row.put("table", table);
            self.out.emit(self.w, row)?
        }
        self.out.close(self.w)
    }

    /// Print the VRF of a process, or nothing when it is in none.
    fn vrf_identify(&mut self, process: Option<&[u8]>) -> Result<()> {
        let process = match process {
            None => "self".into(),
            Some(word) => {
                let pid = number(word).filter(|&n| n != 0);
                pid.ok_or_else(|| wrong(word, "Invalid pid\n"))?.to_string()
            }
        };
        for line in lines(&groups_of(self.net, &process)?) {
            if let Some(name) = vrf_in(line) {
                self.w.write_all(&printable(name))?;
                return self.w.write_all(b"\n");
            }
        }
        Ok(())
    }

    /// The link and the table of a VRF.
    fn vrf_link(&mut self, name: &[u8]) -> Result<Option<(u32, u32)>> {
        let Some(found) = self.find(name)? else {
            return Ok(None);
        };
        let l = Link::parse(&found)?;
        Ok(table(&l)?.map(|table| (l.index, table)))
    }
    /// The table of the VRF that the next word names.
    pub fn vrf_table(&mut self, words: &mut Words) -> Result<u32> {
        let name = words.value()?;
        let found = self.vrf_link(name)?;
        Ok(found.ok_or_else(|| wrong(name, "Invalid VRF\n"))?.1)
    }
    /// Print the processes of a VRF, of each group that has its name.
    fn vrf_processes(&mut self, mut words: Words) -> Result<()> {
        let (Some(name), None) = (words.next(), words.next()) else {
            return Err(say(&[b"Invalid arguments"], 1));
        };
        if self.vrf_link(name)?.is_none() {
            return Err(say(&[b"Invalid VRF name"], 1));
        }
        netns::real(self.net)?;
        let own = own_directory(self.net)?;
        let here = |process: &[u8]| netns::shared(self.net, process);
        for process in members(top(self.net)?, own.as_deref(), name, here) {
            let process = String::from_utf8_lossy(&process);
            let status = fs::read(format!("/proc/{process}/status")).unwrap_or_default();
            let command = lines(&status).find_map(|line| line.strip_prefix(b"Name:\t"));
            if let Some(command) = command {
                let start = format!("{process:>5}  ");
                let row = [start.as_bytes(), &printable(command), b"\n"].concat();
                self.w.write_all(&row)?
            }
        }
        Ok(())
    }
    /// Become a command whose sockets belong to a VRF, or to none.
    fn vrf_exec(&mut self, mut words: Words) -> Result<()> {
        let name = words.next();
        let name = name.ok_or_else(|| say(&[b"No VRF name specified"], 1))?;
        let command: Vec<&OsStr> = words.0.iter().map(|word| OsStr::from_bytes(word)).collect();
        if command.is_empty() {
            return Err(say(&[b"No command specified"], 1));
        }
        let device = match name {
            b"default" => None,
            _ => {
                let found = self.vrf_link(name)?;
                let (index, _) = found.ok_or_else(|| say(&[b"Invalid VRF name"], 255))?;
                Some((name, index))
            }
        };
        netns::real(self.net)?;
        self.w.flush()?;
        let back = join(self.net, device)?;
        if self.opt.batched {
            let result = netns::start(&command);
            back.enter()?;
            return netns::success(result?);
        }
        let e = bu_sys::shell::Environment::current().exec(&command);
        Err(netns::exec_error(command[0], &e))
    }
}

/// The control groups of a process, a line for each hierarchy.
fn groups_of(net: &Net, process: &str) -> Result<Vec<u8>> {
    let path = net.root.join("proc").join(process).join("cgroup");
    fs::read(path).map_err(|e| {
        let why = bu_netcfg::kernel::strerror(e.raw_os_error().unwrap_or(0));
        let text: [&[u8]; 2] = [b"Failed to lookup vrf association: ", why.as_bytes()];
        say(&text, 1)
    })
}
fn vrf_in(line: &[u8]) -> Option<&[u8]> {
    let at = line.windows(MARK.len()).position(|w| w == MARK)?;
    Some(&line[at + MARK.len()..])
}
fn failed(what: &str, path: &Path, e: &io::Error) -> io::Error {
    let why = file_error(e);
    let path = path.as_os_str().as_bytes();
    say(&[what.as_bytes(), b" ", path, b": ", why.as_bytes()], 1)
}
/// Where the groups of cgroup2 are, mounted on /run/cgroup2 when they are
/// nowhere, as in a namespace that `ip netns exec` made mounts for.
fn top(net: &Net) -> Result<PathBuf> {
    let mounts = fs::read(under(net, Path::new("/proc/mounts")))?;
    for line in lines(&mounts) {
        let mut fields = line.split(|&b| b == b' ').skip(1);
        if let (Some(place), Some(b"cgroup2")) = (fields.next(), fields.next()) {
            return Ok(OsStr::from_bytes(place).into());
        }
    }
    let place = Path::new("/run/cgroup2");
    make(place)?;
    netns::mount("none".as_ref(), place.as_ref(), "cgroup2", 0)
        .map_err(|e| failed("Cannot mount cgroup2 on", place, &e))?;
    Ok(place.into())
}
fn make(directory: &Path) -> Result<()> {
    let mut builder = DirBuilder::new();
    let made = builder.recursive(true).mode(0o755).create(directory);
    made.map_err(|e| failed("Cannot make", directory, &e))
}
/// A control group.
pub struct Group(PathBuf);
impl Group {
    /// Move this process there.
    pub fn enter(&self) -> Result<()> {
        let file = self.0.join("cgroup.procs");
        let open = OpenOptions::new().append(true).open(&file);
        open.and_then(|mut f| f.write_all(std::process::id().to_string().as_bytes()))
            .map_err(|e| failed("Cannot join", &file, &e))
    }
}
/// The part of a path before the groups of VRFs.
fn before(path: &[u8]) -> &[u8] {
    let ends = |at: usize| matches!(path.get(at + MARK.len() - 1), None | Some(b'/'));
    let at = (0..path.len()).find(|&at| path[at..].starts_with(b"/vrf") && ends(at));
    &path[..at.unwrap_or(path.len())]
}
/// The directory for the groups of this network namespace, unless it is the one
/// that the system started in: a VRF of the same name is another link here. It
/// has the name of the namespace, or its number.
fn own_directory(net: &Net) -> Result<Option<OsString>> {
    let name = match netns::name_of(net, b"self")? {
        Some(name) => name,
        None if netns::shared(net, b"1").unwrap_or(true) => return Ok(None),
        None => format!("net:[{}]", netns::own_number(net)?).into(),
    };
    Ok(Some(OsString::from_vec([&name[..], NS].concat())))
}
/// The processes in the groups below `top` for a VRF of this network namespace,
/// whose own directory is `own`. `here` tells which processes are in it, as far as
/// that is known. What is not known counts, except where another namespace's
/// directory may precede the group.
fn members(
    top: PathBuf,
    own: Option<&OsStr>,
    vrf: &[u8],
    here: impl Fn(&[u8]) -> Option<bool>,
) -> Vec<Vec<u8>> {
    let suffix = Path::new(own.unwrap_or_default())
        .join(GROUPS)
        .join(OsStr::from_bytes(vrf));
    let mut found = Vec::new();
    let mut left = vec![top];
    while let Some(group) = left.pop() {
        // A group may go away meanwhile.
        for entry in fs::read_dir(&group).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                left.push(entry.path())
            }
        }
        if !group.ends_with(&suffix) {
            continue;
        }
        let directory = group.ancestors().nth(2).and_then(Path::file_name);
        let theirs = own.is_none() && directory.is_some_and(|name| name.as_bytes().ends_with(NS));
        let list = fs::read(group.join("cgroup.procs")).unwrap_or_default();
        let counted = lines(&list).filter(|process| here(process).unwrap_or(!theirs));
        found.extend(counted.map(<[u8]>::to_vec));
    }
    found
}
/// Move this process to the group of a VRF, by its name and link, or to the
/// one for no VRF. This returns the group that it was in.
fn join(net: &Net, vrf: Option<(&[u8], u32)>) -> Result<Group> {
    let groups = groups_of(net, "self")?;
    let path = lines(&groups).find_map(|line| line.strip_prefix(b"0::/"));
    let path = path.unwrap_or_default();
    if path.starts_with(b"..") {
        let text = "The control group of this process is outside of its cgroup namespace";
        return Err(say(&[text.as_bytes()], 1));
    }
    let path = [b"/", path].concat();
    let top = top(net)?;
    let within = |path: &[u8]| match path {
        [b'/', path @ ..] => top.join(OsStr::from_bytes(path)),
        path => top.join(OsStr::from_bytes(path)),
    };
    let mut group = within(before(&path));
    if let Some(directory) = own_directory(net)?.filter(|own| !group.ends_with(own)) {
        group.push(directory)
    }
    group.push(GROUPS);
    if let Some((name, _)) = vrf {
        group.push(OsStr::from_bytes(name))
    }
    make(&group)?;
    if let Some((_, index)) = vrf {
        let directory = File::open(&group).map_err(|e| failed("Cannot open", &group, &e))?;
        let refused = |what: &str, e: io::Error| {
            let why = bu_netcfg::kernel::strerror(e.raw_os_error().unwrap_or(0));
            say(
                &[format!("Failed to {what} BPF prog: '{why}'").as_bytes()],
                255,
            )
        };
        let program = cgroup::device_program(index).map_err(|e| refused("load", e))?;
        cgroup::attach(directory.as_fd(), program.as_fd()).map_err(|e| refused("attach", e))?
    }
    Group(group).enter()?;
    Ok(Group(within(&path)))
}
/// Leave the VRF that this process is in, whose link another network namespace
/// lacks. This returns the group that it was in.
pub fn leave(net: &Net) -> Result<Option<Group>> {
    // A system without /proc has no groups either.
    let groups = groups_of(net, "self").unwrap_or_default();
    let inside = lines(&groups).any(|line| vrf_in(line).is_some());
    if net.fixture() || !inside {
        return Ok(None);
    }
    join(net, None).map(Some)
}
fn table(l: &Link) -> Result<Option<u32>> {
    let info = l.attrs.nest(link::INFO)?;
    if info.text(link::KIND) != Some(b"vrf") {
        return Ok(None);
    }
    Ok(info.nest(link::DATA)?.u32(TABLE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processes_of_a_vrf_are_those_of_this_namespace() {
        let top = std::env::temp_dir().join(format!("ip-vrf-{}", std::process::id()));
        for (group, processes) in [
            ("vrf/blue", "1\n"),
            ("user/vrf/blue", "2\n3\n"),
            ("user/vrf/blue/below", "4\n"),
            ("red-ns/vrf/blue", "5\n6\n"),
            ("vrf/green", "7\n"),
            // These are in another namespace, and one that was made anew has the name `red`.
            ("vrf/blue/other", "8\n"),
            ("user/red-ns/vrf/blue", "9\n"),
        ] {
            let group = top.join(group);
            fs::create_dir_all(&group).unwrap();
            fs::write(group.join("cgroup.procs"), processes).unwrap();
        }
        let of = |own: Option<&str>| {
            let own = own.map(OsStr::new);
            let here = |process: &[u8]| match process {
                b"6" => Some(true),
                b"3" | b"8" | b"9" => Some(false),
                _ => None,
            };
            let mut found = members(top.clone(), own, b"blue", here);
            found.sort();
            found.concat()
        };
        // Process 6 was started in a group that only has such a name.
        let (usual, red) = (of(None), of(Some("red-ns")));
        fs::remove_dir_all(&top).unwrap();
        assert_eq!((&usual[..], &red[..]), (&b"126"[..], &b"56"[..]));
    }
}
