//! Command-facing account records. Parsing and lookup use the existing backend.
#[derive(Debug, Clone)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
    pub groups: Vec<u32>,
}

pub mod session {
    use super::Account;
    #[cfg(target_os = "breenix")]
    pub use libbreenix::accounts::session::real_uid;
    pub use libbreenix::accounts::session::{groups, terminal_owner};
    /// The terminal by its name under /dev: `console`, `ttyN`, or `pts/N`.
    pub fn terminal_name(fd: i32) -> Option<String> {
        use std::{
            fs,
            os::unix::fs::{FileTypeExt, MetadataExt},
        };
        // The library knows the console, the first six virtual terminals, and /dev/pts.
        let known = libbreenix::accounts::session::terminal_name(fd);
        known.or_else(|| {
            let own = fs::metadata(format!("/dev/fd/{fd}")).ok()?;
            let names = (7..).map(|number| format!("tty{number}"));
            let mut all = names.map_while(|name| {
                let device = fs::metadata(format!("/dev/{name}")).ok()?.rdev();
                Some((name, device))
            });
            let (name, _) = all.find(|(_, device)| *device == own.rdev())?;
            own.file_type().is_char_device().then_some(name)
        })
    }
    pub fn account_by_uid(root: &std::path::Path, uid: u32) -> Option<Account> {
        let a = libbreenix::accounts::session::account_by_uid(root, uid)?;
        Some(Account {
            name: a.name,
            uid: a.uid,
            gid: a.gid,
            gecos: a.gecos,
            home: a.home,
            shell: a.shell,
            groups: a.groups,
        })
    }
}

#[cfg(target_os = "breenix")]
pub mod parse {
    pub use libbreenix::accounts::parse::{absolute, fields, id, valid_name};
    #[derive(Debug)]
    pub struct Passwd<'a> {
        pub fields: [&'a [u8]; 7],
        pub uid: u32,
        pub gid: u32,
    }
    impl<'a> Passwd<'a> {
        pub fn parse(line: &'a [u8]) -> Option<Self> {
            let p = libbreenix::accounts::parse::Passwd::parse(line)?;
            Some(Self {
                fields: p.fields,
                uid: p.uid,
                gid: p.gid,
            })
        }
    }

    #[derive(Debug)]
    pub struct Group<'a> {
        pub fields: [&'a [u8]; 4],
        pub gid: u32,
    }
    impl<'a> Group<'a> {
        pub fn parse(line: &'a [u8]) -> Option<Self> {
            let g = libbreenix::accounts::parse::Group::parse(line)?;
            Some(Self {
                fields: g.fields,
                gid: g.gid,
            })
        }
    }
}
