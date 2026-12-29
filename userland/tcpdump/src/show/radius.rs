//! RADIUS: who may use the network (RFC 2865, 2866, 2868, 2869, 3162, and 5176).
use super::*;

/// How the value of an attribute reads.
#[derive(Clone, Copy)]
enum How {
    /// Nothing that a person can read, or a secret.
    Hidden,
    Text,
    /// Text with a tag that tells tunnels apart.
    TaggedText,
    Password,
    Number,
    /// A number, with another word for 0.
    NumberOr(&'static str),
    Tagged,
    Address,
    /// An address, with words for two that have a meaning.
    Chosen,
    Name(&'static [(u32, &'static str)]),
    TaggedName(&'static [(u32, &'static str)]),
    Time,
    Date,
    Vlan,
    VlanName,
    Challenge,
    Apple,
    AppleResponse,
    Six,
    Prefix,
    Cause,
    Eap,
    Vendor,
    Operator,
    Place,
    PlaceData,
    PlaceRules,
}
use How::*;

const CODES: &[(u32, &str)] = &[
    (1, "Access-Request"),
    (2, "Access-Accept"),
    (3, "Access-Reject"),
    (4, "Accounting-Request"),
    (5, "Accounting-Response"),
    (11, "Access-Challenge"),
    (12, "Status-Server"),
    (13, "Status-Client"),
    (40, "Disconnect-Request"),
    (41, "Disconnect-ACK"),
    (42, "Disconnect-NAK"),
    (43, "CoA-Request"),
    (44, "CoA-ACK"),
    (45, "CoA-NAK"),
];

impl Show {
    pub(super) fn radius(&mut self, p: Part<'_>) -> Done {
        self.proto = "radius";
        p.need(20)?;
        let (code, id, length) = (p.u8(0)?, p.u8(1)?, p.size(2)?);
        if length < 20 {
            return Err(Cut);
        }
        // What is behind the length that the message has is not a part of it.
        let p = p.limit(length);
        let length = p.len;
        if self.opt.verbose == 0 {
            self.o.s("RADIUS, ");
            self.named(CODES, code, "Unknown Command");
            say!(self, " ({code}), id: 0x{id:02x} length: {length}");
            return Ok(());
        }
        say!(self, "RADIUS, length: {length}\n\t");
        self.named(CODES, code, "Unknown Command");
        say!(self, " ({code}), id: 0x{id:02x}, Authenticator: ");
        self.o.hexes(p.get(4, 16)?);
        let mut rest = p.skip(20);
        while !rest.d.is_empty() {
            self.proto = "radius";
            let (kind, length) = (rest.u8(0)?, usize::from(rest.u8(1)?));
            let (name, how) = attribute(kind);
            say!(self, "\n\t  {name} Attribute ({kind}), length: {length}");
            if length < 2 {
                self.o.s(" (bogus, must be >= 2)");
                return Ok(());
            }
            if length > rest.d.len() {
                self.o.s(" (bogus, goes past end of packet)");
                return Ok(());
            }
            self.o.s(", Value: ");
            let value = rest.slice(2, length - 2);
            if length > 2 {
                if self.attribute_value(how, value).is_err() {
                    self.cut();
                }
                if self.opt.verbose > 1 {
                    self.dump_under("\n\t    ", value, value.len);
                }
            }
            rest = rest.skip(length);
        }
        Ok(())
    }

    /// Whether the value has the length that its kind needs. If not, that is what is said.
    fn has_length(&mut self, p: Part<'_>, n: usize) -> bool {
        if p.len != n {
            say!(self, "ERROR: length {} != {n}", p.len);
        }
        p.len == n
    }
    /// Text up to a zero byte.
    fn plain(&mut self, d: &[u8]) {
        for &byte in d.iter().take_while(|b| **b != 0) {
            self.o.c(if (b' '..=b'~').contains(&byte) {
                byte
            } else {
                b'.'
            });
        }
    }
    fn tag(&mut self, tag: u8) {
        match tag {
            0 => self.o.s("Tag[Unused] "),
            _ => say!(self, "Tag[{tag}] "),
        }
    }
    fn attribute_value(&mut self, how: How, p: Part<'_>) -> Done {
        match how {
            Hidden => {}
            Text => self.plain(p.d),
            TaggedText => {
                let tag = p.u8(0)?;
                if tag < 32 {
                    self.tag(tag);
                    self.plain(&p.d[1..]);
                } else {
                    self.plain(p.d);
                }
            }
            Password => {
                p.need(3)?;
                let tag = p.u8(0)?;
                self.tag(if tag < 32 { tag } else { 0 });
                say!(self, "Salt {} ", p.u16(1)?);
                self.plain(&p.d[3..]);
            }
            Vlan | VlanName | Number | NumberOr(_) | Tagged | Address | Chosen | Name(_)
            | TaggedName(_) | Time | Date => {
                if matches!(how, VlanName) {
                    self.vlan_word(p.u8(0)?);
                    self.plain(&p.d[1..]);
                    return Ok(());
                }
                if self.has_length(p, 4) {
                    self.four_bytes(how, p)?;
                }
            }
            Challenge => {
                if p.len < 8 {
                    self.has_length(p, 8);
                } else {
                    self.o.hexes(p.get(0, 8)?);
                }
            }
            Apple => {
                if self.has_length(p, 14) {
                    self.o.s(if p.u8(0)? != 0 {
                        "User can change password"
                    } else {
                        "User cannot change password"
                    });
                    say!(self, ", Min password length: {}, created at: ", p.u8(1)?);
                    self.o.hexes(p.get(2, 4)?);
                    self.o.s(", expires in: ");
                    self.o.hexes(p.get(6, 4)?);
                    self.o.s(", Current Time: ");
                    self.o.hexes(p.get(10, 4)?);
                }
            }
            AppleResponse => {
                if self.has_length(p, 16) {
                    self.o.s("User_challenge (");
                    self.o.hexes(p.get(0, 8)?);
                    self.o.s(") User_resp(");
                    self.o.hexes(p.get(8, 8)?);
                    self.o.c(b')');
                }
            }
            Six => {
                if self.has_length(p, 16) {
                    self.ip6(p.array(0)?);
                }
            }
            Prefix => {
                if !(2..=18).contains(&p.len) {
                    say!(self, "ERROR: length {} not in range (2..18)", p.len);
                    return Ok(());
                }
                let bits = p.u8(1)?;
                if bits > 128 {
                    say!(self, "ERROR: netmask {bits} not in range (0..128)");
                    return Ok(());
                }
                let given = &p.d[2..];
                let mut address = [0; 16];
                address[..given.len()].copy_from_slice(given);
                self.ip6(address);
                say!(self, "/{bits}");
                if usize::from(bits) > 8 * given.len() {
                    self.o.s(" (inconsistent prefix length)");
                }
            }
            Cause => {
                if p.len != 4 {
                    say!(self, "Error: length {} != 4", p.len);
                    return Ok(());
                }
                let cause = p.u32(0)?;
                say!(self, "Error cause {cause}: ");
                match name_of(CAUSES, cause) {
                    Some(name) => self.o.s(name),
                    None => say!(self, "Error-Cause {cause} not known"),
                }
            }
            Eap => self.eap(p)?,
            Vendor => self.vendor(p)?,
            Operator => {
                if p.len < 2 {
                    say!(self, "ERROR: length {} < 2", p.len);
                    return Ok(());
                }
                let space = p.u8(0)?;
                match name_of(
                    &[
                        (0x30, "TADIG"),
                        (0x31, "REALM"),
                        (0x32, "E212"),
                        (0x33, "ICC"),
                    ],
                    space.into(),
                ) {
                    Some(name) => say!(self, "[{name}] "),
                    None => say!(self, "[unknown namespace {space}] "),
                }
                self.o.text(&p.d[1..]);
            }
            Place => {
                if p.len < 21 {
                    say!(self, "ERROR: length {} < 21", p.len);
                    return Ok(());
                }
                say!(self, "index {}, code ", p.u16(0)?);
                self.named(&[(0, "Civic"), (1, "Geospatial")], p.u8(2)?, "Unknown (%)");
                self.o.s(", entity ");
                self.named(&[(0, "User"), (1, "RADIUS")], p.u8(3)?, "Unknown (%)");
                self.o.s(", sighting time ");
                self.ntp_stamp(p.u64(4)?);
                self.o.s(", time to live ");
                self.ntp_stamp(p.u64(12)?);
                self.o.s(", method \"");
                self.o.text(&p.d[20..]);
                self.o.c(b'"');
            }
            PlaceData => {
                if p.len < 3 {
                    say!(self, "ERROR: length {} < 3", p.len);
                } else {
                    say!(self, "index {}, location", p.u16(0)?);
                    self.dump_under("\n\t    ", p.skip(2), usize::MAX);
                }
            }
            PlaceRules => {
                if p.len < 10 {
                    say!(self, "ERROR: length {} < 10", p.len);
                    return Ok(());
                }
                self.o.s("flags ");
                self.flags(p.u16(0)?.into(), RULES);
                self.o.s(", retention expires ");
                self.ntp_stamp(p.u64(2)?);
                if p.len > 10 {
                    self.o.s(", note well \"");
                    self.o.text(&p.d[10..]);
                    self.o.c(b'"');
                }
            }
        }
        Ok(())
    }
    fn vlan_word(&mut self, tag: u8) {
        let word = match tag {
            0x31 => "Tagged",
            0x32 => "Untagged",
            _ => "Unknown tag",
        };
        say!(self, "{word} (0x{tag:02x}) ");
    }
    fn four_bytes(&mut self, how: How, p: Part<'_>) -> Done {
        let value = p.u32(0)?;
        let low = value & 0xff_ffff;
        let named = |me: &mut Self, table: &[(u32, &str)], value: u32| match name_of(table, value) {
            Some(name) => me.o.s(name),
            None => say!(me, "#{value}"),
        };
        match how {
            NumberOr(word) if value == 0 => self.o.s(word),
            Tagged => {
                self.tag(p.u8(0)?);
                self.o.dec(low);
            }
            Chosen if value == u32::MAX => self.o.s("User Selected"),
            Chosen if value == u32::MAX - 1 => self.o.s("NAS Select"),
            Address | Chosen => self.ip4(p.array(0)?),
            Name(table) => named(self, table, value),
            TaggedName(table) => {
                self.tag(p.u8(0)?);
                named(self, table, low);
            }
            Time => {
                let (hours, minutes, seconds) = (value / 3600, value / 60 % 60, value % 60);
                match (hours, minutes) {
                    (0, 0) => say!(self, "{seconds:02} secs"),
                    (0, _) => say!(self, "{minutes:02}:{seconds:02} min"),
                    _ => say!(self, "{hours:02}:{minutes:02}:{seconds:02} hours"),
                }
            }
            Date => {
                let text = self
                    .stamp
                    .local(value.into(), b"%a %b %e %H:%M:%S %Y")
                    .unwrap_or_default();
                self.o.b(&text);
            }
            Vlan => {
                self.vlan_word(p.u8(0)?);
                self.o.dec(low);
            }
            _ => self.o.dec(value),
        }
        Ok(())
    }

    /// Attributes that an organization has for itself.
    fn vendor(&mut self, p: Part<'_>) -> Done {
        let vendor = p.u32(0)?;
        self.o.s("Vendor: ");
        self.named(VENDORS, vendor, "Unknown");
        say!(self, " ({vendor})");
        let mut rest = p.skip(4);
        while rest.d.len() >= 2 {
            let (kind, length) = (rest.u8(0)?, usize::from(rest.u8(1)?));
            say!(self, "\n\t    Vendor Attribute: {kind}, Length: ");
            if length < 2 {
                say!(self, "{length} (bogus, must be >= 2)");
                return Ok(());
            }
            if length > rest.d.len() {
                say!(
                    self,
                    "{length} (bogus, goes past end of vendor-specific attribute)"
                );
                return Ok(());
            }
            say!(self, "{}, Value: ", length - 2);
            for &byte in rest.get(2, length - 2)? {
                self.o.c(if (b' '..=b'~').contains(&byte) {
                    byte
                } else {
                    b'.'
                });
            }
            rest = rest.skip(length);
        }
        Ok(())
    }
}

fn attribute(kind: u8) -> (&'static str, How) {
    match kind {
        1 => ("User-Name", Text),
        2 => ("User-Password", Hidden),
        3 => ("CHAP-Password", Hidden),
        4 => ("NAS-IP-Address", Address),
        5 => ("NAS-Port", Number),
        6 => ("Service-Type", Name(SERVICE)),
        7 => ("Framed-Protocol", Name(FRAMED)),
        8 => ("Framed-IP-Address", Chosen),
        9 => ("Framed-IP-Netmask", Address),
        10 => (
            "Framed-Routing",
            Name(&[(0, "None"), (1, "Send"), (2, "Listen"), (3, "Send&Listen")]),
        ),
        11 => ("Filter-Id", Text),
        12 => ("Framed-MTU", Number),
        13 => (
            "Framed-Compression",
            Name(&[(0, "None"), (1, "VJ TCP/IP"), (2, "IPX"), (3, "Stac-LZS")]),
        ),
        14 => ("Login-IP-Host", Chosen),
        15 => ("Login-Service", Name(LOGIN)),
        16 => ("Login-TCP-Port", Number),
        17 | 21 | 54 | 93 => ("Unassigned", Hidden),
        18 => ("Reply-Message", Text),
        19 => ("Callback-Number", Text),
        20 => ("Callback-Id", Text),
        22 => ("Framed-Route", Text),
        23 => ("Framed-IPX-Network", Number),
        24 => ("State", Text),
        25 => ("Class", Text),
        26 => ("Vendor-Specific", Vendor),
        27 => ("Session-Timeout", Time),
        28 => ("Idle-Timeout", Time),
        29 => (
            "Termination-Action",
            Name(&[(0, "Default"), (1, "RADIUS-Request")]),
        ),
        30 => ("Called-Station-Id", Text),
        31 => ("Calling-Station-Id", Text),
        32 => ("NAS-Identifier", Text),
        33 => ("Proxy-State", Text),
        34 => ("Login-LAT-Service", Text),
        35 => ("Login-LAT-Node", Text),
        36 => ("Login-LAT-Group", Text),
        37 => ("Framed-AppleTalk-Link", NumberOr("Unnumbered")),
        38 => ("Framed-AppleTalk-Network", NumberOr("NAS assigned")),
        39 => ("Framed-AppleTalk-Zone", Text),
        40 => ("Acct-Status-Type", Name(ACCOUNTING)),
        41 => ("Acct-Delay-Time", Time),
        42 => ("Acct-Input-Octets", Number),
        43 => ("Acct-Output-Octets", Number),
        44 => ("Acct-Session-Id", Text),
        45 => (
            "Acct-Authentic",
            Name(&[(1, "RADIUS"), (2, "Local"), (3, "Remote"), (4, "Diameter")]),
        ),
        46 => ("Acct-Session-Time", Time),
        47 => ("Acct-Input-Packets", Number),
        48 => ("Acct-Output-Packets", Number),
        49 => ("Acct-Terminate-Cause", Name(ENDINGS)),
        50 => ("Acct-Multi-Session-Id", Text),
        51 => ("Acct-Link-Count", Number),
        52 => ("Acct-Input-Gigawords", Number),
        53 => ("Acct-Output-Gigawords", Number),
        55 => ("Event-Timestamp", Date),
        56 => ("Egress-VLANID", Vlan),
        57 => ("Ingress-Filters", Name(&[(1, "Enabled"), (2, "Disabled")])),
        58 => ("Egress-VLAN-Name", VlanName),
        59 => ("User-Priority-Table", Hidden),
        60 => ("CHAP-Challenge", Text),
        61 => ("NAS-Port-Type", Name(PORTS)),
        62 => ("Port-Limit", Number),
        63 => ("Login-LAT-Port", Text),
        64 => ("Tunnel-Type", TaggedName(TUNNELS)),
        65 => ("Tunnel-Medium-Type", TaggedName(MEDIA)),
        66 => ("Tunnel-Client-Endpoint", TaggedText),
        67 => ("Tunnel-Server-Endpoint", TaggedText),
        68 => ("Acct-Tunnel-Connection", Text),
        69 => ("Tunnel-Password", Password),
        70 => ("ARAP-Password", AppleResponse),
        71 => ("ARAP-Features", Apple),
        72 => (
            "ARAP-Zone-Access",
            Name(&[
                (1, "Only access to dfl zone"),
                (2, "Use zone filter inc."),
                (4, "Use zone filter exc."),
            ]),
        ),
        73 => ("ARAP-Security", Text),
        74 => ("ARAP-Security-Data", Text),
        75 => ("Password-Retry", Number),
        76 => ("Prompt", Name(&[(0, "No Echo"), (1, "Echo")])),
        77 => ("Connect-Info", Text),
        78 => ("Configuration-Token", Text),
        79 => ("EAP-Message", Eap),
        80 => ("Message-Authenticator", Text),
        81 => ("Tunnel-Private-Group-ID", TaggedText),
        82 => ("Tunnel-Assignment-ID", TaggedText),
        83 => ("Tunnel-Preference", Tagged),
        84 => ("ARAP-Challenge-Response", Challenge),
        85 => ("Acct-Interim-Interval", Time),
        86 => ("Acct-Tunnel-Packets-Lost", Number),
        87 => ("NAS-Port-Id", Text),
        88 => ("Framed-Pool", Text),
        89 => ("CUI", Text),
        90 => ("Tunnel-Client-Auth-ID", TaggedText),
        91 => ("Tunnel-Server-Auth-ID", TaggedText),
        92 => ("NAS-Filter-Rule", Text),
        94 => ("Originating-Line-Info", Hidden),
        95 => ("NAS-IPv6-Address", Six),
        96 => ("Framed-Interface-ID", Hidden),
        97 => ("Framed-IPv6-Prefix", Prefix),
        98 => ("Login-IPv6-Host", Six),
        99 => ("Framed-IPv6-Route", Text),
        100 => ("Framed-IPv6-Pool", Text),
        101 => ("Error-Cause", Cause),
        102 => ("EAP-Key-Name", Hidden),
        103 => ("Digest-Response", Text),
        104 => ("Digest-Realm", Text),
        105 => ("Digest-Nonce", Text),
        106 => ("Digest-Response-Auth", Text),
        107 => ("Digest-Nextnonce", Text),
        108 => ("Digest-Method", Text),
        109 => ("Digest-URI", Text),
        110 => ("Digest-Qop", Text),
        111 => ("Digest-Algorithm", Text),
        112 => ("Digest-Entity-Body-Hash", Text),
        113 => ("Digest-CNonce", Text),
        114 => ("Digest-Nonce-Count", Text),
        115 => ("Digest-Username", Text),
        116 => ("Digest-Opaque", Text),
        117 => ("Digest-Auth-Param", Text),
        118 => ("Digest-AKA-Auts", Text),
        119 => ("Digest-Domain", Text),
        120 => ("Digest-Stale", Text),
        121 => ("Digest-HA1", Text),
        122 => ("SIP-AOR", Text),
        123 => ("Delegated-IPv6-Prefix", Prefix),
        124 => ("MIP6-Feature-Vector", Hidden),
        125 => ("MIP6-Home-Link-Prefix", Hidden),
        126 => ("Operator-Name", Operator),
        127 => ("Location-Information", Place),
        128 => ("Location-Data", PlaceData),
        129 => ("Basic-Location-Policy-Rules", PlaceRules),
        _ => ("Unknown", Hidden),
    }
}

/// The bits count from the first one of the field, and all but that one are to be zero.
const RULES: &[(u32, &str)] = &[
    (1, "MBZ-15"),
    (1 << 1, "MBZ-14"),
    (1 << 2, "MBZ-13"),
    (1 << 3, "MBZ-12"),
    (1 << 4, "MBZ-11"),
    (1 << 5, "MBZ-10"),
    (1 << 6, "MBZ-9"),
    (1 << 7, "MBZ-8"),
    (1 << 8, "MBZ-7"),
    (1 << 9, "MBZ-6"),
    (1 << 10, "MBZ-5"),
    (1 << 11, "MBZ-4"),
    (1 << 12, "MBZ-3"),
    (1 << 13, "MBZ-2"),
    (1 << 14, "MBZ-1"),
    (1 << 15, "Retransmission Allowed"),
];
const SERVICE: &[(u32, &str)] = &[
    (1, "Login"),
    (2, "Framed"),
    (3, "Callback Login"),
    (4, "Callback Framed"),
    (5, "Outbound"),
    (6, "Administrative"),
    (7, "NAS Prompt"),
    (8, "Authenticate Only"),
    (9, "Callback NAS Prompt"),
    (10, "Call Check"),
    (11, "Callback Administrative"),
    (12, "Voice"),
    (13, "Fax"),
    (14, "Modem Relay"),
    (15, "IAPP-Register"),
    (16, "IAPP-AP-Check"),
    (17, "Authorize Only"),
    (18, "Framed-Management"),
    (19, "Additional-Authorization"),
];
const FRAMED: &[(u32, &str)] = &[
    (1, "PPP"),
    (2, "SLIP"),
    (3, "ARAP"),
    (4, "Gandalf proprietary"),
    (5, "Xylogics IPX/SLIP"),
    (6, "X.75 Synchronous"),
    (7, "GPRS PDP Context"),
];
const LOGIN: &[(u32, &str)] = &[
    (0, "Telnet"),
    (1, "Rlogin"),
    (2, "TCP Clear"),
    (3, "PortMaster(proprietary)"),
    (4, "LAT"),
    (5, "X.25-PAD"),
    (6, "X.25-T3POS"),
    (7, "Unassigned"),
    (8, "TCP Clear Quiet"),
];
const ACCOUNTING: &[(u32, &str)] = &[
    (1, "Start"),
    (2, "Stop"),
    (3, "Interim-Update"),
    (4, "Unassigned"),
    (5, "Unassigned"),
    (6, "Unassigned"),
    (7, "Accounting-On"),
    (8, "Accounting-Off"),
    (9, "Tunnel-Start"),
    (10, "Tunnel-Stop"),
    (11, "Tunnel-Reject"),
    (12, "Tunnel-Link-Start"),
    (13, "Tunnel-Link-Stop"),
    (14, "Tunnel-Link-Reject"),
    (15, "Failed"),
];
const ENDINGS: &[(u32, &str)] = &[
    (1, "User Request"),
    (2, "Lost Carrier"),
    (3, "Lost Service"),
    (4, "Idle Timeout"),
    (5, "Session Timeout"),
    (6, "Admin Reset"),
    (7, "Admin Reboot"),
    (8, "Port Error"),
    (9, "NAS Error"),
    (10, "NAS Request"),
    (11, "NAS Reboot"),
    (12, "Port Unneeded"),
    (13, "Port Preempted"),
    (14, "Port Suspended"),
    (15, "Service Unavailable"),
    (16, "Callback"),
    (17, "User Error"),
    (18, "Host Request"),
    (19, "Supplicant Restart"),
];
const PORTS: &[(u32, &str)] = &[
    (0, "Async"),
    (1, "Sync"),
    (2, "ISDN Sync"),
    (3, "ISDN Async V.120"),
    (4, "ISDN Async V.110"),
    (5, "Virtual"),
    (6, "PIAFS"),
    (7, "HDLC Clear Channel"),
    (8, "X.25"),
    (9, "X.75"),
    (10, "G.3 Fax"),
    (11, "SDSL"),
    (12, "ADSL-CAP"),
    (13, "ADSL-DMT"),
    (14, "ISDN-DSL"),
    (15, "Ethernet"),
    (16, "xDSL"),
    (17, "Cable"),
    (18, "Wireless - Other"),
    (19, "Wireless - IEEE 802.11"),
    (20, "Token-Ring"),
    (21, "FDDI"),
    (22, "Wireless - CDMA200"),
    (23, "Wireless - UMTS"),
    (24, "Wireless - 1X-EV"),
    (25, "IAPP"),
    (26, "FTTP"),
    (27, "Wireless - IEEE 802.16"),
    (28, "Wireless - IEEE 802.20"),
    (29, "Wireless - IEEE 802.22"),
    (30, "PPPoA"),
    (31, "PPPoEoA"),
    (32, "PPPoEoE"),
    (33, "PPPoEoVLAN"),
    (34, "PPPoEoQinQ"),
    (35, "xPON"),
    (36, "Wireless - XGP"),
    (37, "WiMAX Pre-Release 8 IWK Function"),
    (38, "WIMAX-WIFI-IWK"),
    (39, "WIMAX-SFF"),
];
const TUNNELS: &[(u32, &str)] = &[
    (1, "PPTP"),
    (2, "L2F"),
    (3, "L2TP"),
    (4, "ATMP"),
    (5, "VTP"),
    (6, "AH"),
    (7, "IP-IP"),
    (8, "MIN-IP-IP"),
    (9, "ESP"),
    (10, "GRE"),
    (11, "DVS"),
    (12, "IP-in-IP Tunneling"),
    (13, "VLAN"),
];
const MEDIA: &[(u32, &str)] = &[
    (1, "IPv4"),
    (2, "IPv6"),
    (3, "NSAP"),
    (4, "HDLC"),
    (5, "BBN 1822"),
    (6, "802"),
    (7, "E.163"),
    (8, "E.164"),
    (9, "F.69"),
    (10, "X.121"),
    (11, "IPX"),
    (12, "Appletalk"),
    (13, "Decnet IV"),
    (14, "Banyan Vines"),
    (15, "E.164 with NSAP subaddress"),
];
const CAUSES: &[(u32, &str)] = &[
    (201, "Residual Session Context Removed"),
    (202, "Invalid EAP Packet (Ignored)"),
    (401, "Unsupported Attribute"),
    (402, "Missing Attribute"),
    (403, "NAS Identification Mismatch"),
    (404, "Invalid Request"),
    (405, "Unsupported Service"),
    (406, "Unsupported Extension"),
    (407, "Invalid Attribute Value"),
    (501, "Administratively Prohibited"),
    (502, "Request Not Routable (Proxy)"),
    (503, "Session Context Not Found"),
    (504, "Session Context Not Removable"),
    (505, "Other Proxy Processing Error"),
    (506, "Resources Unavailable"),
    (507, "Request Initiated"),
    (508, "Multiple Session Selection Unsupported"),
    (509, "Location Info Required"),
];
const VENDORS: &[(u32, &str)] = &[
    (0, "IETF (reserved)"),
    (9, "Cisco"),
    (42, "Sun Microsystems"),
    (166, "Shiva"),
    (311, "Microsoft"),
    (429, "3Com"),
    (529, "Ascend"),
    (1584, "Bay Networks"),
    (1991, "Foundry"),
    (2352, "Redback"),
    (2636, "Juniper Networks"),
    (4874, "Unisphere Networks"),
    (5535, "3rd Generation Partnership Project 2 (3GPP2)"),
    (5925, "ipUnplugged"),
    (8164, "Starent Networks"),
    (8744, "Colubris"),
    (10415, "3GPP"),
    (12356, "Fortinet"),
    (14122, "Wi-Fi Alliance"),
];
