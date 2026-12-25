//! Unix sockets: the net/unix file of proc_pid_net(5).
use crate::{hex, invalid, num, Result};

/// One row of the table.
pub struct Local<'a> {
    pub count: u32,
    pub bits: u32,
    pub kind: u32,
    pub state: u32,
    pub inode: u64,
    /// A path, or an abstract name after an @. Another user chose it, and it
    /// can hold any byte but a newline.
    pub path: &'a [u8],
}
/// The rows of the table. The kernel writes a name as it is, so one with a
/// newline makes a line that is no socket: that one is an error by itself.
pub fn local_rows(data: &[u8]) -> impl Iterator<Item = Result<Local<'_>>> {
    let rows = data.split(|&b| b == b'\n').skip(1);
    rows.filter(|r| !r.is_empty()).map(Local::parse)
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
        let rows: Vec<_> = local_rows(table)
            .map(|r| r.ok().map(|r| (r.inode, r.path)))
            .collect();
        let expected: [Option<(u64, &[u8])>; 6] = [
            Some((71, b"/tmp/my service.sock")),
            Some((72, b" ")),
            Some((73, b"")),
            Some((74, b"/tmp/two")),
            None,
            Some((75, b"@an abstract ")),
        ];
        assert_eq!(rows, expected);
    }
}
