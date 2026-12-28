//! Access control lists and extended attributes, as they stand in the list of files.
use crate::wire::{Reader, Result};

/// A longer value stays out of the list, which has its MD5 sum in its place.
pub const SHORT_VALUE: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attrs {
    pub access: Option<Acl>,
    pub default: Option<Acl>,
    pub xattrs: Vec<Xattr>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Acl {
    pub user: Option<u8>,
    pub group: Option<u8>,
    pub mask: Option<u8>,
    pub other: Option<u8>,
    pub named: Vec<Named>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub id: u32,
    pub is_user: bool,
    pub access: u8,
    pub name: Option<Vec<u8>>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Xattr {
    pub name: Vec<u8>,
    pub size: usize,
    /// The value, or its sum if `size` is over SHORT_VALUE.
    pub value: Vec<u8>,
}

/// The sets that were sent so far. A later file names one by its number.
#[derive(Clone, Default)]
pub struct Tables {
    access: Vec<Acl>,
    default: Vec<Acl>,
    xattrs: Vec<Vec<Xattr>>,
}

fn numbered<T: Clone>(
    r: &mut Reader<'_>,
    sets: &mut Vec<T>,
    new: impl FnOnce(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    let n = r.var_count()?;
    if n > 0 {
        return match sets.get(n - 1) {
            Some(set) => Ok(set.clone()),
            None => r.fault(format!("set {} of {}", n - 1, sets.len())),
        };
    }
    let set = new(r)?;
    sets.push(set.clone());
    Ok(set)
}

impl Tables {
    pub fn read_acl(&mut self, r: &mut Reader<'_>, attrs: &mut Attrs, folder: bool) -> Result<()> {
        attrs.access = Some(numbered(r, &mut self.access, acl)?);
        if folder {
            attrs.default = Some(numbered(r, &mut self.default, acl)?);
        }
        Ok(())
    }
    pub fn read_xattrs(&mut self, r: &mut Reader<'_>, attrs: &mut Attrs) -> Result<()> {
        attrs.xattrs = numbered(r, &mut self.xattrs, |r| {
            let count = r.var_count()?;
            let mut set = Vec::new();
            for _ in 0..count {
                let (name, size) = (r.var_count()?, r.var_count()?);
                let name = match r.take(name)? {
                    [name @ .., 0] if !name.contains(&0) => name.to_vec(),
                    _ => return r.fault("an attribute's name that no NUL ends"),
                };
                let value = r.take(if size > SHORT_VALUE { 16 } else { size })?.to_vec();
                set.push(Xattr { name, size, value });
            }
            Ok(set)
        })?;
        Ok(())
    }
}

fn acl(r: &mut Reader<'_>) -> Result<Acl> {
    let has = r.byte()?;
    if has & !0x1f != 0 {
        return r.fault(format!("an access list that begins with {has:02x}"));
    }
    let mut entry = |bit: u8| -> Result<Option<u8>> {
        if has & bit == 0 {
            return Ok(None);
        }
        match r.byte()? {
            access @ 0..=7 => Ok(Some(access)),
            other => r.fault(format!("the access {other:02x}")),
        }
    };
    let (user, group, mask, other) = (entry(1)?, entry(2)?, entry(4)?, entry(8)?);
    let mut named = Vec::new();
    if has & 0x10 != 0 {
        for _ in 0..r.var_count()? {
            let id = r.varint()? as u32;
            let access = r.varint()?;
            if access & !0x1f != 0 {
                return r.fault(format!("the access {access:x}"));
            }
            let name = match access & 1 {
                0 => None,
                _ => {
                    let n = usize::from(r.byte()?);
                    Some(r.take(n)?.to_vec())
                }
            };
            named.push(Named { id, is_user: access & 2 != 0, access: (access >> 2) as u8, name });
        }
    }
    Ok(Acl { user, group, mask, other, named })
}
