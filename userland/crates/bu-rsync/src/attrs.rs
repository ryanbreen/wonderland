//! Access control lists and extended attributes, as they stand in the list of files.
use crate::wire::{number, Result, Source, Writer};
use std::{collections::HashMap, hash::Hash, sync::Arc};

/// A longer value stays out of the list, which has its MD5 sum in its place.
pub const SHORT_VALUE: usize = 32;
/// More than any system lets a file have: the names in an access list, the attributes, the bytes of the name
/// of one, and those of its value.
pub const MOST_NAMED: usize = 1 << 14;
pub const MOST_XATTRS: usize = 1 << 16;
pub const LONGEST_XATTR: usize = 1 << 10;
pub const LARGEST_VALUE: usize = 1 << 28;

/// What many files have in common, once in memory. Most files have none, which counts nothing: a counter that two
/// threads share is slow.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shared<T>(Option<Arc<[T]>>);
impl<T> Default for Shared<T> {
    fn default() -> Self {
        Self(None)
    }
}
impl<T> std::ops::Deref for Shared<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.0.as_deref().unwrap_or_default()
    }
}
impl<T> From<Vec<T>> for Shared<T> {
    fn from(all: Vec<T>) -> Self {
        Self(if all.is_empty() { None } else { Some(all.into()) })
    }
}
impl<T: Clone> From<&[T]> for Shared<T> {
    fn from(all: &[T]) -> Self {
        all.to_vec().into()
    }
}

/// Files that have the same share them: a sender names a set of before in two bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Attrs {
    pub access: Option<Arc<Acl>>,
    pub default: Option<Arc<Acl>>,
    pub xattrs: Shared<Xattr>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Acl {
    pub user: Option<u8>,
    pub group: Option<u8>,
    pub mask: Option<u8>,
    pub other: Option<u8>,
    pub named: Vec<Named>,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Named {
    pub id: u32,
    pub is_user: bool,
    pub access: u8,
    pub name: Option<Vec<u8>>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Xattr {
    pub name: Vec<u8>,
    pub size: usize,
    /// The value, or its sum if `size` is over SHORT_VALUE.
    pub value: Vec<u8>,
}

/// The sets that were sent so far. A later file names one by its number.
#[derive(Clone, Default)]
pub struct Tables {
    access: Vec<Arc<Acl>>,
    default: Vec<Arc<Acl>>,
    xattrs: Vec<Shared<Xattr>>,
    /// The memory that the sets take, and how much it may be. 0 stands for no limit.
    pub size: u64,
    pub most: u64,
    /// Those that were written, with their numbers.
    said: Said,
}
#[derive(Clone, Default)]
struct Said {
    access: HashMap<Arc<Acl>, usize>,
    default: HashMap<Arc<Acl>, usize>,
    xattrs: HashMap<Shared<Xattr>, usize>,
}

/// Name SET by its number, or give it the next one and say that it follows.
fn say<T: Clone + Eq + Hash>(w: &mut Writer, said: &mut HashMap<T, usize>, set: &T) -> bool {
    if let Some(n) = said.get(set) {
        w.varint(number(n + 1));
        return false;
    }
    w.varint(0);
    said.insert(set.clone(), said.len());
    true
}

/// Room for N bytes more.
fn count(r: &impl Source, size: &mut u64, most: u64, n: usize) -> Result<()> {
    *size += n as u64 + 64;
    if most > 0 && *size > most {
        return r.fault(format!("attributes that take more than {most} bytes"));
    }
    Ok(())
}
fn numbered<S: Source, T: Clone>(r: &mut S, sets: &mut Vec<T>, new: impl FnOnce(&mut S) -> Result<T>) -> Result<T> {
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
    pub fn read_acl(&mut self, r: &mut impl Source, attrs: &mut Attrs, folder: bool) -> Result<()> {
        let (size, most) = (&mut self.size, self.most);
        let mut acl = |r: &mut _| acl(r, |r, n| count(r, size, most, n)).map(Arc::new);
        attrs.access = Some(numbered(r, &mut self.access, &mut acl)?);
        if folder {
            attrs.default = Some(numbered(r, &mut self.default, &mut acl)?);
        }
        Ok(())
    }
    pub fn read_xattrs(&mut self, r: &mut impl Source, attrs: &mut Attrs) -> Result<()> {
        attrs.xattrs = numbered(r, &mut self.xattrs, |r| {
            let all = r.var_count()?;
            r.at_most(all, MOST_XATTRS, "extended attributes")?;
            count(r, &mut self.size, self.most, 0)?;
            let mut set = Vec::new();
            for _ in 0..all {
                let (name, size) = (r.var_count()?, r.var_count()?);
                r.at_most(name, LONGEST_XATTR, "bytes in the name of an attribute")?;
                r.at_most(size, LARGEST_VALUE, "bytes in an attribute")?;
                count(r, &mut self.size, self.most, name + size.min(SHORT_VALUE))?;
                let name = match r.take(name)? {
                    [name @ .., 0] if !name.is_empty() && !name.contains(&0) => name.to_vec(),
                    _ => return r.fault("an attribute without a name that a NUL ends"),
                };
                let value = r.take(if size > SHORT_VALUE { 16 } else { size })?.to_vec();
                set.push(Xattr { name, size, value });
            }
            Ok(set.into())
        })?;
        Ok(())
    }
    pub fn write_acl(&mut self, w: &mut Writer, attrs: &Attrs, folder: bool) {
        let said = &mut self.said;
        for (sets, acl) in [(&mut said.access, &attrs.access), (&mut said.default, &attrs.default)]
            .into_iter()
            .take(1 + usize::from(folder))
        {
            let none = Arc::default();
            let acl = acl.as_ref().unwrap_or(&none);
            if say(w, sets, acl) {
                acl.write(w);
            }
        }
    }
    pub fn write_xattrs(&mut self, w: &mut Writer, set: &Shared<Xattr>) {
        if say(w, &mut self.said.xattrs, set) {
            w.varint(number(set.len()));
            for x in set.iter() {
                w.varint(number(x.name.len() + 1));
                w.varint(number(x.size));
                w.bytes(&x.name);
                w.byte(0);
                w.bytes(&x.value);
            }
        }
    }
}
impl Acl {
    fn write(&self, w: &mut Writer) {
        let parts = [self.user, self.group, self.mask, self.other];
        let has = std::iter::zip([1, 2, 4, 8], parts).filter(|(_, part)| part.is_some()).map(|(bit, _)| bit).sum::<u8>();
        w.byte(has | if self.named.is_empty() { 0 } else { 0x10 });
        for part in parts.into_iter().flatten() {
            w.byte(part);
        }
        if self.named.is_empty() {
            return;
        }
        w.varint(number(self.named.len()));
        for one in &self.named {
            let name = one.name.as_ref().filter(|name| name.len() <= crate::list::LONGEST_ID);
            w.varint(one.id.cast_signed());
            w.varint(i32::from(one.access) << 2 | i32::from(one.is_user) << 1 | i32::from(name.is_some()));
            if let Some(name) = name {
                w.short_string(name);
            }
        }
    }
}

fn acl<S: Source>(r: &mut S, mut count: impl FnMut(&S, usize) -> Result<()>) -> Result<Acl> {
    count(r, 0)?;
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
        let all = r.var_count()?;
        for _ in 0..r.at_most(all, MOST_NAMED, "names in an access list")? {
            count(r, 0)?;
            let id = r.varint()?.cast_unsigned();
            let access = match u8::try_from(r.varint()?) {
                Ok(access @ 0..=0x1f) => access,
                _ => return r.fault("an access of more than 5 bits"),
            };
            let name = match access & 1 {
                0 => None,
                _ => {
                    let n = usize::from(r.byte()?);
                    Some(r.take(n)?.to_vec())
                }
            };
            named.push(Named { id, is_user: access & 2 != 0, access: access >> 2, name });
        }
    }
    Ok(Acl { user, group, mask, other, named })
}
