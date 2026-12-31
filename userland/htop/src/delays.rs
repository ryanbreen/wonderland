//! How long a process has waited, which Linux says over generic netlink: Documentation/accounting
//! of the kernel, taskstats and taskstats-struct. It takes the right to administer the network.
use bu_sys::netcfg::{Channel, Netlink};

/// The controller of generic netlink, and what asks it for the number of a family by its name.
const CONTROLLER: u16 = 0x10;
const GET_FAMILY: u8 = 3;
const FAMILY_ID: u16 = 1;
const FAMILY_NAME: u16 = 2;
/// What asks for the record of one thread. The answer has a PID and a record in one attribute.
const GET: u8 = 1;
const PID: u16 = 1;
const PID_AND_RECORD: u16 = 4;
const RECORD: u16 = 3;

const REQUEST: u16 = 1;
const ERROR: u16 = 2;
const EPERM: i32 = 1;

fn number<const N: usize>(from: &[u8], at: usize) -> Option<[u8; N]> {
    from.get(at..at + N)?.try_into().ok()
}
/// A message with one attribute.
fn message(family: u16, sequence: u32, command: u8, kind: u16, value: &[u8]) -> Vec<u8> {
    let value_length = 4 + value.len();
    let length = 20 + value_length.next_multiple_of(4);
    let mut out = (length as u32).to_ne_bytes().to_vec();
    out.extend(family.to_ne_bytes());
    out.extend(REQUEST.to_ne_bytes());
    out.extend(sequence.to_ne_bytes());
    out.extend([0; 4]);
    out.extend([command, 1, 0, 0]);
    out.extend((value_length as u16).to_ne_bytes());
    out.extend(kind.to_ne_bytes());
    out.extend(value);
    out.resize(length, 0);
    out
}
/// The value of the first attribute of a kind.
fn attribute(mut data: &[u8], wanted: u16) -> Option<&[u8]> {
    loop {
        let length = u16::from_ne_bytes(number(data, 0)?) as usize;
        // The two highest bits say how the value is written.
        let kind = u16::from_ne_bytes(number(data, 2)?) & 0x3fff;
        let value = data.get(4..length)?;
        if kind == wanted {
            return Some(value);
        }
        data = data.get(length.next_multiple_of(4)..)?;
    }
}
enum Answer<'a> {
    Data(&'a [u8]),
    Error(i32),
    /// Of another request, or cut off.
    Other,
}
fn answer(raw: &[u8], sequence: u32) -> Answer<'_> {
    let read = || {
        let length = u32::from_ne_bytes(number(raw, 0)?) as usize;
        let kind = u16::from_ne_bytes(number(raw, 4)?);
        if u32::from_ne_bytes(number(raw, 8)?) != sequence {
            return None;
        }
        if kind == ERROR {
            return Some(Answer::Error(-i32::from_ne_bytes(number(raw, 16)?)));
        }
        raw.get(20..length).map(Answer::Data)
    };
    read().unwrap_or(Answer::Other)
}
/// Nanoseconds that a thread waited for a processor, for a disk, and for swap.
fn waited(record: &[u8]) -> Option<[u64; 3]> {
    let at = |at| number(record, at).map(u64::from_ne_bytes);
    Some([at(24)?, at(40)?, at(56)?])
}

/// The way to the kernel, which opens when a column first needs it.
#[derive(Default)]
pub struct Delays(Option<State>);
enum State {
    Closed,
    Open(Channel, u16),
}
impl Delays {
    pub fn of(&mut self, pid: u32) -> Option<[u64; 3]> {
        let state = self
            .0
            .get_or_insert_with(|| open().unwrap_or(State::Closed));
        let State::Open(channel, family) = state else {
            return None;
        };
        let request = message(*family, pid, GET, PID, &pid.to_ne_bytes());
        let raw = ask(channel, &request, pid);
        match raw.as_ref().map(|raw| answer(raw, pid)) {
            Some(Answer::Data(data)) => {
                waited(attribute(attribute(data, PID_AND_RECORD)?, RECORD)?)
            }
            Some(Answer::Error(EPERM)) => {
                *state = State::Closed;
                None
            }
            _ => None,
        }
    }
}
fn open() -> Option<State> {
    let mut channel = Channel::open(Netlink::Generic).ok()?;
    let request = message(CONTROLLER, 0, GET_FAMILY, FAMILY_NAME, b"TASKSTATS\0");
    let raw = ask(&mut channel, &request, 0)?;
    let Answer::Data(data) = answer(&raw, 0) else {
        return None;
    };
    let family = u16::from_ne_bytes(number(attribute(data, FAMILY_ID)?, 0)?);
    Some(State::Open(channel, family))
}
/// The kernel has answered when the request is sent, so nothing waits here.
fn ask(channel: &mut Channel, request: &[u8], sequence: u32) -> Option<Vec<u8>> {
    channel.send(request).ok()?;
    while let Ok(Some(raw)) = channel.waiting() {
        if !matches!(answer(&raw, sequence), Answer::Other) {
            return Some(raw);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrapped(kind: u16, value: &[u8]) -> Vec<u8> {
        let mut out = ((value.len() + 4) as u16).to_ne_bytes().to_vec();
        out.extend(kind.to_ne_bytes());
        out.extend(value);
        out.resize(out.len().next_multiple_of(4), 0);
        out
    }

    #[test]
    fn an_answer_has_its_numbers_and_a_damaged_one_none() {
        let mut record = vec![0; 80];
        for (at, n) in [(24, 7u64), (40, 1 << 40), (56, 9)] {
            record[at..at + 8].copy_from_slice(&n.to_ne_bytes());
        }
        let inside = [wrapped(PID, &5u32.to_ne_bytes()), wrapped(RECORD, &record)].concat();
        let data = [wrapped(9, b"abc"), wrapped(PID_AND_RECORD, &inside)].concat();
        let mut raw = message(0x26, 5, 2, 0, &[]);
        raw.truncate(20);
        raw.extend(&data);
        let length = (raw.len() as u32).to_ne_bytes();
        raw[..4].copy_from_slice(&length);
        let read = |raw: &[u8], sequence| match answer(raw, sequence) {
            Answer::Data(data) => waited(attribute(attribute(data, PID_AND_RECORD)?, RECORD)?),
            _ => None,
        };
        assert_eq!(read(&raw, 5), Some([7, 1 << 40, 9]));
        assert_eq!(read(&raw, 6), None);
        // Whatever is changed or cut off, reading it ends.
        for at in 0..raw.len() {
            assert_eq!(read(&raw[..at], 5), None);
            for byte in [0, 1, 3, 0x7f, 0xff] {
                let mut damaged = raw.clone();
                damaged[at] = byte;
                read(&damaged, 5);
            }
        }
    }
}
