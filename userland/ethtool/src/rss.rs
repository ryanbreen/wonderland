//! How received packets are spread over queues: -x and -X.
use crate::device::{refusal, run};
use crate::json::{Json, Object};
use crate::kernel::{cmd, Ask, Tool};
use crate::old::{self, at, call, record, HASHES};
use crate::words::{number_to, octets, usage, Reader, Words};
use bu_netcfg::kernel::strerror;
use bu_netcfg::{refuse, Result};

/// The input is folded, so that both directions of a flow get one queue.
const SYMMETRIC: u32 = 1;
/// A new context, in place of a context's number.
const NEW: u32 = u32::MAX;
/// The table stays as it is, in place of its size.
const KEEP: u32 = u32::MAX;
/// The input's transformation stays as it is.
const SAME: u8 = u8::MAX;

/// How many receive rings a port has.
pub fn rings(tool: &mut Tool, what: &str, status: u8) -> Result<u32> {
    let mut data = record(&[call::RING_COUNT], 192);
    run(tool, &mut data, what, status)?;
    Ok(at(&data, 8))
}
/// -x.
pub fn show(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let mut ask = Ask::new(cmd::RSS);
    while let Some(name) = reader.next()? {
        if name != b"context" {
            return Err(reader.unknown());
        }
        let context = reader.u32()?;
        ask = ask.with(|r| {
            r.u32(2, context);
        })
    }
    for reply in tool.get(ask, 1)? {
        let a = reply.attrs()?;
        let hashes = tool.names(None, HASHES)?;
        let table: Vec<u32> = a
            .get(4)
            .unwrap_or_default()
            .chunks_exact(4)
            .map(|w| at(w, 0))
            .collect();
        let key = a.get(5).unwrap_or_default();
        let hash = a.u32(3).filter(|h| *h != 0);
        let input = a.u32(6).unwrap_or(0);
        let on = |i: usize| hash.is_some_and(|h| i < 32 && h >> i & 1 != 0);
        let known = (0..hashes.len()).any(on);
        if tool.json {
            let mut o = Object::of(&reply.dev);
            if !table.is_empty() {
                o.put("rss-indirection-table", Json::from_iter(table))
            }
            if !key.is_empty() {
                o.put("rss-hash-key", Json::from_iter(key.iter().copied()))
            }
            match hash {
                Some(_) if known => {
                    let i = (0..hashes.len()).find(|i| on(*i)).unwrap_or(0);
                    o.put("rss-hash-function", &hashes[i][..])
                }
                Some(h) => o.put("rss-hash-function-raw", h),
                None => (),
            }
            let mut i = Object::new();
            i.put("symmetric-xor", input & SYMMETRIC != 0);
            if input & !SYMMETRIC != 0 {
                i.put("raw", input)
            }
            o.put("rss-input-transformation", i);
            tool.emit(o);
            continue;
        }
        let n = rings(tool, "Cannot get RX ring count", 1)?;
        let mut text = b"\nRX flow hash indirection table for ".to_vec();
        text.extend(&reply.dev);
        text.extend(format!(" with {n} RX ring(s):\n").bytes());
        let none = strerror(95);
        for (i, row) in table.chunks(8).enumerate() {
            text.extend(format!("{:5}: ", 8 * i).bytes());
            for queue in row {
                text.extend(format!(" {queue:5}").bytes())
            }
            text.push(b'\n')
        }
        if table.is_empty() {
            text.extend(format!("{none}\n").bytes())
        }
        let hex: Vec<_> = key.iter().map(|b| format!("{b:02x}")).collect();
        let hex = if key.is_empty() { none.clone() } else { hex.join(":") };
        text.extend(format!("RSS hash key:\n{hex}\nRSS hash function:\n").bytes());
        let switch = |on: bool| if on { "on" } else { "off" };
        match hash {
            None => text.extend(format!("    {none}\n").bytes()),
            Some(h) => {
                for (i, name) in hashes.iter().enumerate() {
                    text.extend([b"    ", &name[..], b": ", switch(on(i)).as_bytes(), b"\n"].concat())
                }
                if !known {
                    text.extend(format!("    Unknown hash function: {h:#x}\n").bytes())
                }
                let folded = switch(input & SYMMETRIC != 0);
                text.extend(format!("RSS input transformation:\n    symmetric-xor: {folded}\n").bytes());
                if input & !SYMMETRIC != 0 {
                    let bits = input & !SYMMETRIC;
                    text.extend(
                        format!("    Unknown bits in RSS input transformation: {bits:#x}\n").bytes(),
                    )
                }
            }
        }
        tool.out.write_all(&text)?
    }
    Ok(())
}

/// What -X was told.
#[derive(Default)]
struct Wanted<'a> {
    equal: u32,
    weights: Option<Vec<u32>>,
    start: Option<u32>,
    key: Option<&'a [u8]>,
    hash: Option<&'a [u8]>,
    input: Option<u8>,
    context: u32,
    default: bool,
    delete: bool,
}
impl<'a> Wanted<'a> {
    fn read(words: Words<'a>) -> Result<Self> {
        let bad = || usage("");
        let mut w = Self::default();
        let mut words = words.iter().copied().peekable();
        while let Some(word) = words.next() {
            let number = |n: Option<&&[u8]>| n.and_then(|n| number_to(n, u32::MAX));
            match word {
                b"equal" => {
                    w.equal = number(words.next().as_ref()).ok_or_else(bad)?;
                    if w.equal == 0 || w.equal > i32::MAX as u32 {
                        return Err(bad());
                    }
                }
                b"start" => w.start = Some(number(words.next().as_ref()).ok_or_else(bad)?),
                b"weight" => {
                    // Every number that follows is a queue's share.
                    let mut list = vec![];
                    while let Some(n) = number(words.peek()) {
                        list.push(n);
                        words.next();
                    }
                    if list.is_empty() {
                        return Err(bad());
                    }
                    w.weights = Some(list)
                }
                b"hkey" => w.key = Some(words.next().ok_or_else(bad)?),
                b"hfunc" => w.hash = Some(words.next().ok_or_else(bad)?),
                b"xfrm" => {
                    w.input = match words.next() {
                        Some(b"symmetric-xor") => Some(SYMMETRIC as u8),
                        Some(b"none") => Some(0),
                        _ => return Err(bad()),
                    }
                }
                b"context" => {
                    w.context = match words.next() {
                        Some(b"new") => NEW,
                        n => number(n.as_ref())
                            .filter(|n| !matches!(*n, 0 | NEW))
                            .ok_or_else(bad)?,
                    }
                }
                b"default" => w.default = true,
                b"delete" => w.delete = true,
                _ => return Err(bad()),
            }
        }
        w.agree()?;
        Ok(w)
    }
    /// Refuse what cannot stand together.
    fn agree(&self) -> Result<()> {
        let (equal, weight) = (self.equal != 0, self.weights.is_some());
        let clash = |a: &str, b: &str| format!("{a} and {b} options are mutually exclusive\n");
        let why = if equal && weight {
            clash("Equal", "weight")
        } else if equal && self.default {
            clash("Equal", "default")
        } else if weight && self.default {
            clash("Weight", "default")
        } else if self.start.is_some() && self.default {
            clash("Start", "default")
        } else if self.start.is_some() && !equal && !weight {
            "Start must be used with equal or weight options\n".into()
        } else if self.default && self.context != 0 {
            clash("Default", "context")
        } else if self.delete && self.context == 0 {
            "Delete option requires context option\n".into()
        } else if self.delete && weight {
            clash("Delete", "weight")
        } else if self.delete && equal {
            clash("Delete", "equal")
        } else if self.delete && self.default {
            clash("Delete", "default")
        } else if self.delete && self.key.is_some() {
            clash("Delete", "hkey")
        } else {
            let nothing = !equal
                && !weight
                && !self.default
                && !self.delete
                && self.key.is_none()
                && self.hash.is_none()
                && self.input.is_none()
                && self.context == 0;
            return if nothing { Err(usage("")) } else { Ok(()) };
        };
        Err(refuse(why, 1))
    }
    /// The queue of each place of a table of this size.
    fn table(&self, size: u32) -> Result<Vec<u32>> {
        let start = self.start.unwrap_or(0);
        let Some(weights) = &self.weights else {
            return Ok((0..size).map(|i| start.wrapping_add(i % self.equal)).collect());
        };
        let sum: u64 = weights.iter().map(|w| u64::from(*w)).sum();
        if sum == 0 {
            return Err(refuse("At least one weight must be non-zero\n", 1));
        }
        if sum > size.into() {
            return Err(refuse(
                "Total weight exceeds the size of the indirection table\n",
                1,
            ));
        }
        // A queue's places end where its share, with those before it, does.
        let mut table = vec![];
        let mut shares = 0;
        for (queue, w) in (start..).zip(weights) {
            shares += u64::from(*w);
            let end = (u64::from(size) * shares).div_ceil(sum) as usize;
            table.resize(end, queue)
        }
        Ok(table)
    }
}
/// A key as it was typed, for a device whose keys have this many bytes.
fn key(word: &[u8], size: u32) -> Result<Vec<u8>> {
    let whole = word.split(|b| *b == b':').all(|part| part.len() == 2);
    let key = octets(word)
        .filter(|_| whole)
        .ok_or_else(|| refuse("Invalid RSS hash key format\n", 2))?;
    let n = key.len() as u32;
    let how = match n.cmp(&size) {
        std::cmp::Ordering::Equal => return Ok(key),
        std::cmp::Ordering::Greater => ("long", '>'),
        std::cmp::Ordering::Less => ("short", '<'),
    };
    Err(refuse(
        format!("Key is too {} for device ({n} {} {size})\n", how.0, how.1),
        2,
    ))
}
/// -X.
pub fn change(tool: &mut Tool, words: Words) -> Result<()> {
    const WHAT: &str = "Cannot set RX flow hash configuration";
    let w = Wanted::read(words)?;
    rings(tool, "Cannot get RX ring count", 1)?;
    let mut sizes = record(&[call::RSS], 24);
    run(
        tool,
        &mut sizes,
        "Cannot get RX flow hash indirection table size",
        1,
    )?;
    let (size, key_size) = (at(&sizes, 8), at(&sizes, 12));
    if size > 1 << 20 || key_size > 1 << 20 {
        return Err(bu_netcfg::invalid());
    }
    let secret = match w.key {
        Some(_) if key_size == 0 => {
            return Err(refuse(
                format!("{WHAT}:\n Hash key setting not supported\n"),
                1,
            ))
        }
        Some(word) => key(word, key_size)?,
        None => vec![],
    };
    let mut hash = 0;
    if let Some(name) = w.hash {
        let dev = tool.dev.clone();
        let names = match old::try_strings(tool, &dev, HASHES)? {
            Ok(names) => names,
            Err(e) => return Err(refusal("Cannot get hash functions names", &e, 1)),
        };
        let bit = names.iter().take(8).position(|n| n == name);
        let bit = bit.ok_or_else(|| {
            refuse([b"Unknown hash function: ", name, b"\n"].concat(), 1)
        })?;
        hash = 1 << bit
    }
    let table = if w.equal != 0 || w.weights.is_some() {
        Some(w.table(size)?)
    } else {
        // A table of no entries has the driver's own put back, or ends the
        // context.
        (w.default || w.delete).then(Vec::new)
    };
    let entries = table.as_ref().map_or(KEEP, |t| t.len() as u32);
    let mut data = record(&[call::RSS_SET, w.context, entries, secret.len() as u32], 24);
    data[16] = hash;
    data[17] = w.input.unwrap_or(SAME);
    data.extend(table.iter().flatten().flat_map(|q| q.to_ne_bytes()));
    data.extend(secret);
    run(tool, &mut data, WHAT, 1)?;
    if w.context == NEW {
        writeln!(tool.out, "New RSS context is {}", at(&data, 4) as i32)?
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_shared_by_weight() {
        let table = |words: &[&[u8]], size| Wanted::read(words).unwrap().table(size).unwrap();
        assert_eq!(table(&[b"equal", b"3"], 5), [0, 1, 2, 0, 1]);
        assert_eq!(table(&[b"weight", b"1", b"0", b"3"], 5), [0, 0, 2, 2, 2]);
        assert_eq!(table(&[b"weight", b"1", b"1", b"start", b"4"], 4), [4, 4, 5, 5]);
    }
}
