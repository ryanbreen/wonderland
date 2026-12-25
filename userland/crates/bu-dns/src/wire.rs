//! DNS messages (RFC 1035, RFC 3597, and RFC 6891): names, records, and the
//! sections that hold them. A record keeps its data without compression.

pub use bu_inet::message::{name, Name, Reader};
use std::collections::HashSet;

/// Type numbers, their names, and the layout of their data. A layout spells
/// the fields that `text::rdata` prints one after another; `*` marks a type
/// that has its own code there, and an empty layout prints as RFC 3597 has it.
///
/// `1`, `2`, and `4` are numbers of that many bytes, `n` a name, `a` and `A`
/// addresses, `s` one string, `S` strings to the end, and `L` 64 bits in
/// groups of 16.
pub const TYPES: &[(u16, &str, &str)] = &[
    (1, "A", "a"),
    (2, "NS", "n"),
    (3, "MD", "n"),
    (4, "MF", "n"),
    (5, "CNAME", "n"),
    (6, "SOA", "*"),
    (7, "MB", "n"),
    (8, "MG", "n"),
    (9, "MR", "n"),
    (10, "NULL", ""),
    (11, "WKS", "*"),
    (12, "PTR", "n"),
    (13, "HINFO", "ss"),
    (14, "MINFO", "nn"),
    (15, "MX", "2n"),
    (16, "TXT", "S"),
    (17, "RP", "nn"),
    (18, "AFSDB", "2n"),
    (19, "X25", "s"),
    (20, "ISDN", "S"),
    (21, "RT", "2n"),
    (22, "NSAP", "*"),
    (23, "NSAP-PTR", "n"),
    (24, "SIG", "*"),
    (25, "KEY", "*"),
    (26, "PX", "2nn"),
    (27, "GPOS", "sss"),
    (28, "AAAA", "A"),
    (29, "LOC", "*"),
    (30, "NXT", "*"),
    (31, "EID", "*"),
    (32, "NIMLOC", "*"),
    (33, "SRV", "222n"),
    (34, "ATMA", "*"),
    (35, "NAPTR", "22sssn"),
    (36, "KX", "2n"),
    (37, "CERT", "*"),
    (38, "A6", "*"),
    (39, "DNAME", "n"),
    (40, "SINK", "*"),
    (41, "OPT", ""),
    (42, "APL", "*"),
    (43, "DS", "*"),
    (44, "SSHFP", "*"),
    (45, "IPSECKEY", "*"),
    (46, "RRSIG", "*"),
    (47, "NSEC", "*"),
    (48, "DNSKEY", "*"),
    (49, "DHCID", "*"),
    (50, "NSEC3", "*"),
    (51, "NSEC3PARAM", "*"),
    (52, "TLSA", "*"),
    (53, "SMIMEA", "*"),
    (55, "HIP", "*"),
    (56, "NINFO", "S"),
    (57, "RKEY", "*"),
    (58, "TALINK", "nn"),
    (59, "CDS", "*"),
    (60, "CDNSKEY", "*"),
    (61, "OPENPGPKEY", "*"),
    (62, "CSYNC", "*"),
    (63, "ZONEMD", "*"),
    (64, "SVCB", "*"),
    (65, "HTTPS", "*"),
    (66, "DSYNC", "*"),
    (67, "HHIT", "*"),
    (68, "BRID", "*"),
    (99, "SPF", "S"),
    (100, "UINFO", ""),
    (101, "UID", ""),
    (102, "GID", ""),
    (103, "UNSPEC", ""),
    (104, "NID", "2L"),
    (105, "L32", "2a"),
    (106, "L64", "2L"),
    (107, "LP", "2n"),
    (108, "EUI48", "*"),
    (109, "EUI64", "*"),
    (249, "TKEY", "*"),
    (250, "TSIG", "*"),
    (251, "IXFR", ""),
    (252, "AXFR", ""),
    (253, "MAILB", ""),
    (254, "MAILA", ""),
    (255, "ANY", ""),
    (256, "URI", "*"),
    (257, "CAA", "*"),
    (258, "AVC", "S"),
    (259, "DOA", "*"),
    (260, "AMTRELAY", "*"),
    (261, "RESINFO", "S"),
    (262, "WALLET", "S"),
    (32768, "TA", "*"),
    (32769, "DLV", "*"),
];
pub const NS: u16 = 2;
pub const CNAME: u16 = 5;
pub const SOA: u16 = 6;
pub const PTR: u16 = 12;
pub const AAAA: u16 = 28;
pub const OPT: u16 = 41;
pub const TSIG: u16 = 250;
pub const IXFR: u16 = 251;
pub const AXFR: u16 = 252;
pub const ANY: u16 = 255;

/// A number after a word, as in TYPE65400 and CLASS3.
fn numbered(text: &str, word: &str) -> Option<u16> {
    let start = text.get(..word.len())?;
    let digits = &text[word.len()..];
    (start.eq_ignore_ascii_case(word) && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}
pub fn type_name(ty: u16) -> String {
    match TYPES.iter().find(|t| t.0 == ty) {
        Some(t) => t.1.into(),
        None => format!("TYPE{ty}"),
    }
}
pub fn type_number(text: &str) -> Option<u16> {
    let known = TYPES.iter().find(|t| t.1.eq_ignore_ascii_case(text));
    known.map(|t| t.0).or_else(|| numbered(text, "TYPE"))
}
fn layout(ty: u16) -> &'static str {
    TYPES.iter().find(|t| t.0 == ty).map_or("", |t| t.2)
}
pub fn class_name(class: u16) -> String {
    match class {
        1 => "IN".into(),
        3 => "CH".into(),
        4 => "HS".into(),
        254 => "NONE".into(),
        255 => "ANY".into(),
        _ => format!("CLASS{class}"),
    }
}
pub fn class_number(text: &str) -> Option<u16> {
    let names = [
        ("IN", 1),
        ("CH", 3),
        ("CHAOS", 3),
        ("HS", 4),
        ("HESIOD", 4),
        ("NONE", 254),
        ("ANY", 255),
    ];
    let known = names.iter().find(|n| n.0.eq_ignore_ascii_case(text));
    known.map(|n| n.1).or_else(|| numbered(text, "CLASS"))
}

/// A name's text, always with its final dot.
pub fn name_text(name: &[u8]) -> String {
    shown_name(name, false)
}
/// The same, with labels in their own letters where they stand for some.
pub fn shown_name(name: &[u8], letters: bool) -> String {
    let mut out = String::new();
    let mut at = 0;
    while let Some(&len) = name.get(at).filter(|n| **n != 0) {
        let end = at + 1 + usize::from(len);
        let label = &name[at + 1..end];
        let own = letters.then(|| bu_idn::letters(label)).flatten();
        let label = match &own {
            Some(own) => {
                out += own;
                &[]
            }
            None => label,
        };
        for &b in label {
            match b {
                b'"' | b'(' | b')' | b'.' | b';' | b'\\' | b'@' | b'$' => {
                    out.push('\\');
                    out.push(b.into());
                }
                b'!'..=b'~' => out.push(b.into()),
                _ => out += &format!("\\{b:03}"),
            }
        }
        out.push('.');
        at = end;
    }
    if out.is_empty() {
        out.push('.');
    }
    out
}
/// A name's text without the final dot, which only the root keeps.
pub fn undotted(text: &str) -> &str {
    match text {
        "." => text,
        _ => text.strip_suffix('.').unwrap_or(text),
    }
}
/// The length of the name that starts `data`.
pub fn name_len(data: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        let len = usize::from(*data.get(at)?);
        at += 1 + len;
        if len == 0 {
            return Some(at);
        }
    }
}

#[derive(Clone, Debug)]
pub struct Record {
    pub name: Name,
    pub ty: u16,
    pub class: u16,
    pub ttl: u32,
    pub data: Vec<u8>,
}
pub struct Question {
    pub name: Name,
    pub ty: u16,
    pub class: u16,
}
#[derive(Default)]
pub struct Message {
    pub id: u16,
    pub flags: u16,
    pub counts: [u16; 4],
    pub questions: Vec<Question>,
    pub sections: [Vec<Record>; 3],
    pub opt: Option<Record>,
    /// The TSIG record and where it starts in the message.
    pub tsig: Option<(Record, usize)>,
    /// The bytes after the last thing that could be read.
    pub left: usize,
    pub broken: Option<Fault>,
}
/// What is wrong with a message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fault {
    pub why: &'static str,
    /// Whether dig shows what could be read all the same.
    pub mild: bool,
}
impl From<&'static str> for Fault {
    fn from(why: &'static str) -> Self {
        let mild = why.ends_with("end of input");
        Self { why, mild }
    }
}
const ODD: Fault = Fault {
    why: "FORMERR",
    mild: true,
};
/// A record's data with the names in it uncompressed. Only the types from RFC
/// 1035 may compress them, but a server may do so in the later ones too.
fn expand(ty: u16, r: &mut Reader, end: usize) -> Result<Vec<u8>, &'static str> {
    let layout = match ty {
        SOA => "nn",
        24 | 46 => "2114442n",
        47 => "n",
        _ => layout(ty),
    };
    let mut out = Vec::new();
    if layout.contains('n') {
        for field in layout.bytes() {
            match field {
                b'n' => out.extend(r.name()?),
                b's' => {
                    let len = r.byte()?;
                    out.push(len);
                    out.extend(r.take(len.into())?);
                }
                n => out.extend(r.take(usize::from(n - b'0'))?),
            }
            if r.at > end {
                return Err("FORMERR");
            }
        }
    }
    out.extend(r.take(end - r.at)?);
    Ok(out)
}
impl Message {
    /// Read a message. When its records end early, what came before them stays.
    pub fn read(bytes: &[u8]) -> Self {
        let mut m = Self::default();
        let mut r = Reader { bytes, at: 0 };
        m.broken = m.fill(&mut r).err();
        m.left = bytes.len() - r.at.min(bytes.len());
        m
    }
    fn fill(&mut self, r: &mut Reader) -> Result<(), Fault> {
        (self.id, self.flags) = (r.word()?, r.word()?);
        for count in &mut self.counts {
            *count = r.word()?;
        }
        for _ in 0..self.counts[0] {
            self.questions.push(Question {
                name: r.name()?,
                ty: r.word()?,
                class: r.word()?,
            });
        }
        // More than one question may only ask for other types of one name.
        let mut types = HashSet::new();
        let odd = self
            .questions
            .iter()
            .any(|q| !q.name.eq_ignore_ascii_case(&self.questions[0].name) || !types.insert(q.ty));
        // A question about any class leaves it to the first record.
        let own = self.questions.first().map(|q| q.class);
        let mut own = own.filter(|class| *class != ANY);
        for section in 0..3 {
            for _ in 0..self.counts[section + 1] {
                let start = r.at;
                let name = r.name()?;
                let (ty, class, ttl) = (r.word()?, r.word()?, r.long()?);
                let end = usize::from(r.word()?);
                let end = Some(r.at + end)
                    .filter(|e| *e <= r.bytes.len())
                    .ok_or("unexpected end of input")?;
                // All of a message is about one class. An UPDATE's records
                // have others, for what is to go.
                let free = matches!(ty, OPT | TSIG) || self.opcode() == 5;
                if !free && *own.get_or_insert(class) != class {
                    return Err(ODD);
                }
                // What follows data that cannot be read starts with that data.
                let whole = r.at;
                let data = expand(ty, r, end).inspect_err(|_| r.at = whole)?;
                let record = Record {
                    name,
                    ty,
                    class,
                    ttl,
                    data,
                };
                match ty {
                    OPT if section == 2 => self.opt = Some(record),
                    TSIG if section == 2 => self.tsig = Some((record, start)),
                    _ => {
                        crate::text::check(&record).inspect_err(|_| r.at = whole)?;
                        self.sections[section].push(record)
                    }
                }
            }
        }
        match odd {
            true => Err(ODD),
            false => Ok(()),
        }
    }
    pub fn opcode(&self) -> u16 {
        self.flags >> 11 & 15
    }
    /// The header's code, with the upper bits that the OPT record carries.
    pub fn rcode(&self) -> u16 {
        let upper = self.opt.as_ref().map_or(0, |o| o.ttl >> 24);
        (upper as u16) << 4 | self.flags & 15
    }
    /// The records of a section as BIND prints them. The order of a transfer's
    /// has a meaning: in one of changes, the SOA records say what goes and what
    /// comes. The later messages of one may come without the question, so the
    /// order stays when there is none. A zone has one SOA record, so more of them
    /// tell of a transfer too.
    pub fn records(&self, section: usize) -> Vec<&Record> {
        let records = &self.sections[section];
        let transfer = |q: &Question| matches!(q.ty, IXFR | AXFR);
        let asked = self.questions.is_empty() || self.questions.iter().any(transfer);
        match asked || records.iter().filter(|r| r.ty == SOA).count() > 1 {
            true => records.iter().collect(),
            false => grouped(records),
        }
    }
}
/// The order that BIND prints: a name's records of one type stand together,
/// where the first of them was.
fn grouped(records: &[Record]) -> Vec<&Record> {
    let covers = |r: &Record| match r.ty {
        24 | 46 => r.data.get(..2).map(<[u8]>::to_vec),
        _ => None,
    };
    let mut names: Vec<(&Name, Vec<Vec<&Record>>)> = Vec::new();
    for r in records {
        let at = names.iter().position(|n| n.0.eq_ignore_ascii_case(&r.name));
        let at = at.unwrap_or_else(|| {
            names.push((&r.name, Vec::new()));
            names.len() - 1
        });
        let sets = &mut names[at].1;
        let same = |s: &&mut Vec<&Record>| {
            (s[0].ty, s[0].class) == (r.ty, r.class) && covers(s[0]) == covers(r)
        };
        match sets.iter_mut().find(same) {
            Some(set) => set.push(r),
            None => sets.push(vec![r]),
        }
    }
    names.into_iter().flat_map(|n| n.1).flatten().collect()
}
