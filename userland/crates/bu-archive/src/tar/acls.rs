//! GNU tar 1.35 §4.3.2, --acls and --selinux: access control lists and security
//! contexts in the pax records the acls-list and selinux-list captures show.
use super::*;
use bu_acl::Acl;
use std::fs::File;

pub(super) const ACCESS: &[u8] = b"SCHILY.acl.access";
pub(super) const DEFAULT: &[u8] = b"SCHILY.acl.default";
pub(super) const CONTEXT: &[u8] = b"RHT.security.selinux";
const ATTRIBUTE: &[u8] = b"security.selinux";
const CONTEXT_MAX: usize = 4096;

#[derive(Default)]
pub(crate) struct Policy {
    pub acls: bool,
    pub selinux: bool,
}

/// The text of a member's records, as the archive holds it.
#[derive(Default, Clone)]
pub(crate) struct Labels {
    pub access: Option<Vec<u8>>,
    pub default: Option<Vec<u8>>,
    pub context: Option<Vec<u8>>,
}

fn text(acl: &Acl, numeric: bool) -> Vec<u8> {
    let entries: Vec<String> = acl
        .0
        .iter()
        .map(|e| bu_acl::long_entry(e, numeric))
        .collect();
    let mut text = entries.join("\n").into_bytes();
    if !numeric {
        // The reference ends the list only when it looks up names.
        text.push(b'\n');
    }
    text
}

fn entries(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|&c| matches!(c, b'\n' | b','))
        .filter(|s| !s.is_empty())
}

fn parse(text: &[u8]) -> Option<Acl> {
    let mut acl = bu_acl::from_text(&entries(text).collect::<Vec<_>>().join(&b','))?;
    acl.sort();
    Some(acl)
}

impl Labels {
    pub fn collect(o: &Options, file: &File, mode: u32) -> Result<Self> {
        let mut labels = Self::default();
        if o.labels.acls {
            // macOS and FreeBSD keep no such lists. Std has no kind for macOS's ENOTSUP.
            let absent = cfg!(any(target_os = "macos", target_os = "freebsd"));
            let read = |default| match bu_sys::acl::get_open(file, default) {
                Err(e) if absent || e.kind() == io::ErrorKind::Unsupported => Ok(None),
                other => other.map(|v| v.and_then(|b| Acl::decode(&b))),
            };
            let default = read(true)?;
            // The permission bits hold a minimal list. Store it only beside a default one.
            let access = read(false)?
                .or_else(|| default.is_some().then(|| Acl::from_mode(mode)))
                .filter(|a| default.is_some() || !a.is_minimal());
            labels.access = access.map(|a| text(&a, o.numeric));
            labels.default = default.map(|a| text(&a, o.numeric));
        }
        if o.labels.selinux {
            let mut value = vec![0; CONTEXT_MAX];
            if let Ok(n) = xattrs::get(file, ATTRIBUTE, &mut value) {
                value.truncate(n);
                if value.last() == Some(&0) {
                    value.pop();
                }
                labels.context = (!value.is_empty()).then_some(value);
            }
        }
        Ok(labels)
    }

    pub(super) fn store(&mut self, o: &Policy, key: &[u8], value: &[u8]) {
        let slot = match key {
            ACCESS if o.acls => &mut self.access,
            DEFAULT if o.acls => &mut self.default,
            CONTEXT if o.selinux => &mut self.context,
            _ => return,
        };
        *slot = (!value.is_empty()).then(|| value.to_vec());
    }

    pub(super) fn records(&self) -> impl Iterator<Item = (&'static [u8], &Vec<u8>)> {
        [
            (ACCESS, &self.access),
            (DEFAULT, &self.default),
            (CONTEXT, &self.context),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key, value.as_ref()?)))
    }

    /// The mark after a listing's mode.
    pub fn mark(&self) -> Option<u8> {
        if self.access.is_some() || self.default.is_some() {
            Some(b'+')
        } else {
            self.context.as_ref().map(|_| b'.')
        }
    }

    /// The access and default lists on one line, for -tvv.
    pub fn line(&self) -> Option<Vec<u8>> {
        self.access.as_ref().or(self.default.as_ref())?;
        let access = entries(self.access.as_deref().unwrap_or_default()).map(<[u8]>::to_vec);
        let default =
            entries(self.default.as_deref().unwrap_or_default()).map(|e| [b"default:", e].concat());
        Some(access.chain(default).collect::<Vec<_>>().join(&b','))
    }

    pub fn restore_context(&self, name: &[u8], file: &File) {
        let Some(context) = &self.context else { return };
        // macOS would accept the name as an ordinary attribute.
        let result = if cfg!(target_os = "macos") {
            Err(io::ErrorKind::Unsupported.into())
        } else {
            xattrs::set(file, ATTRIBUTE, &[context, b"\0".as_slice()].concat())
        };
        if let Err(e) = result {
            warn(name, b"setfileconat: Cannot set SELinux context", &e);
        }
    }

    /// Set the recorded lists, or the ones the mode gives. A failure is a warning.
    pub fn restore_acls(&self, name: &[u8], file: &File, mode: u32, directory: bool) {
        const SET: &[u8] = b"acl_set_file_at: Cannot set POSIX ACLs";
        // macOS and FreeBSD have no such lists, and nothing is lost where the archive has none.
        let has_lists = cfg!(any(target_os = "linux", target_os = "breenix"));
        if !has_lists && self.access.is_none() && self.default.is_none() {
            return;
        }
        let Ok(access) = self.list(name, self.access.as_deref()) else {
            return;
        };
        let access = access.unwrap_or_else(|| Acl::from_mode(mode));
        if let Err(e) = bu_sys::acl::set_open(file, false, &access.encode()) {
            warn(name, SET, &e);
        }
        if !directory {
            return;
        }
        match self.list(name, self.default.as_deref()) {
            Ok(Some(acl)) => {
                if let Err(e) = bu_sys::acl::set_open(file, true, &acl.encode()) {
                    warn(name, SET, &e);
                }
            }
            Ok(None) => {
                if let Err(e) = bu_sys::acl::remove_open(file, true) {
                    let action = b"acl_delete_def_file_at: Cannot drop default POSIX ACLs";
                    warn(name, action, &e);
                }
            }
            Err(()) => {}
        }
    }

    fn list(&self, name: &[u8], text: Option<&[u8]>) -> std::result::Result<Option<Acl>, ()> {
        let Some(text) = text else { return Ok(None) };
        parse(text).map(Some).ok_or_else(|| {
            let detail = b": Warning: Cannot acl_from_text: Invalid argument\n";
            let _ = io::stderr().write_all(&[b"tar: ", name, detail].concat());
        })
    }
}

fn warn(name: &[u8], action: &[u8], e: &io::Error) {
    let detail = bu_diag::file_error(e);
    let _ = io::stderr().write_all(
        &[
            b"tar: ",
            action,
            b" for file '",
            name,
            b"': ",
            detail.as_bytes(),
            b"\n",
        ]
        .concat(),
    );
}
