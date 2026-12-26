//! A first look at the processes. The kernel says what file each of their names and descriptors
//! leads to without a question to a server, and most processes need no more than that.
use super::{mounts::Both, patience::Patience, Id};
use bu_proc::Proc;
use std::{cell::RefCell, collections::HashSet, fmt::Write};

/// What to look for.
#[derive(Default)]
pub struct Wanted {
    pub files: HashSet<Id>,
    /// Whether a process could have one of the files mapped, as it could no directory.
    pub mapped: bool,
    /// The file systems of which any file counts.
    pub devices: HashSet<(u64, u64)>,
    /// The inode numbers of sockets.
    pub sockets: HashSet<u64>,
    /// Room for a name and for the maps of a process.
    pub room: RefCell<(String, Vec<u8>)>,
}
/// Something that a process has, and how: `c` for its working directory, `r` for its root, `e`
/// for its program, `m` for a mapped file, and `f` for a descriptor.
pub struct Hold {
    pub id: Id,
    pub access: u8,
    /// The number of the descriptor.
    pub fd: Option<u32>,
    pub socket: bool,
}
impl Wanted {
    pub fn empty(&self) -> bool {
        self.files.is_empty() && self.devices.is_empty() && self.sockets.is_empty()
    }
    /// What a process has of these. None if something kept that back, and `files_with` has to
    /// look.
    pub fn held(
        &self,
        p: &Proc,
        pid: u32,
        patience: &Patience,
        mounts: &Both,
    ) -> Option<Vec<Hold>> {
        let (name, maps) = &mut *self.room.borrow_mut();
        let mut held = Vec::new();
        // The program is mapped too, and counts as the program alone.
        let mut program = None;
        let mut look = |link: &str, access: u8, fd: Option<u32>| {
            name.clear();
            let _ = match fd {
                Some(fd) => write!(name, "{pid}/fd/{fd}"),
                None => write!(name, "{pid}/{link}"),
            };
            let Some((id, socket)) = patience.quick(p, name, mounts)? else {
                return Some(());
            };
            if access == b'e' {
                program = Some(id);
            }
            if self.files.contains(&id)
                || self.devices.contains(&id.device)
                || socket && self.sockets.contains(&id.inode)
            {
                held.push(Hold {
                    id,
                    access,
                    fd,
                    socket,
                });
            }
            Some(())
        };
        if !self.files.is_empty() || !self.devices.is_empty() {
            for (link, access) in [("cwd", b'c'), ("root", b'r'), ("exe", b'e')] {
                look(link, access, None)?;
            }
        }
        let list = p.entries(format!("{pid}/fd")).unwrap_or_default();
        for fd in list.iter().filter_map(|name| name.to_str()?.parse().ok()) {
            look("", b'f', Some(fd))?;
        }
        if self.mapped || !self.devices.is_empty() {
            // A part of them is of use where the rest cannot be read.
            let _ = p.read_into(format!("{pid}/maps"), maps);
            let mut last = program;
            for (device, inode, _) in bu_proc::mapped(maps) {
                let id = Id { device, inode };
                // A file has several parts in a row.
                if last.replace(id) == Some(id) || program == Some(id) {
                    continue;
                }
                if self.files.contains(&id) || self.devices.contains(&device) {
                    held.push(Hold {
                        id,
                        access: b'm',
                        fd: None,
                        socket: false,
                    });
                }
            }
        }
        Some(held)
    }
}
