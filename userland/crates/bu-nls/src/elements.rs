//! The elements of a text in a compiled LC_COLLATE: a character, or a sequence of them that
//! sorts as one, with its weights. The layout is described in `localedef/src/collate.rs`.
use crate::format::File;
use crate::{order, Order, Reader};
use bu_locale::places::Main;
use std::ffi::OsString;
use std::sync::OnceLock;

/// The parts of the file.
pub const RULES: usize = 1;
pub const TABLE: usize = 2;
pub const WEIGHTS: usize = 3;
pub const LISTS: usize = 4;
pub const INDIRECT: usize = 5;

/// The weight at a level where those of each one follow their length.
#[inline]
pub fn counted(mut rest: &[u8], level: usize) -> &[u8] {
    for _ in 0..level {
        let Some((&len, after)) = rest.split_first() else {
            return &[];
        };
        rest = after.get(usize::from(len)..).unwrap_or(&[]);
    }
    let Some((&len, after)) = rest.split_first() else {
        return &[];
    };
    after.get(..usize::from(len)).unwrap_or(&[])
}

/// The weights of an element at a level, as bytes that compare as they do.
#[inline]
pub fn weight(file: &File, element: u32, level: usize) -> &[u8] {
    let rest = file.from(WEIGHTS).get((element & 0xff_ffff) as usize..);
    counted(rest.unwrap_or(&[]), level)
}

/// Look through a list of sequences, the longest first. `rest` is what follows the first byte.
pub fn listed(file: &File, at: usize, rest: &mut (impl Iterator<Item = u8> + Clone)) -> Option<u32> {
    let mut entry = file.from(LISTS).get(at..)?;
    // No longer sequence is in any locale.
    let mut ahead = [0; 32];
    let mut length = 0;
    let mut text = rest.clone();
    loop {
        let index = file.order(*entry.first_chunk()?);
        let len = usize::from(*entry.get(4)?);
        let keys = entry.get(5..)?;
        while length < len.min(ahead.len()) {
            let Some(b) = text.next() else { break };
            ahead[length] = b;
            length += 1;
        }
        let own = ahead[..length].get(..len);
        let (found, size) = if index >> 31 == 0 {
            ((own == Some(keys.get(..len)?)).then_some(0), len)
        } else {
            // The keys from this one to that one, which only their last
            // bytes tell apart.
            let (from, to) = (keys.get(..len)?, keys.get(len..2 * len)?);
            let place = own.and_then(|own| {
                let ((last, start), (low, same)) = (own.split_last()?, from.split_last()?);
                let is_in = start == same && (low..=to.last()?).contains(&last);
                is_in.then(|| usize::from(last - low))
            });
            (place, 2 * len)
        };
        if let Some(place) = found {
            if len != 0 {
                rest.nth(len - 1);
            }
            if index >> 31 == 0 {
                return Some(index);
            }
            let place = index.wrapping_neg() as usize + place;
            return file.word_at(INDIRECT, place);
        }
        entry = entry.get((5 + size).next_multiple_of(4)..)?;
    }
}

/// The variables that say what LC_COLLATE is.
const VARIABLES: [&str; 4] = ["LC_ALL", "LC_COLLATE", "LANG", "LOCPATH"];

/// The locale of some variables, whose file is only read when a pattern asks for it.
pub(crate) struct Later {
    values: [Option<OsString>; VARIABLES.len()],
    reader: Reader,
    file: OnceLock<Option<File>>,
}

impl Later {
    pub fn new(get: &crate::Variables, reader: Reader) -> Self {
        Self { values: VARIABLES.map(get), reader, file: OnceLock::new() }
    }

    fn file(&self) -> Option<&File> {
        let read = || {
            let place = |key: &str| VARIABLES.iter().position(|name| *name == key);
            let get = |key: &str| match place(key) {
                Some(n) => self.values[n].clone(),
                None => std::env::var_os(key),
            };
            match order(&get, self.reader)? {
                Order::Weights(file) => Some(file),
                Order::Language(_) => None,
            }
        };
        self.file.get_or_init(read).as_ref()
    }
}

impl Main for Later {
    fn weight(&self, c: char) -> Option<&[u8]> {
        let file = self.file()?;
        let mut room = [0; 4];
        let mut rest = c.encode_utf8(&mut room).bytes();
        let slot = file.word_at(TABLE, rest.next()?.into())?;
        let element = match slot >> 31 {
            0 => slot,
            _ => listed(file, slot.wrapping_neg() as usize, &mut rest)?,
        };
        // A weight of no more than a part of the character is not one of it.
        let weight = weight(file, element, 0);
        (rest.next().is_none() && !weight.is_empty()).then_some(weight)
    }
}
