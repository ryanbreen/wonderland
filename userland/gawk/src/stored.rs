//! The files of the module rwarray. Their form is our own, because that of the original is
//! described nowhere.
//!
//! A file is `MAGIC` and one array. An array is the count of its elements, and for each of
//! them its subscript and its value. A value is a letter and what that needs. A count and the
//! length of a text have 8 bytes, the highest first.
use super::{
    exact::Exact,
    inplace::Edits,
    modules::reason,
    table::Table,
    value::{Array, Value},
};
use bu_num::Context;
use bu_sys::ScratchFile;
use std::{
    cell::RefCell,
    env,
    fs::{self, File, Metadata, Permissions},
    io::{self, Read, Seek, Write},
    os::unix::fs::{fchown, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    rc::Rc,
};
use Value::*;

const MAGIC: &[u8] = b"\x7fWonderland awk array 1\n";
/// How deep arrays can be in one another.
const DEEPEST: usize = 1000;

/// The file for the elements of TABLE. None if they are too deep.
pub(super) fn write(table: &Table) -> Option<Vec<u8>> {
    let mut out = MAGIC.to_vec();
    put_array(&mut out, table, 0)?;
    Some(out)
}

/// Put DATA into the file NAME. What it had stays whole if there is no room for the new.
pub(super) fn save(name: &Path, data: &[u8], edits: &mut Edits) -> io::Result<()> {
    let old = match fs::metadata(name) {
        Ok(old) if old.is_file() => old,
        // Nothing is lost in a new file, a device, or a pipe.
        _ => return fs::write(name, data),
    };
    let mut file = File::options().write(true).open(name)?;
    if let Some((new, mut output, path)) = beside(name, &old, edits) {
        output.write_all(data)?;
        if fs::rename(new.path(), path).is_ok() {
            return new.keep();
        }
    }
    let copy = match old.len() {
        0 => None,
        _ => Some(copy(name, edits)?),
    };
    let mut put = |from: &mut dyn Read| {
        file.rewind()?;
        let len = io::copy(from, &mut file)?;
        file.set_len(len)
    };
    let written = put(&mut &data[..]);
    let Some(copy) = copy else {
        return written;
    };
    if let Err(e) = &written {
        if File::open(&copy).and_then(|mut old| put(&mut old)).is_err() {
            let (why, copy) = (reason(e), copy.display());
            return Err(io::Error::other(format!("{why}; the old file is {copy}")));
        }
    }
    // The file is whole again, or new.
    let _ = fs::remove_file(copy);
    written
}

/// A full copy of the file NAME, next to it or among the temporary files. It outlives this
/// process, because the file is written over while it is there.
fn copy(name: &Path, edits: &mut Edits) -> io::Result<PathBuf> {
    let mut old = File::open(name)?;
    let near = fs::canonicalize(name).and_then(|path| edits.create(&path));
    let (copy, mut output) = near.or_else(|_| edits.create(&env::temp_dir().join("array")))?;
    io::copy(&mut old, &mut output)?;
    let path = copy.path().to_owned();
    copy.keep()?;
    Ok(path)
}

/// A new file that can take the place of the file NAME, which OLD describes, and the path of
/// that. None if the owner, the mode, or another name of the file would be lost.
fn beside(name: &Path, old: &Metadata, edits: &mut Edits) -> Option<(ScratchFile, File, PathBuf)> {
    // Names such as /dev/stdout stand for a file that is open.
    if old.nlink() != 1 || name.starts_with("/dev") {
        return None;
    }
    let path = fs::canonicalize(name).ok()?;
    let (new, output) = edits.create(&path).ok()?;
    fchown(&output, Some(old.uid()), Some(old.gid())).ok()?;
    let mode = Permissions::from_mode(old.mode() & 0o7777);
    output.set_permissions(mode).ok()?;
    Some((new, output, path))
}

fn put_text(out: &mut Vec<u8>, text: &[u8]) {
    out.extend((text.len() as u64).to_be_bytes());
    out.extend_from_slice(text);
}

fn put_array(out: &mut Vec<u8>, table: &Table, depth: usize) -> Option<()> {
    if depth > DEEPEST {
        return None;
    }
    out.extend((table.len() as u64).to_be_bytes());
    for (key, value) in table.iter() {
        put_text(out, &key.spelled());
        if let Some(inner) = value.array() {
            out.push(b'a');
            put_array(out, &inner.borrow(), depth + 1)?;
            continue;
        }
        match value {
            Num(n) => {
                out.push(b'n');
                out.extend(n.to_bits().to_be_bytes());
            }
            Bool(on) => out.extend([b'b', u8::from(*on)]),
            Big(n) => {
                out.push(b'e');
                put_text(out, n.spelled().as_bytes());
            }
            _ => match value.bytes() {
                Some(text) => {
                    out.push(match value {
                        Pattern(_) => b'p',
                        _ if value.is_input() => b'i',
                        _ => b's',
                    });
                    put_text(out, text);
                }
                None => out.push(b'u'),
            },
        }
    }
    Some(())
}

/// The elements in FILE, with numbers as CONTEXT has them. None if it is no such file.
pub(super) fn read(file: &[u8], context: Option<Context>) -> Option<Table> {
    let mut rest = file.strip_prefix(MAGIC)?;
    let table = array(&mut rest, context, 0)?;
    rest.is_empty().then_some(table)
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (front, behind) = rest.split_at_checked(n)?;
    *rest = behind;
    Some(front)
}
fn long(rest: &mut &[u8]) -> Option<u64> {
    Some(u64::from_be_bytes(*take(rest, 8)?.first_chunk()?))
}
fn text<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = usize::try_from(long(rest)?).ok()?;
    take(rest, n)
}

fn array(rest: &mut &[u8], context: Option<Context>, depth: usize) -> Option<Table> {
    if depth > DEEPEST {
        return None;
    }
    let mut table = Table::default();
    for _ in 0..long(rest)? {
        let key = text(rest)?;
        let value = match take(rest, 1)?[0] {
            b'a' => {
                let inner: Array = Rc::new(RefCell::new(array(rest, context, depth + 1)?));
                Arr(inner)
            }
            b'n' => {
                let n = f64::from_bits(long(rest)?);
                match context {
                    Some(context) => Num(n).exact(context).into_owned().into(),
                    None => Num(n),
                }
            }
            b'b' => Bool(take(rest, 1)?[0] != 0),
            b'e' => {
                let n = Exact::from_spelled(std::str::from_utf8(text(rest)?).ok()?)?;
                match context {
                    Some(_) => n.into(),
                    None => Num(n.to_f64()),
                }
            }
            b'p' => Pattern(text(rest)?.into()),
            b'i' => Value::input(text(rest)?),
            b's' => Value::text(text(rest)?),
            b'u' => Blank,
            _ => return None,
        };
        table.set(key, value);
    }
    Some(table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_num::Round;

    #[test]
    fn a_damaged_file_is_refused() {
        let mut inner = Table::default();
        inner.set(b"x", Value::text(b"a text of more than twenty bytes"));
        let mut table = Table::default();
        let context = Context::new(100, Round::Nearest);
        let third = Exact::from(1).math(crate::code::Math::Div, &3.into(), context);
        table.set(b"third", third.unwrap().into());
        table.set(b"inner", Arr(Rc::new(RefCell::new(inner))));
        let file = write(&table).unwrap();
        let found = read(&file, Some(context)).unwrap();
        assert_eq!(write(&found).unwrap(), file);
        for n in 0..file.len() {
            assert!(read(&file[..n], None).is_none(), "{n}");
            let mut changed = file.clone();
            changed[n] ^= 0xff;
            // Whatever it holds then, reading it ends.
            read(&changed, Some(context));
        }
    }
}
