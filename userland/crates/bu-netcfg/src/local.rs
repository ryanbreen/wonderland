//! Unix sockets: the net/unix file of proc_pid_net(5).
use crate::kernel::{word, Attrs, Netlink, Request, DUMP};
use crate::{hex, invalid, num, Net, Result};
use std::collections::HashMap;

/// One row of the table.
pub struct Local<'a> {
    pub count: u32,
    pub bits: u32,
    pub kind: u32,
    pub state: u32,
    pub inode: u64,
    /// A path, or an abstract name after an @. Another user chose it, and it
    /// can hold any byte.
    pub path: &'a [u8],
}
/// The names that hold a newline, by the inodes of their sockets: how many
/// each one holds. The table cannot say, but sock_diag(7) can. A kernel without
/// it has no answer.
pub fn broken_names(net: &mut Net) -> HashMap<u64, usize> {
    // unix_diag_req: every state, and only the names.
    const BY_FAMILY: u16 = 20;
    const NAMES: u32 = 1;
    if net.fixture() || !net.answers(Netlink::SockDiag) {
        return HashMap::new();
    }
    let mut header = vec![1, 0, 0, 0];
    for n in [u32::MAX, 0, NAMES, u32::MAX, u32::MAX] {
        header.extend(n.to_ne_bytes())
    }
    let request = Request::new(BY_FAMILY, DUMP, &header);
    let answer = net.ask(Netlink::SockDiag, request);
    let list = answer.and_then(|a| a.check()).unwrap_or_default();
    let one = |body: &[u8]| {
        let name = Attrs::parse(body.get(16..)?).ok()?.get(0)?;
        let lines = name.iter().filter(|&&b| b == b'\n').count();
        (lines > 0).then_some((word(body, 4)?.into(), lines))
    };
    list.iter().filter_map(|m| one(&m.body)).collect()
}
/// The rows of the table. The kernel writes a name as it is, so one with a
/// newline makes a line that is no socket, or that looks like another one. The
/// names in `broken` take their whole lines. Without its name there, a line that
/// is no socket is an error by itself.
pub fn local_rows<'a>(
    data: &'a [u8],
    broken: &'a HashMap<u64, usize>,
) -> impl Iterator<Item = Result<Local<'a>>> {
    let line = |data: &[u8]| data.iter().position(|&b| b == b'\n').unwrap_or(data.len());
    let mut rest = data.get(line(data) + 1..).unwrap_or_default();
    std::iter::from_fn(move || {
        while rest.starts_with(b"\n") {
            rest = &rest[1..]
        }
        if rest.is_empty() {
            return None;
        }
        let mut end = line(rest);
        let mut row = Local::parse(&rest[..end]);
        if let Some(&more) = row.as_ref().ok().and_then(|r| broken.get(&r.inode)) {
            for _ in 0..more {
                end += rest.get(end + 1..).map_or(0, |next| 1 + line(next))
            }
            row = Local::parse(&rest[..end])
        }
        rest = rest.get(end + 1..).unwrap_or_default();
        Some(row)
    })
}
impl<'a> Local<'a> {
    fn parse(row: &'a [u8]) -> Result<Self> {
        let mut rest = row;
        let mut next = || {
            rest = rest.trim_ascii_start();
            let end = rest.iter().position(u8::is_ascii_whitespace);
            let (word, tail) = rest.split_at(end.unwrap_or(rest.len()));
            rest = tail;
            (!word.is_empty()).then_some(word).ok_or_else(invalid)
        };
        let _number = next()?;
        let count = hex(next()?)?;
        let _protocol = next()?;
        Ok(Self {
            count,
            bits: hex(next()?)?,
            kind: hex(next()?)?,
            state: hex(next()?)?,
            inode: num(next()?)?,
            // One separator, then the rest of the line, blanks and all.
            path: rest.get(1..).unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_the_rest_of_its_line() {
        let table = b"Num       RefCount Protocol Flags    Type St Inode Path\n\
            1: 00000002 00000000 00010000 0001 01    71 /tmp/my service.sock\n\
            2: 00000002 00000000 00010000 0001 01 72  \n\
            3: 00000003 00000000 00000000 0002 03 73\n\
            4: 00000002 00000000 00010000 0005 01 74 /tmp/two\nlines\n\
            5: 00000002 00000000 00010000 0005 01 75 @an abstract \n";
        type Rows<'a> = Vec<Option<(u64, &'a [u8])>>;
        fn read<'a>(table: &'a [u8], broken: &'a HashMap<u64, usize>) -> Rows<'a> {
            local_rows(table, broken)
                .map(|r| r.ok().map(|r| (r.inode, r.path)))
                .collect()
        }
        let mut expected: Rows = vec![
            Some((71, b"/tmp/my service.sock")),
            Some((72, b" ")),
            Some((73, b"")),
            Some((74, b"/tmp/two")),
            None,
            Some((75, b"@an abstract ")),
        ];
        assert_eq!(read(table, &HashMap::new()), expected);
        expected.splice(3..5, [Some((74, &b"/tmp/two\nlines"[..]))]);
        assert_eq!(read(table, &HashMap::from([(74, 1), (9, 2)])), expected);
    }
}
