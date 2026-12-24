//! Optional files of a process and its threads. Read what threads share once per PID,
//! even for thread listings. An unreadable value is distinct from zero.
use super::{BTreeMap, Options, Proc};
use bu_proc::{Fields, Names};
#[derive(Clone, Default)]
pub struct Details {
    pub numbers: BTreeMap<&'static str, i128>,
    pub text: BTreeMap<&'static str, Vec<u8>>,
}

pub fn decimal(raw: &[u8]) -> Option<u64> {
    std::str::from_utf8(raw)
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

const NAMESPACES: [(&str, &str); 8] = [
    ("cgroupns", "cgroup"),
    ("ipcns", "ipc"),
    ("mntns", "mnt"),
    ("netns", "net"),
    ("pidns", "pid"),
    ("timens", "time"),
    ("userns", "user"),
    ("utsns", "uts"),
];

/// What the last control group of a process says of its container, and of the unit,
/// slice, session, and owner under a service manager's naming (systemd.slice(5) and
/// systemd.scope(5)).
fn control_groups(groups: &[Vec<u8>], text: &mut BTreeMap<&'static str, Vec<u8>>) {
    text.insert("slice", b"-.slice".to_vec());
    let Some(last) = groups.last() else { return };
    text.insert("cgroup", groups.join(&b','));
    text.insert("cgname", last.clone());
    let path = last.splitn(3, |&b| b == b':').nth(2).unwrap_or_default();
    let mut parts = path
        .split(|&b| b == b'/')
        .filter(|p| !p.is_empty())
        .peekable();
    if let Some(name) = bu_proc::container(last) {
        text.insert("lxc", name.to_vec());
    }
    let mut slice = None;
    while let Some(part) = parts.next_if(|p| p.ends_with(b".slice")) {
        slice = Some(part);
    }
    if let Some(slice) = slice {
        text.insert("slice", slice.to_vec());
        if let Some(owner) = slice
            .strip_prefix(b"user-")
            .and_then(|s| s.strip_suffix(b".slice"))
            .filter(|s| s.iter().all(u8::is_ascii_digit))
        {
            text.insert("ouid", owner.to_vec());
        }
    }
    let is_unit = |part: &&[u8]| {
        [&b".service"[..], b".scope", b".mount", b".socket", b".swap"]
            .iter()
            .any(|kind| part.len() > kind.len() && part.ends_with(kind))
    };
    let Some(unit) = parts.next().filter(is_unit) else {
        return;
    };
    text.insert("unit", unit.to_vec());
    if let Some(session) = unit
        .strip_prefix(b"session-")
        .and_then(|s| s.strip_suffix(b".scope"))
    {
        text.insert("lsession", session.to_vec());
    }
    if unit.starts_with(b"user@") {
        while parts.next_if(|p| p.ends_with(b".slice")).is_some() {}
        if let Some(own) = parts.next().filter(is_unit) {
            text.insert("uunit", own.to_vec());
        }
    }
}

impl Details {
    /// What all threads of a process share, to be read once for them.
    pub fn shared(proc: &Proc, pid: u32, opt: &Options) -> Self {
        let mut d = Self::default();
        // proc_pid_environ(5), proc_pid_exe(5).
        if opt.environment || opt.needs(&["environ"]) {
            if let Ok(mut data) = proc.read(format!("{pid}/environ")) {
                if data.last() == Some(&0) {
                    data.pop();
                }
                for byte in &mut data {
                    if *byte == 0 {
                        *byte = b' '
                    }
                }
                d.text.insert("environ", data);
            }
        }
        if opt.needs(&["exe"]) {
            if let Ok(path) = proc.read_link(format!("{pid}/exe")) {
                d.text
                    .insert("exe", path.into_os_string().into_encoded_bytes());
            }
        }
        for (key, file) in [("oom", "oom_score"), ("oomadj", "oom_score_adj")] {
            if opt.needs(&[key]) {
                if let Some(n) = proc.integer(pid, file) {
                    d.numbers.insert(key, n);
                }
            }
        }
        if opt.needs(&["size", "uss", "pss", "share"]) {
            d.memory(proc, pid);
        }
        d
    }
    /// Add what `proc` has of its own for a process, or for one of its threads.
    pub fn own(
        mut self,
        proc: &Proc,
        pid: u32,
        opt: &Options,
        status: &Fields,
        users: &Names,
        groups: &Names,
    ) -> Self {
        let d = &mut self;
        // proc_pid_status(5): real, effective, saved, filesystem.
        for (field, ids, map) in [
            ("Uid", [("suid", "suser"), ("fuid", "fuser")], users),
            ("Gid", [("sgid", "sgroup"), ("fgid", "fgroup")], groups),
        ] {
            if let Some(values) = status.get(field.as_bytes()) {
                for ((key, name), id) in ids.into_iter().zip(
                    values
                        .split(u8::is_ascii_whitespace)
                        .filter(|v| !v.is_empty())
                        .skip(2),
                ) {
                    if let Some(n) = decimal(id) {
                        d.numbers.insert(key, n.into());
                        d.text
                            .insert(name, map.get(n as u32).unwrap_or_else(|| id.to_vec()));
                    }
                }
            }
        }
        if let Some(list) = status.get(b"Groups".as_slice()) {
            let ids: Vec<_> = list
                .split(u8::is_ascii_whitespace)
                .filter(|s| !s.is_empty())
                .collect();
            if !ids.is_empty() {
                d.text.insert("supgid", ids.join(&b','));
                d.text.insert(
                    "supgrp",
                    ids.iter()
                        .map(|id| {
                            decimal(id)
                                .and_then(|n| groups.get(n as u32))
                                .unwrap_or_else(|| id.to_vec())
                        })
                        .collect::<Vec<_>>()
                        .join(&b','),
                );
            }
        }
        for (key, field) in [
            ("pending", "ShdPnd"),
            ("own pending", "SigPnd"),
            ("blocked", "SigBlk"),
            ("caught", "SigCgt"),
            ("ignored", "SigIgn"),
        ] {
            if let Some(n) = status
                .get(field.as_bytes())
                .and_then(|s| std::str::from_utf8(s).ok())
                .and_then(|s| u64::from_str_radix(s, 16).ok())
            {
                d.numbers.insert(key, n.into());
            }
        }
        // proc_pid_fd(5).
        if opt.needs(&["fds"]) {
            if let Ok(entries) = proc.entries(format!("{pid}/fd")) {
                let count = entries
                    .iter()
                    .filter(|e| e.as_encoded_bytes().iter().all(u8::is_ascii_digit))
                    .count();
                d.numbers.insert("fds", count as i128);
            }
        }
        // proc_pid_io(5), in bytes or calls as published.
        let io = [
            ("rchars", "rchar"),
            ("wchars", "wchar"),
            ("rops", "syscr"),
            ("wops", "syscw"),
            ("rbytes", "read_bytes"),
            ("wbytes", "write_bytes"),
            ("wcbytes", "cancelled_write_bytes"),
        ];
        if io.iter().any(|(key, _)| opt.needs(&[key])) {
            if let Ok(data) = proc.read(format!("{pid}/io")) {
                for line in data.split(|&b| b == b'\n') {
                    let mut words = line.splitn(2, |&b| b == b':');
                    let field = words.next().unwrap();
                    if let Some((key, _)) = io.iter().find(|(_, f)| f.as_bytes() == field) {
                        if let Some(n) = words.next().and_then(decimal) {
                            d.numbers.insert(key, n.into());
                        }
                    }
                }
            }
        }
        if opt.needs(&["luid"]) {
            if let Some(id) = proc.login_user(pid) {
                d.numbers.insert("luid", id.into());
            }
        }
        if opt.needs(&["ag_id", "ag_nice"]) {
            if let Some((id, nice)) = proc.autogroup(pid) {
                d.numbers.insert("ag_id", id);
                d.numbers.insert("ag_nice", nice);
            }
        }
        if opt.needs(&["label"]) {
            // proc_pid_attr(5): what the security module says of the process.
            let data = proc.read(format!("{pid}/attr/current")).unwrap_or_default();
            let label = data.split(|&b| b == b'\n' || b == 0).next();
            if let Some(label) = label.filter(|l| !l.is_empty()) {
                d.text.insert("label", label.to_vec());
            }
        }
        if opt.needs(&["numa"]) && !proc.native() {
            if let Some(cpu) = proc.stat(pid).ok().and_then(|s| s.field(39)) {
                d.numbers.insert("numa", bu_proc::memory_node(cpu));
            }
        }
        for (key, name) in NAMESPACES {
            if opt.needs(&[key]) {
                if let Some(id) = proc.namespace(pid, name) {
                    d.numbers.insert(key, id.into());
                }
            }
        }
        if opt.needs(&[
            "cgroup", "cgname", "lxc", "slice", "unit", "uunit", "lsession", "ouid",
        ]) {
            if let Ok(groups) = proc.control_groups(pid) {
                control_groups(&groups, &mut d.text);
            }
        }
        self
    }
    // proc_pid_maps(5) ranges are bytes. proc_pid_smaps(5) counters are KiB.
    fn memory(&mut self, proc: &Proc, pid: u32) {
        let Ok(maps) = proc.smaps(pid).or_else(|_| proc.maps(pid)) else {
            return;
        };
        let mut writable = 0;
        for m in &maps {
            let kb = (m.end - m.start) / 1024;
            if m.permissions.get(1) == Some(&b'w') {
                writable += kb;
            }
        }
        // proc_pid_statm(5) counts the pages of data and stack in its sixth field.
        let dirty = proc
            .read(format!("{pid}/statm"))
            .ok()
            .and_then(|data| decimal(data.split(|&b| b == b' ').nth(5)?));
        self.numbers.insert(
            "size",
            dirty.map_or(writable, |n| n * proc.page() / 1024).into(),
        );
        for (key, fields) in [
            ("pss", &["Pss"][..]),
            ("uss", &["Private_Clean", "Private_Dirty"]),
            ("share", &["Shared_Clean", "Shared_Dirty"]),
        ] {
            let mut total = Some(0u64);
            for m in &maps {
                for field in fields {
                    total = total.and_then(|sum| {
                        sum.checked_add(decimal(m.details.get(field.as_bytes())?)?)
                    });
                }
            }
            if let Some(n) = total {
                self.numbers.insert(key, n.into());
            }
        }
    }
}
