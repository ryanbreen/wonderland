//! The 48-byte header of RFC 5905 section 7.3.
use crate::stamp::{long, short, Stamp};

pub(super) const HEADER: usize = 48;
/// The modes that this program uses.
pub(super) const CLIENT: u8 = 3;
pub(super) const SERVER: u8 = 4;
pub(super) const CONTROL: u8 = 6;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Packet {
    pub leap: u8,
    pub version: u8,
    pub mode: u8,
    pub stratum: u8,
    pub poll: i8,
    pub precision: i8,
    pub root_delay: f64,
    pub root_dispersion: f64,
    pub refid: [u8; 4],
    pub reference: Stamp,
    pub origin: Stamp,
    pub receive: Stamp,
    pub transmit: Stamp,
}

impl Packet {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let b = bytes.get(..HEADER)?;
        Some(Self {
            leap: b[0] >> 6,
            version: b[0] >> 3 & 7,
            mode: b[0] & 7,
            stratum: b[1],
            poll: b[2] as i8,
            precision: b[3] as i8,
            root_delay: long(&b[4..8]),
            root_dispersion: long(&b[8..12]),
            refid: b[12..16].try_into().unwrap(),
            reference: Stamp::read(&b[16..24]),
            origin: Stamp::read(&b[24..32]),
            receive: Stamp::read(&b[32..40]),
            transmit: Stamp::read(&b[40..48]),
        })
    }
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = vec![
            self.leap << 6 | self.version << 3 | self.mode,
            self.stratum,
            self.poll as u8,
            self.precision as u8,
        ];
        out.extend(short(self.root_delay));
        out.extend(short(self.root_dispersion));
        out.extend(self.refid);
        for stamp in [self.reference, self.origin, self.receive, self.transmit] {
            out.extend(stamp.0.to_be_bytes());
        }
        out
    }
}

/// How a reference identifier is shown: an address, or the letters that a
/// primary server or a kiss-o'-death packet has there.
pub(super) fn refid(refid: [u8; 4], stratum: u8) -> String {
    if (2..16).contains(&stratum) {
        return std::net::Ipv4Addr::from(refid).to_string();
    }
    let text = refid.iter().take_while(|b| **b != 0);
    text.map(|b| if b.is_ascii_graphic() { *b as char } else { '.' }).collect()
}
