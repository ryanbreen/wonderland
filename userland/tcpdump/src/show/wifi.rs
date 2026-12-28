//! Wireless frames (IEEE 802.11), and the radiotap header that says how they were received.
use super::*;

const LE: fn([u8; 2]) -> u16 = u16::from_le_bytes;
/// The payload is encrypted.
const PROTECTED: u8 = 0x40;
const FLAGS: [(u8, &str); 6] = [
    (0x20, "More Data "),
    (0x04, "More Fragments "),
    (0x10, "Pwr Mgmt "),
    (0x08, "Retry "),
    (0x80, "Strictly Ordered "),
    (PROTECTED, "Protected "),
];

impl Show {
    /// One frame. `sum` says that its four bytes of checksum are there. The answer is the length
    /// of the header.
    pub(super) fn wifi(&mut self, p: Part<'_>, sum: bool) -> Done<usize> {
        self.wifi_padded(p, sum, false)
    }
    fn wifi_padded(&mut self, p: Part<'_>, sum: bool, pad: bool) -> Done<usize> {
        self.proto = "802.11";
        let mut p = p;
        if sum {
            if p.len < 4 {
                return Err(Cut);
            }
            // What was cut off was the checksum first.
            let len = p.len - 4;
            p = p.limit(len);
        }
        let (first, flags) = (p.u8(0)?, p.u8(1)?);
        let sub = first >> 4;
        let kind = first >> 2 & 3;
        let mut header = match kind {
            0 => 24,
            1 => match sub {
                7..=11 | 14 | 15 => 16,
                12 | 13 => 10,
                _ => 0,
            },
            2 => 24 + if flags & 3 == 3 { 6 } else { 0 } + if sub & 8 != 0 { 2 } else { 0 },
            _ => 0,
        };
        if pad {
            header = (header + 3) & !3;
        }
        if p.len < header || p.d.len() < header {
            return Err(Cut);
        }
        let before = self.header.unwrap_or(0);
        self.header = Some(before + header);
        // A control frame of an unknown kind shows nothing but that, and a poll has the
        // number of its association where others have a time.
        if self.opt.ether && self.opt.verbose > 0 && (kind != 1 || sub > 6 && sub != 10)
            && kind < 3 {
            for (bit, name) in FLAGS {
                if flags & bit != 0 {
                    self.o.s(name);
                }
            }
            say!(self, "{}us ", p.array(2).map(LE)?);
        }
        match kind {
            0 => self.management(p, sub, flags)?,
            1 => self.control(p, sub)?,
            2 => self.data(p, sub, flags, header)?,
            _ => say!(self, "unknown 802.11 frame type ({kind})"),
        }
        Ok(self.header.unwrap_or(header))
    }

    fn station(&mut self, label: &str, p: Part<'_>, at: usize) -> Done {
        self.o.s(label);
        self.mac(p.get(at, 6)?);
        self.o.c(b' ');
        Ok(())
    }

    fn control(&mut self, p: Part<'_>, sub: u8) -> Done {
        let ether = self.opt.ether;
        if ether {
            match sub {
                8 => {
                    self.station(" RA:", p, 4)?;
                    self.station("TA:", p, 10)?;
                    say!(
                        self,
                        "CTL({:x}) SEQ({}) ",
                        p.array(16).map(LE)?,
                        p.array(18).map(LE)?
                    );
                }
                9 | 11 => {
                    self.station("RA:", p, 4)?;
                    self.station("TA:", p, 10)?;
                }
                10 => {
                    self.station("BSSID:", p, 4)?;
                    self.station("TA:", p, 10)?;
                }
                12 | 13 => self.station("RA:", p, 4)?,
                14 | 15 => {
                    self.station("RA:", p, 4)?;
                    self.station("BSSID:", p, 10)?;
                }
                _ => {}
            }
        }
        let name = match sub {
            7 => "Control Wrapper",
            8 => "BAR",
            9 => "BA",
            10 => "Power Save-Poll",
            11 => "Request-To-Send",
            12 => "Clear-To-Send",
            13 => "Acknowledgment",
            14 => "CF-End",
            15 => "CF-End+CF-Ack",
            _ => {
                say!(self, "unknown 802.11 ctrl frame subtype ({sub})");
                return Ok(());
            }
        };
        self.o.s(name);
        match sub {
            10 => say!(self, " AID({:x})", p.array(2).map(LE)?),
            8 if !ether => {
                self.station(" RA:", p, 4)?;
                self.station("TA:", p, 10)?;
                say!(
                    self,
                    "CTL({:x}) SEQ({}) ",
                    p.array(16).map(LE)?,
                    p.array(18).map(LE)?
                );
            }
            11 if !ether => self.station(" TA:", p, 10)?,
            9 | 12..=15 if !ether => self.station(" RA:", p, 4)?,
            _ => {}
        }
        Ok(())
    }

    fn data(&mut self, p: Part<'_>, sub: u8, flags: u8, header: usize) -> Done {
        let fourth = p.get(24, 6).unwrap_or_default();
        let a = |n: usize| &p.d[4 + 6 * n..10 + 6 * n];
        // Which address is whose depends on where the frame goes.
        let (to, from, names): (&[u8], &[u8], &[(&str, &[u8])]) = match flags & 3 {
            0 => (
                a(0),
                a(1),
                &[("DA:", a(0)), ("SA:", a(1)), ("BSSID:", a(2))],
            ),
            1 => (
                a(2),
                a(1),
                &[("BSSID:", a(0)), ("SA:", a(1)), ("DA:", a(2))],
            ),
            2 => (
                a(0),
                a(2),
                &[("DA:", a(0)), ("BSSID:", a(1)), ("SA:", a(2))],
            ),
            _ => (
                a(2),
                fourth,
                &[("RA:", a(0)), ("TA:", a(1)), ("DA:", a(2)), ("SA:", fourth)],
            ),
        };
        if self.opt.ether {
            let word = ["", "CF Ack", "CF Poll", "CF Ack/Poll"][usize::from(sub & 3)];
            if sub & 8 != 0 {
                self.o.s(if word.is_empty() { "CF " } else { word });
                self.o.s("+QoS ");
            } else if !word.is_empty() {
                self.o.s(word);
                self.o.c(b' ');
            }
            for (name, address) in names {
                self.o.s(name);
                self.mac(address);
                self.o.c(b' ');
            }
        }
        // These subtypes carry nothing.
        if sub & 4 != 0 {
            return Ok(());
        }
        let inner = p.skip(header);
        if flags & PROTECTED != 0 {
            self.o.s("Data");
            return self.encrypted(inner);
        }
        let mut frame = [0; 12];
        frame[..6].copy_from_slice(to);
        frame[6..].copy_from_slice(from);
        self.llc(inner, Some(Part { d: &frame, len: 12 }))
            .map(|_| ())
    }
    fn encrypted(&mut self, p: Part<'_>) -> Done {
        let iv = p.array(0).map(u32::from_le_bytes)?;
        say!(
            self,
            " IV:{:x} Pad {:x} KeyID {:x}",
            iv & 0xff_ffff,
            iv >> 24 & 63,
            iv >> 30
        );
        Ok(())
    }

    fn management(&mut self, p: Part<'_>, sub: u8, flags: u8) -> Done {
        if self.opt.ether {
            self.station("BSSID:", p, 16)?;
            self.station("DA:", p, 4)?;
            self.station("SA:", p, 10)?;
        }
        let name = match sub {
            0 => "Assoc Request",
            1 => "Assoc Response",
            2 => "ReAssoc Request",
            3 => "ReAssoc Response",
            4 => "Probe Request",
            5 => "Probe Response",
            8 => "Beacon",
            9 => "ATIM",
            10 => "Disassociation",
            11 => "Authentication",
            12 => "DeAuthentication",
            13 => "Action",
            _ => "",
        };
        if name.is_empty() {
            say!(self, "Unhandled Management subtype({sub:x})");
        } else {
            self.o.s(name);
        }
        let from = p;
        let p = p.skip(24);
        if flags & PROTECTED != 0 {
            return self.encrypted(p);
        }
        let need = |n: usize| if p.len < n { Err(Cut) } else { p.need(n) };
        match sub {
            0 => {
                need(4)?;
                let said = elements(p.skip(4));
                self.network(&said);
                self.rates(&said);
                said.end
            }
            1 | 3 => {
                need(6)?;
                let (can, status, id) = (LE(p.array(0)?), LE(p.array(2)?), LE(p.array(4)?));
                let private = if can & 0x10 != 0 { " PRIVACY " } else { "" };
                say!(self, " AID({:x}) :{private}: ", id & 0x3fff);
                self.o.s(status_name(status));
                elements(p.skip(6)).end
            }
            2 => {
                need(10)?;
                let said = elements(p.skip(10));
                self.network(&said);
                self.o.s(" AP : ");
                self.mac(p.get(4, 6)?);
                said.end
            }
            4 => {
                let said = elements(p);
                self.network(&said);
                self.rates(&said);
                said.end
            }
            5 | 8 => {
                need(12)?;
                let can = LE(p.array(10)?);
                let said = elements(p.skip(12));
                self.network(&said);
                self.rates(&said);
                if sub == 8 {
                    self.o.s(if can & 1 != 0 { " ESS" } else { " IBSS" });
                }
                if let Some(channel) = said.channel {
                    say!(self, " CH: {channel}");
                }
                if can & 0x10 != 0 {
                    self.o.s(", PRIVACY");
                }
                said.end
            }
            10 | 12 => {
                need(2)?;
                let reason = LE(p.array(0)?);
                self.sender(from, sub == 12)?;
                self.o.s(": ");
                self.o
                    .s(name_of(REASONS, reason.into()).unwrap_or("Reserved"));
                Ok(())
            }
            11 => {
                need(6)?;
                let (way, turn, status) = (LE(p.array(0)?), LE(p.array(2)?), LE(p.array(4)?));
                let way_name = ["Open System", "Shared Key", "EAP"]
                    .get(usize::from(way))
                    .unwrap_or(&"Reserved");
                say!(self, " ({way_name})-{turn:x}");
                // Odd steps of a shared key carry the text of the challenge too.
                if way == 1 && matches!(turn, 2 | 3) {
                    self.o.s(" [Challenge Text] ");
                    if turn == 3 {
                        self.o.s(status_name(status));
                    }
                } else {
                    self.o.s(": ");
                    if turn % 2 == 1 {
                        self.o.s(status_name(status));
                    }
                }
                elements(p.skip(6)).end
            }
            13 => {
                need(2)?;
                let (group, action) = (p.u8(0)?, p.u8(1)?);
                self.sender(from, true)?;
                self.o.s(": ");
                self.action(group, action);
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn sender(&mut self, p: Part<'_>, told: bool) -> Done {
        if told && !self.opt.ether {
            self.o.s(" (");
            self.mac(p.get(10, 6)?);
            self.o.c(b')');
        }
        Ok(())
    }
    fn action(&mut self, group: u8, action: u8) {
        let known: &[&str] = match (group, action) {
            (3, _) => &["ADDBA Request", "ADDBA Response", "DELBA"],
            (7, _) => &["TxChWidth", "MIMOPwrSave"],
            (13, _) => &[
                "MeshLink",
                "HWMP",
                "Gate Announcement",
                "Congestion Control",
                "MCCA Setup Request",
                "MCCA Setup Reply",
                "MCCA Advertisement Request",
                "MCCA Advertisement",
                "MCCA Teardown",
            ],
            (14, _) => &["Proxy Update", "Proxy Update Confirmation"],
            (15, 1..) => &[
                "",
                "Peering Open",
                "Peering Confirm",
                "Peering Close",
                "Group Key Inform",
                "Group Key Acknowledge",
            ],
            _ => &[],
        };
        match group {
            0 => self.o.s("Spectrum Management "),
            1 => self.o.s("QoS "),
            2 => self.o.s("DLS "),
            3 => self.o.s("BA "),
            7 => self.o.s("HT "),
            13 => self.o.s("MeshAction "),
            14 => self.o.s("MultihopAction"),
            15 => self.o.s("SelfprotectAction "),
            127 => self.o.s("Vendor "),
            _ => say!(self, "Reserved({group}) "),
        }
        match known.get(usize::from(action)) {
            Some(name) => self.o.s(name),
            None => say!(self, "Act#{action}"),
        }
    }

    fn network(&mut self, said: &Elements<'_>) {
        if let Some(name) = said.name {
            self.o.s(" (");
            // The name ends at a zero byte, though it need not.
            self.o
                .text(name.split(|&c| c == 0).next().unwrap_or_default());
            self.o.c(b')');
        }
    }
    fn rates(&mut self, said: &Elements<'_>) {
        let Some(rates) = said.rates else { return };
        self.o.s(" [");
        for (i, &rate) in rates.iter().enumerate() {
            if i > 0 {
                self.o.c(b' ');
            }
            self.halves(rate & 127);
            if rate & 128 != 0 {
                self.o.c(b'*');
            }
        }
        self.o.s(" Mbit]");
    }
    /// A number of halves.
    fn halves(&mut self, n: u8) {
        self.o.dec(n / 2);
        self.o.s(if n % 2 == 1 { ".5" } else { ".0" });
    }
}

fn status_name(status: u16) -> &'static str {
    match name_of(STATUS, status.into()) {
        Some(name) => name,
        None if status < 60 => "Reserved",
        None => "n/a",
    }
}

/// What the elements of a management frame say, and whether they were all there.
struct Elements<'a> {
    name: Option<&'a [u8]>,
    rates: Option<&'a [u8]>,
    channel: Option<u8>,
    end: Done,
}
fn elements(mut p: Part<'_>) -> Elements<'_> {
    let mut said = Elements {
        name: None,
        rates: None,
        channel: None,
        end: Ok(()),
    };
    said.end = loop {
        if p.len == 0 {
            break Ok(());
        }
        let Ok(length) = p.u8(1).map(usize::from) else {
            break Err(Cut);
        };
        let Ok(body) = p.get(2, length) else {
            break Err(Cut);
        };
        match p.d[0] {
            0 if length > 32 => break Err(Cut),
            1 if length > 16 => break Err(Cut),
            5 if length > 254 => break Err(Cut),
            // The first of each kind counts.
            0 => said.name = said.name.or(Some(body)),
            1 if length > 0 => said.rates = said.rates.or(Some(body)),
            3 if length == 1 => said.channel = said.channel.or(Some(body[0])),
            _ => {}
        }
        p = p.skip(2 + length);
    };
    said
}

/// Fields of a radiotap header, each at a multiple of its own alignment.
struct Fields<'a> {
    d: &'a [u8],
    at: usize,
}
impl<'a> Fields<'a> {
    fn take(&mut self, align: usize, n: usize) -> Done<&'a [u8]> {
        let start = self.at.next_multiple_of(align);
        let bytes = self.d.get(start..start + n).ok_or(Cut)?;
        self.at = start + n;
        Ok(bytes)
    }
    fn byte(&mut self) -> Done<u8> {
        self.take(1, 1).map(|b| b[0])
    }
    fn two(&mut self) -> Done<u16> {
        self.take(2, 2).map(|b| LE([b[0], b[1]]))
    }
}

// Channel flags.
const TURBO: u32 = 0x10;
const CCK: u32 = 0x20;
const OFDM: u32 = 0x40;
const GHZ2: u32 = 0x80;
const GHZ5: u32 = 0x100;
const DYNAMIC: u32 = 0x400;
const HOPPING: u32 = 0x800;
const HALF: u32 = 0x4000;
const QUARTER: u32 = 0x8000;
const HT20: u32 = 0x10000;
const HT40_UP: u32 = 0x20000;
const HT40_DOWN: u32 = 0x40000;

impl Show {
    /// How a frame was received, and the frame behind that.
    pub(super) fn radiotap(&mut self, p: Part<'_>) -> Done<usize> {
        self.proto = "802.11_radio";
        if p.len < 8 {
            return Err(Cut);
        }
        p.need(8)?;
        let length = usize::from(LE(p.array(2)?));
        if length < 8 || p.len < length {
            return Err(Cut);
        }
        let head = p.get(0, length)?;
        let mut words = Vec::new();
        for word in head[4..].chunks_exact(4) {
            let word = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
            words.push(word);
            if word >> 31 == 0 {
                break;
            }
        }
        if words.last().is_none_or(|word| word >> 31 != 0) {
            return Err(Cut);
        }
        let mut fields = Fields {
            d: head,
            at: 4 + 4 * words.len(),
        };
        let mut flags = 0;
        let ht = words[0] & 1 << 19 != 0;
        // Each word has 31 bits of the name space that the one before it chose.
        let (mut base, mut own) = (Some(0), 0);
        'words: for &word in &words {
            let mut vendor = None;
            if let Some(base) = base {
                for bit in (0..29).filter(|bit| word & 1 << bit != 0) {
                    if !self.radio_field(base + bit, &mut fields, ht, &mut flags)? {
                        break 'words;
                    }
                }
                own = base;
            }
            if word & 1 << 30 != 0 {
                let head = fields.take(2, 6)?;
                vendor = Some(usize::from(LE([head[4], head[5]])));
                fields.take(1, vendor.unwrap_or(0))?;
            }
            base = match (vendor, word & 1 << 29 != 0) {
                (_, true) => Some(0),
                (Some(_), false) => None,
                (None, false) => base.map(|_| own + 32),
            };
        }
        self.header = Some(length);
        let inner = self.wifi_padded(p.skip(length), flags & 0x10 != 0, flags & 0x20 != 0)?;
        Ok(inner)
    }

    /// Show one field. `false` if it is not known, so that nothing behind it can be found.
    fn radio_field(
        &mut self,
        bit: u32,
        f: &mut Fields<'_>,
        ht: bool,
        flags: &mut u8,
    ) -> Done<bool> {
        match bit {
            0 => {
                let time = f
                    .take(8, 8)?
                    .try_into()
                    .map(u64::from_le_bytes)
                    .unwrap_or(0);
                say!(self, "{time}us tsft ");
            }
            1 => {
                *flags = f.byte()?;
                for (bit, name) in [
                    (1, "cfp "),
                    (2, "short preamble "),
                    (4, "wep "),
                    (8, "fragmented "),
                    (0x40, "bad-fcs "),
                ] {
                    if *flags & bit != 0 {
                        self.o.s(name);
                    }
                }
            }
            2 => match f.byte()? {
                rate @ 0x80..=0x8f => say!(self, "MCS {} ", rate & 15),
                rate => {
                    self.halves(rate);
                    self.o.s(" Mb/s ");
                }
            },
            3 => {
                let (frequency, flags) = (f.two()?, f.two()?);
                self.channel(frequency, flags.into(), ht);
            }
            4 => {
                let (set, pattern) = (f.byte()?, f.byte()?);
                say!(self, "fhset {set} fhpat {pattern} ");
            }
            5 => say!(self, "{}dBm signal ", f.byte()? as i8),
            6 => say!(self, "{}dBm noise ", f.byte()? as i8),
            7 => say!(self, "{} sq ", f.two()?),
            8 => say!(self, "{} tx power ", -i32::from(f.two()?)),
            9 => say!(self, "{}dB tx attenuation ", -i32::from(f.byte()? as i8)),
            10 => say!(self, "{}dBm tx power ", f.byte()? as i8),
            11 => say!(self, "antenna {} ", f.byte()?),
            12 => say!(self, "{}dB signal ", f.byte()?),
            13 => say!(self, "{}dB noise ", f.byte()?),
            14 => {
                f.two()?;
            }
            18 => {
                let b = f.take(4, 8)?;
                self.channel(
                    LE([b[4], b[5]]),
                    u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                    ht,
                );
            }
            19 => {
                let b = f.take(1, 3)?;
                self.high_throughput(b[0], b[1], b[2]);
            }
            20 => {
                f.take(4, 8)?;
            }
            21 => {
                let b = f.take(2, 12)?;
                self.very_high_throughput(b);
            }
            _ => {
                say!(self, "[bit {bit}] ");
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn channel(&mut self, frequency: u16, flags: u32, ht: bool) {
        say!(self, "{frequency} MHz ");
        let has = |bits: u32| flags & bits != 0;
        if ht {
            self.o.s("11n ");
        } else {
            let width = if has(HALF) {
                "/10Mhz "
            } else if has(QUARTER) {
                "/5Mhz "
            } else {
                " "
            };
            if has(GHZ2) && has(HOPPING) {
                self.o.s("FHSS ");
            }
            if has(GHZ5) && has(OFDM) {
                self.o.s("11a");
                self.o.s(width);
            }
            if has(GHZ2) && (has(OFDM) || has(DYNAMIC)) {
                self.o.s("11g");
                self.o.s(width);
            } else if has(GHZ2) && has(CCK) {
                self.o.s("11b ");
            }
            if has(TURBO) {
                self.o.s("Turbo ");
            }
        }
        if has(HT20) {
            self.o.s("ht/20 ");
        } else if has(HT40_DOWN) {
            self.o.s("ht/40- ");
        } else if has(HT40_UP) {
            self.o.s("ht/40+ ");
        }
    }
    /// Rates of 802.11n.
    fn high_throughput(&mut self, known: u8, flags: u8, index: u8) {
        const WIDTHS: [&str; 4] = ["20 MHz ", "40 MHz ", "20 MHz (L) ", "20 MHz (U) "];
        let wide = flags & 3 == 1;
        let short = flags & 4 != 0;
        if known & 7 == 7 {
            // The rate for one stream of the slowest kind, by the width and the guard interval.
            let unit = match (wide, short) {
                (false, false) => 6.5,
                (false, true) => 6.5 / 0.9,
                (true, false) => 13.5,
                (true, true) => 15.0,
            };
            let rate = match index {
                32 if wide => Some(if short { 6.0 / 0.9 } else { 6.0 }),
                32 => None,
                0..=31 => Some(unit * f64::from(STEPS[usize::from(index % 8)] * (index / 8 + 1))),
                _ => UNEVEN
                    .get(usize::from(index) - 33)
                    .map(|&n| unit * f64::from(n)),
            };
            if let Some(rate) = rate {
                say!(self, "{rate:.1} Mb/s ");
            }
        }
        if known & 2 != 0 {
            say!(self, "MCS {index} ");
        }
        if known & 1 != 0 {
            self.o.s(WIDTHS[usize::from(flags & 3)]);
        }
        if known & 4 != 0 {
            self.o.s(if short { "short GI " } else { "long GI " });
        }
        if known & 8 != 0 {
            self.o.s(if flags & 8 != 0 {
                "greenfield "
            } else {
                "mixed "
            });
        }
        if known & 16 != 0 {
            self.o.s(if flags & 16 != 0 {
                "LDPC FEC "
            } else {
                "BCC FEC "
            });
        }
        if known & 32 != 0 {
            say!(self, "RX-STBC{} ", flags >> 5 & 3);
        }
    }
    /// Rates of 802.11ac.
    fn very_high_throughput(&mut self, b: &[u8]) {
        const WIDTHS: [&str; 26] = [
            "20 MHz",
            "40 MHz",
            "20 MHz (L)",
            "20 MHz (U)",
            "80 MHz",
            "80 MHz (L)",
            "80 MHz (U)",
            "80 MHz (LL)",
            "80 MHz (LU)",
            "80 MHz (UL)",
            "80 MHz (UU)",
            "160 MHz",
            "160 MHz (L)",
            "160 MHz (U)",
            "160 MHz (LL)",
            "160 MHz (LU)",
            "160 MHz (UL)",
            "160 MHz (UU)",
            "160 MHz (LLL)",
            "160 MHz (LLU)",
            "160 MHz (LUL)",
            "160 MHz (UUU)",
            "160 MHz (ULL)",
            "160 MHz (ULU)",
            "160 MHz (UUL)",
            "160 MHz (UUU)",
        ];
        let known = LE([b[0], b[1]]);
        for user in 0..4 {
            let coded = b[4 + user];
            if coded & 15 != 0 {
                let code = if b[8] >> user & 1 != 0 { "LDPC" } else { "BCC" };
                say!(self, "User {user} MCS {} {code} FEC ", coded >> 4);
            }
        }
        if known & 0x40 != 0 {
            let width = b[3] & 31;
            match WIDTHS.get(usize::from(width)) {
                Some(name) => say!(self, "{name} "),
                None => say!(self, "unknown ({width}) "),
            }
        }
        if known & 4 != 0 {
            self.o.s(if b[2] & 4 != 0 {
                "short GI "
            } else {
                "long GI "
            });
        }
    }
}
/// How many times the slowest rate each of the eight schemes has.
const STEPS: [u8; 8] = [1, 2, 3, 4, 6, 8, 9, 10];
/// The same for the schemes from 33, whose streams differ.
const UNEVEN: [u8; 44] = [
    6, 8, 10, 9, 12, 15, 8, 10, 10, 12, 14, 14, 16, 12, 15, 15, 18, 21, 21, 24, 10, 12, 14, 12, 14,
    16, 18, 16, 18, 20, 20, 22, 15, 18, 21, 18, 21, 24, 27, 24, 27, 30, 30, 33,
];

/// Why a station leaves (IEEE 802.11, reason codes).
const REASONS: &[(u32, &str)] = &[
    (1, "Unspecified reason"),
    (2, "Previous authentication no longer valid"),
    (3, "Deauthenticated because sending STA is leaving (or has left) IBSS or ESS"),
    (4, "Disassociated due to inactivity"),
    (5, "Disassociated because AP is unable to handle all currently  associated STAs"),
    (6, "Class 2 frame received from nonauthenticated STA"),
    (7, "Class 3 frame received from nonassociated STA"),
    (8, "Disassociated because sending STA is leaving (or has left) BSS"),
    (9, "STA requesting (re)association is not authenticated with responding STA"),
    (10, "Disassociated because the information in the Power Capability element is unacceptable"),
    (11, "Disassociated because the information in the Supported Channels element is unacceptable"),
    (12, "Disassociated due to BSS transition management"),
    (13, "Invalid element, i.e., an element defined in this standard for which the content does not meet the specifications in Clause 9"),
    (14, "Message integrity code (MIC) failure"),
    (15, "4-Way Handshake timeout"),
    (16, "Group key handshake timeout"),
    (17, "Information element in 4-Way Handshake different from (Re)AssociationRequest/Probe Response/Beacon frame"),
    (18, "Invalid group cipher"),
    (19, "Invalid pairwise cipher"),
    (20, "Invalid AKMP"),
    (21, "Unsupported RSNE version"),
    (22, "Invalid RSNE capabilities"),
    (23, "IEEE 802.1X authentication failed"),
    (24, "Cipher suite rejected because of the security policy"),
    (25, "TDLS direct-link teardown due to TDLS peer STA unreachable via the TDLS direct link"),
    (26, "TDLS direct-link teardown for unspecified reason"),
    (27, "Disassociated because session terminated by SSP request"),
    (28, "Disassociated because of lack of SSP roaming agreement"),
    (29, "Requested service rejected because of SSP cipher suite or AKM requirement"),
    (30, "Requested service not authorized in this location"),
    (31, "TS deleted because QoS AP lacks sufficient bandwidth for this QoS STA due to a change in BSS service characteristics or operational mode (e.g. an HT BSS change from 40 MHz channel to 20 MHz channel)"),
    (32, "Disassociated for unspecified, QoS-related reason"),
    (33, "Disassociated because QoS AP lacks sufficient bandwidth for this QoS STA"),
    (34, "Disassociated because of excessive number of frames that need to be acknowledged, but are not acknowledged due to AP transmissions and/or poor channel conditions"),
    (35, "Disassociated because STA is transmitting outside the limits of its TXOPs"),
    (36, "Requested from peer STA as the STA is leaving the BSS (or resetting)"),
    (37, "Requested from peer STA as it does not want to use the mechanism"),
    (38, "Requested from peer STA as the STA received frames using the mechanism for which a set up is required"),
    (39, "Requested from peer STA due to time out"),
    (45, "Peer STA does not support the requested cipher suite"),
    (46, "In a DLS Teardown frame: The teardown was initiated by the DLS peer. In a Disassociation frame: Disassociated because authorized access limit reached"),
    (47, "In a DLS Teardown frame: The teardown was initiated by the AP. In a Disassociation frame: Disassociated due to external service requirements"),
    (48, "Invalid FT Action frame count"),
    (49, "Invalid pairwise master key identifier (PMKID)"),
    (50, "Invalid MDE"),
    (51, "Invalid FTE"),
    (52, "Mesh peering canceled for unknown reasons"),
    (53, "The mesh STA has reached the supported maximum number of peer mesh STAs"),
    (54, "The received information violates the Mesh Configuration policy configured in the mesh STA profile"),
    (55, "The mesh STA has received a Mesh Peering Close frame requesting to close the mesh peering"),
    (56, "The mesh STA has resent dot11MeshMaxRetries Mesh Peering Open frames, without receiving a Mesh Peering Confirm frame"),
    (57, "The confirmTimer for the mesh peering instance times out"),
    (58, "The mesh STA fails to unwrap the GTK or the values in the wrapped contents do not match"),
    (59, "The mesh STA receives inconsistent information about the mesh parameters between mesh peering Management frames"),
    (60, "The mesh STA fails the authenticated mesh peering exchange because due to failure in selecting either the pairwise ciphersuite or group ciphersuite"),
    (61, "The mesh STA does not have proxy information for this external destination"),
    (62, "The mesh STA does not have forwarding information for this destination"),
    (63, "The mesh STA determines that the link to the next hop of an active path in its forwarding information is no longer usable"),
    (64, "The Deauthentication frame was sent because the MAC address of the STA already exists in the mesh BSS"),
    (65, "The mesh STA performs channel switch to meet regulatory requirements"),
    (66, "The mesh STA performs channel switching with unspecified reason"),
];

/// How a request ended (IEEE 802.11, status codes).
const STATUS: &[(u32, &str)] = &[
    (0, "Successful"),
    (1, "Unspecified failure"),
    (2, "TDLS wakeup schedule rejected but alternative schedule provided"),
    (3, "TDLS wakeup schedule rejected"),
    (5, "Security disabled"),
    (6, "Unacceptable lifetime"),
    (7, "Not in same BSS"),
    (10, "Cannot Support all requested capabilities in the Capability Information field"),
    (11, "Reassociation denied due to inability to confirm that association exists"),
    (12, "Association denied due to reason outside the scope of this standard"),
    (13, "Responding STA does not support the specified authentication algorithm"),
    (14, "Received an Authentication frame with authentication transaction sequence number out of expected sequence"),
    (15, "Authentication rejected because of challenge failure"),
    (16, "Authentication rejected due to timeout waiting for next frame in sequence"),
    (17, "Association denied because AP is unable to handle additional associated STAs"),
    (18, "Association denied due to requesting STA not supporting all of the data rates in the BSSBasicRateSet parameter, the Basic HT-MCS Set field of the HT Operation parameter, or the Basic VHT-MCS and NSS Set field in the VHT Operation parameter"),
    (19, "Association denied due to requesting STA not supporting the short preamble option"),
    (22, "Association request rejected because Spectrum Management capability is required"),
    (23, "Association request rejected because the information in the Power Capability element is unacceptable"),
    (24, "Association request rejected because the information in the Supported Channels element is unacceptable"),
    (25, "Association denied due to requesting STA not supporting the Short Slot Time option"),
    (27, "Association denied because the requested STA does not support HT features"),
    (28, "R0KH unreachable"),
    (29, "Association denied because the requesting STA does not support the phased coexistence operation (PCO) transition time required by the AP"),
    (30, "Association request rejected temporarily; try again later"),
    (31, "Robust management frame policy violation"),
    (32, "Unspecified, QoS-related failure"),
    (33, "Association denied because QoS AP or PCP has insufficient bandwidth to handle another QoS STA"),
    (34, "Association denied due to excessive frame loss rates and/or poor conditions on current operating channel"),
    (35, "Association (with QoS BSS) denied because the requesting STA does not support the QoS facility"),
    (37, "The request has been declined"),
    (38, "The request has not been successful as one or more parameters have invalid values"),
    (39, "The allocation or TS has not been created because the request cannot be honored; however, a suggested TSPEC/DMG TSPEC is provided so that the initiating STA can attempt to set another allocation or TS with the suggested changes to the TSPEC/DMG TSPEC"),
    (40, "Invalid element, i.e., an element defined in this standard for which the content does not meet the specifications in Clause 9"),
    (41, "Invalid group cipher"),
    (42, "Invalid pairwise cipher"),
    (43, "Invalid AKMP"),
    (44, "Unsupported RSNE version"),
    (45, "Invalid RSNE capabilities"),
    (46, "Cipher suite rejected because of security policy"),
    (47, "The TS or allocation has not been created; however, the HC or PCP might be capable of creating a TS or allocation, in response to a request, after the time indicated in the TS Delay element"),
    (48, "Direct Link is not allowed in the BSS by policy"),
    (49, "The Destination STA is not present within this BSS"),
    (50, "The Destination STA is not a QoS STA"),
    (51, "Association denied because the listen interval is too large"),
    (52, "Invalid FT Action frame count"),
    (53, "Invalid pairwise master key identifier (PMKID)"),
    (54, "Invalid MDE"),
    (55, "Invalid FTE"),
    (56, "Requested TCLAS processing is not supported by the AP or PCP"),
    (57, "The AP or PCP has insufficient TCLAS processing resources to satisfy the request"),
    (58, "The TS has not been created because the request cannot be honored; however, the HC or PCP suggests that the STA transition to a different BSS to set up the TS"),
    (59, "GAS Advertisement Protocol not supported"),
];
