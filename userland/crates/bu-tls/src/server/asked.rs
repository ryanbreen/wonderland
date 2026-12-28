//! What a client asks for in its first message (RFC 8446 section 4.1.2, and RFC 5246 section
//! 7.4.1.2).
use super::*;
use std::collections::BTreeSet;

/// Codes of two bytes each, as they stand in the message.
#[derive(Clone, Copy, Default)]
pub(super) struct Codes<'a>(pub(super) &'a [u8]);
impl Codes<'_> {
    pub(super) fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        let pairs = self.0.as_chunks::<2>().0;
        pairs.iter().map(|pair| u16::from_be_bytes(*pair))
    }
    pub(super) fn has(&self, code: u16) -> bool {
        self.iter().any(|own| own == code)
    }
}

/// The tickets of a client, and the proof that it has the key of each.
#[derive(Clone, Copy)]
pub(super) struct Offered<'a> {
    /// Each with its age (RFC 8446 section 4.2.11).
    pub(super) names: &'a [u8],
    pub(super) binders: &'a [u8],
    /// The bytes at the end of the message that the binders do not cover.
    pub(super) size: usize,
}

#[derive(Default)]
pub(super) struct Asked<'a> {
    pub(super) version: u16,
    pub(super) random: [u8; 32],
    pub(super) session: &'a [u8],
    pub(super) suites: Codes<'a>,
    /// Whether nothing but an empty compression is on the list.
    pub(super) is_plain: bool,
    pub(super) name: Option<Vec<u8>>,
    pub(super) wants_status: bool,
    pub(super) groups: Option<Codes<'a>>,
    pub(super) schemes: Option<Codes<'a>>,
    /// The forms of points, if it has any to tell.
    pub(super) has_points: bool,
    pub(super) protocols: Option<Vec<&'a [u8]>>,
    pub(super) outside: bool,
    pub(super) extended: bool,
    pub(super) ticket: Option<&'a [u8]>,
    pub(super) offered: Option<Offered<'a>>,
    pub(super) early: bool,
    pub(super) versions: Option<Codes<'a>>,
    /// Whether it takes a ticket up again only with a key exchange (section 4.2.9).
    pub(super) modes: Option<bool>,
    pub(super) shares: Option<Vec<(u16, &'a [u8])>>,
    /// Whether it knows of renegotiation (RFC 5746).
    pub(super) guarded: bool,
    /// Its transport parameters, if it comes over QUIC (RFC 9001 section 8.2).
    pub(super) parameters: Option<&'a [u8]>,
}

/// The host name of a server_name extension (RFC 6066 section 3), in small letters and without
/// a final dot.
fn host(mut value: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let mut list = vector(&mut value, 2)?;
    ensure(value.is_empty() && !list.is_empty())?;
    let mut found = None;
    while !list.is_empty() {
        let kind = number(&mut list, 1)?;
        let name = vector(&mut list, 2)?;
        if kind != 0 {
            continue;
        }
        let fits = (1..=255).contains(&name.len()) && !name.contains(&0);
        ensure(fits && found.is_none())?;
        found = Some(name.to_vec());
    }
    Ok(found)
}

impl<'a> Asked<'a> {
    /// Read the body of a ClientHello.
    pub(super) fn read(mut body: &'a [u8]) -> Result<Self, Failure> {
        let mut asked = Self {
            version: number(&mut body, 2)? as u16,
            ..Self::default()
        };
        asked.random.copy_from_slice(take(&mut body, 32)?);
        asked.session = vector(&mut body, 1)?;
        ensure(asked.session.len() <= 32)?;
        asked.suites = Codes(codes(&mut body)?);
        let compressions = vector(&mut body, 1)?;
        if !compressions.contains(&0) {
            return Err(Failure(47, "no compression specified"));
        }
        asked.is_plain = compressions == [0];
        asked.guarded = asked.suites.has(0x00ff);
        if body.is_empty() {
            return Ok(asked);
        }
        let mut extensions = vector(&mut body, 2)?;
        ensure(body.is_empty())?;
        let mut seen = BTreeSet::new();
        while !extensions.is_empty() {
            let kind = number(&mut extensions, 2)?;
            let value = vector(&mut extensions, 2)?;
            // Each comes once, and the tickets come last (section 4.2).
            if !seen.insert(kind) || asked.offered.is_some() {
                return Err(Failure(47, "bad extension"));
            }
            asked.extension(kind, value)?;
        }
        Ok(asked)
    }
    fn extension(&mut self, kind: usize, value: &'a [u8]) -> io::Result<()> {
        const QUIC: usize = PARAMETERS as usize;
        let mut rest = value;
        match kind {
            0 => {
                self.name = host(value)?;
                return Ok(());
            }
            5 => {
                self.wants_status = value.first() == Some(&1);
                return Ok(());
            }
            10 => self.groups = Some(Codes(codes(&mut rest)?)),
            11 => {
                ensure(vector(&mut rest, 1)?.contains(&0))?;
                self.has_points = true;
            }
            13 => self.schemes = Some(Codes(codes(&mut rest)?)),
            16 => {
                let mut list = vector(&mut rest, 2)?;
                let mut names = Vec::new();
                while !list.is_empty() {
                    let name = vector(&mut list, 1)?;
                    ensure(!name.is_empty())?;
                    names.push(name);
                }
                ensure(!names.is_empty())?;
                self.protocols = Some(names);
            }
            22 => self.outside = true,
            23 => self.extended = true,
            35 => {
                self.ticket = Some(value);
                return Ok(());
            }
            41 => {
                let names = vector(&mut rest, 2)?;
                let size = rest.len();
                let binders = vector(&mut rest, 2)?;
                self.offered = Some(Offered {
                    names,
                    binders,
                    size,
                });
            }
            42 => self.early = true,
            43 => {
                let list = vector(&mut rest, 1)?;
                ensure(!list.is_empty() && list.len() % 2 == 0)?;
                self.versions = Some(Codes(list));
            }
            45 => self.modes = Some(vector(&mut rest, 1)?.contains(&1)),
            51 => {
                let mut list = vector(&mut rest, 2)?;
                let mut shares = Vec::new();
                while !list.is_empty() {
                    let group = number(&mut list, 2)? as u16;
                    shares.push((group, vector(&mut list, 2)?));
                }
                self.shares = Some(shares);
            }
            QUIC => {
                self.parameters = Some(value);
                return Ok(());
            }
            // A client that has not agreed to anything yet has nothing to repeat.
            0xff01 => {
                ensure(vector(&mut rest, 1)?.is_empty())?;
                self.guarded = true;
            }
            _ => return Ok(()),
        }
        ensure(rest.is_empty())
    }
}
