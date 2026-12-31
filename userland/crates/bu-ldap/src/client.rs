use super::*;

/// The attributes of an entry that a search found.
#[derive(Debug, Default)]
pub struct Attributes(Vec<(Vec<u8>, Vec<Vec<u8>>)>);
impl Attributes {
    fn read(entry: &[u8]) -> Result<Self> {
        let mut parts = Values(entry);
        parts.take(BYTES)?;
        let mut all = Vec::new();
        let mut rest = Values(parts.take(LIST)?);
        while !rest.0.is_empty() {
            let mut own = Values(rest.take(LIST)?);
            let name = own.take(BYTES)?.to_vec();
            let mut each = Values(own.take(SET)?);
            let mut values = Vec::new();
            while !each.0.is_empty() {
                values.push(each.take(BYTES)?.to_vec());
            }
            all.push((name, values));
        }
        Ok(Self(all))
    }
    /// The values of an attribute, whose name is the same in capital letters.
    pub fn of(&self, name: &str) -> &[Vec<u8>] {
        let fits = |own: &&(Vec<u8>, _)| own.0.eq_ignore_ascii_case(name.as_bytes());
        self.0.iter().find(fits).map_or(&[], |own| &own.1)
    }
    pub fn first(&self, name: &str) -> Option<&[u8]> {
        self.of(name).first().map(Vec::as_slice)
    }
}

/// A session with a server. All that it says together may have so many bytes.
pub struct Client<S> {
    stream: S,
    left: usize,
    count: u32,
}
impl<S: Read + Write> Client<S> {
    pub fn new(stream: S, most: usize) -> Self {
        let (left, count) = (most, 0);
        Self {
            stream,
            left,
            count,
        }
    }
    /// The connection, for what comes after the messages.
    pub fn into_stream(self) -> S {
        self.stream
    }
    fn ask(&mut self, request: &[u8]) -> io::Result<()> {
        self.count += 1;
        let own = value(LIST, &[&number(self.count), request]);
        self.stream.write_all(&own)?;
        self.stream.flush()
    }
    /// The next message of the server. No more is read than belongs to it.
    fn message(&mut self) -> io::Result<Vec<u8>> {
        let mut head = vec![0; 2];
        self.stream.read_exact(&mut head)?;
        let more = match head[1] {
            0..=0x80 => 0,
            own => usize::from(own & 0x7f).min(8),
        };
        head.resize(2 + more, 0);
        self.stream.read_exact(&mut head[2..])?;
        let Some((LIST, start, end)) = frame(&head)? else {
            return Err(Damaged::Broken.into());
        };
        self.left = self.left.checked_sub(end).ok_or(Damaged::Large)?;
        let size = end - start;
        let mut own = Vec::new();
        (&mut self.stream).take(size as u64).read_to_end(&mut own)?;
        match own.len() == size {
            true => Ok(own),
            false => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
    /// The next answer to the last request (section 4.1.1), and what it is.
    fn answer(&mut self) -> io::Result<(u8, Vec<u8>)> {
        loop {
            let own = self.message()?;
            let mut own = Values(&own);
            let id = own.number(NUMBER)?;
            let (kind, own) = own.next()?.ok_or(Damaged::Broken)?;
            match id {
                // The server says that it leaves (section 4.4.1).
                0 => return Err(io::ErrorKind::ConnectionAborted.into()),
                _ if id == self.count => return Ok((kind, own.to_vec())),
                _ => {}
            }
        }
    }
    /// Send a request that has one answer, of this kind.
    pub fn done(&mut self, request: &[u8], kind: u8) -> io::Result<End> {
        self.ask(request)?;
        match self.answer()? {
            (own, bytes) if own == kind => Ok(End::read(&bytes)?),
            _ => Err(Damaged::Broken.into()),
        }
    }
    /// Send a search, and get what it finds.
    pub fn find(&mut self, request: &[u8]) -> io::Result<(Vec<Attributes>, End)> {
        self.ask(request)?;
        let mut all = Vec::new();
        loop {
            match self.answer()? {
                (ENTRY, own) => all.push(Attributes::read(&own)?),
                (DONE, own) => return Ok((all, End::read(&own)?)),
                (REFERENCE | INTERIM, _) => {}
                _ => return Err(Damaged::Broken.into()),
            }
        }
    }
    /// Tell the server that this is the end.
    pub fn leave(mut self) {
        // It hears that in any case, when the connection ends.
        let _ = self.ask(&UNBIND);
    }
}

#[cfg(test)]
struct Line<'a>(&'a [u8]);
#[cfg(test)]
impl Read for Line<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out)
    }
}
#[cfg(test)]
impl Write for Line<'_> {
    fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
        Ok(raw.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn a_damaged_answer_ends() {
    let say = |id, own: &[u8]| value(LIST, &[&number(id), own]);
    let end = [value(CHOICE, &[&[0]]), each(&["", "well"])].concat();
    let own = attribute(&("pgpKeyID", vec![b"ABCD".to_vec(), b"EF".to_vec()]));
    let entry = value(ENTRY, &[&value(BYTES, &[b"cn=a"]), &value(LIST, &[&own])]);
    let all = [
        say(7, &value(DONE, &[&end])),
        say(1, &entry),
        say(1, &value(REFERENCE, &[b"\x04\x01a"])),
        say(1, &entry),
        say(1, &value(DONE, &[&end])),
    ];
    let good = all.concat();
    let find = |raw: &[u8]| Client::new(Line(raw), 1 << 16).find(&[]);
    let (found, end) = find(&good).unwrap();
    assert_eq!((found.len(), end.code, &end.text[..]), (2, 0, &b"well"[..]));
    assert_eq!(found[1].of("PGPKEYID"), [b"ABCD".to_vec(), b"EF".to_vec()]);
    assert_eq!(found[1].first("none"), None);
    // One that claims more than anybody wants is not waited for.
    let large = find(b"\x30\x84\x10\0\0\0").unwrap_err();
    assert_eq!(large.kind(), io::ErrorKind::InvalidData);
    bu_damage::run("ldap", 40_000, 1 << 18, &[good], |raw| {
        let _ = find(raw);
    });
}
