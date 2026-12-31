//! What Linux says of one process outside its stat and status records. A system
//! without a file answers None, or an empty value.
use crate::Proc;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Result;

fn text(raw: &[u8]) -> Option<&str> {
    std::str::from_utf8(raw).ok().map(str::trim)
}

impl Proc {
    /// proc_pid_wchan(5), of the process or of one of its tasks: the kernel function
    /// that it waits in. Empty when it is not waiting.
    pub fn wait_channel(&self, pid: u32, tid: Option<u32>) -> Vec<u8> {
        let name = match tid {
            Some(tid) => format!("{pid}/task/{tid}/wchan"),
            None => format!("{pid}/wchan"),
        };
        let mut channel = self.read(name).unwrap_or_default();
        channel.truncate(channel.trim_ascii_end().len());
        // The kernel's names for the inner part of a function start with underscores.
        channel.drain(..channel.iter().take_while(|&&b| b == b'_').count());
        if channel == b"0" {
            channel.clear();
        }
        channel
    }
    /// A file that holds one integer, such as `oom_score` and `oom_score_adj`.
    pub fn integer(&self, pid: u32, file: &str) -> Option<i128> {
        text(&self.read(format!("{pid}/{file}")).ok()?)?
            .parse()
            .ok()
    }
    /// proc_pid_loginuid(5). The highest ID means that nobody has logged in.
    pub fn login_user(&self, pid: u32) -> Option<u32> {
        let id = u32::try_from(self.integer(pid, "loginuid")?).ok()?;
        (id != u32::MAX).then_some(id)
    }
    /// proc_pid_autogroup(5), "/autogroup-ID nice N": the group's ID and nice value.
    pub fn autogroup(&self, pid: u32) -> Option<(i128, i128)> {
        let data = self.read(format!("{pid}/autogroup")).ok()?;
        let (id, nice) = text(&data)?
            .strip_prefix("/autogroup-")?
            .split_once(" nice ")?;
        Some((id.parse().ok()?, nice.parse().ok()?))
    }
    /// proc_pid_ns(5): the inode in a link such as "mnt:[4026531841]".
    pub fn namespace(&self, pid: u32, name: &str) -> Option<u64> {
        self.namespace_at(&pid.to_string(), name)
    }
    /// The same of a process such as "42", or of one of its threads, such as "42/task/43".
    pub fn namespace_at(&self, place: &str, name: &str) -> Option<u64> {
        let link = self.read_link(format!("{place}/ns/{name}")).ok()?;
        let (_, id) = link.to_str()?.split_once('[')?;
        id.strip_suffix(']')?.parse().ok()
    }
    /// cgroups(7): the HIERARCHY:CONTROLLERS:PATH lines, without those of a root group.
    pub fn control_groups(&self, pid: u32) -> Result<Vec<Vec<u8>>> {
        Ok(self
            .read(format!("{pid}/cgroup"))?
            .split(|&b| b == b'\n')
            .filter(|line| !line.is_empty() && !line.ends_with(b":/"))
            .map(<[u8]>::to_vec)
            .collect())
    }
}

/// The LXC container in a control group's line: NAME of /lxc.payload.NAME or /lxc/NAME.
pub fn container(group: &[u8]) -> Option<&[u8]> {
    let path = group.splitn(3, |&b| b == b':').nth(2)?;
    path.strip_prefix(b"/lxc.payload.")
        .or_else(|| path.strip_prefix(b"/lxc/"))?
        .split(|&b| b == b'/')
        .next()
}

/// The memory node of a processor. -1 stands for a system without nodes.
pub fn memory_node(cpu: i128) -> i128 {
    let nodes = Proc::new("/").memory_nodes();
    let has = |cpus: &BTreeSet<usize>| cpus.iter().any(|&n| n as i128 == cpu);
    let node = nodes.iter().find(|(_, cpus)| has(cpus));
    node.map_or(-1, |(&node, _)| node as i128)
}

impl Proc {
    /// The memory nodes and their processors, from the cpuN links that sysfs keeps in
    /// each node's directory. A system without nodes has none.
    pub fn memory_nodes(&self) -> BTreeMap<usize, BTreeSet<usize>> {
        let numbers = |path: &std::path::Path, kind: &str| {
            let name = |entry: std::fs::DirEntry| entry.file_name().into_string().ok();
            let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
            let numbers = entries.filter_map(name);
            numbers
                .filter_map(|name| name.strip_prefix(kind)?.parse::<usize>().ok())
                .collect::<BTreeSet<_>>()
        };
        let root = self.root.join("sys/devices/system/node");
        numbers(&root, "node")
            .into_iter()
            .map(|node| (node, numbers(&root.join(format!("node{node}")), "cpu")))
            .collect()
    }
}
