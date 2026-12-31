//! L2TP version 2 (RFC 2661), and why it says that PPP ended (RFC 3145).
use super::*;

/// What the value of an attribute is.
#[derive(Clone, Copy)]
enum Value {
    Kind,
    Result,
    Version,
    /// Two bits of four bytes, each with its letter.
    Letters(u8, u8),
    Hex,
    /// This many bytes in hexadecimal.
    Bytes(usize),
    Short,
    /// The second of two bytes.
    Id,
    Long,
    Text,
    Cause,
    Delay,
    Login,
    Errors,
    Accm,
    End,
    None,
}
const ATTRIBUTES: &[(u16, &str, Value)] = &[
    (0, "MSGTYPE", Value::Kind),
    (1, "RESULT_CODE", Value::Result),
    (2, "PROTO_VER", Value::Version),
    (3, "FRAMING_CAP", Value::Letters(b'A', b'S')),
    (4, "BEARER_CAP", Value::Letters(b'A', b'D')),
    (5, "TIE_BREAKER", Value::Bytes(8)),
    (6, "FIRM_VER", Value::Short),
    (7, "HOST_NAME", Value::Text),
    (8, "VENDOR_NAME", Value::Text),
    (9, "ASSND_TUN_ID", Value::Short),
    (10, "RECV_WIN_SIZE", Value::Short),
    (11, "CHALLENGE", Value::Hex),
    (12, "Q931_CC", Value::Cause),
    (13, "CHALLENGE_RESP", Value::Bytes(16)),
    (14, "ASSND_SESS_ID", Value::Short),
    (15, "CALL_SER_NUM", Value::Long),
    (16, "MINIMUM_BPS", Value::Long),
    (17, "MAXIMUM_BPS", Value::Long),
    (18, "BEARER_TYPE", Value::Letters(b'A', b'D')),
    (19, "FRAMING_TYPE", Value::Letters(b'A', b'S')),
    (20, "PACKET_PROC_DELAY", Value::Delay),
    (21, "CALLED_NUMBER", Value::Text),
    (22, "CALLING_NUMBER", Value::Text),
    (23, "SUB_ADDRESS", Value::Text),
    (24, "TX_CONN_SPEED", Value::Long),
    (25, "PHY_CHANNEL_ID", Value::Long),
    (26, "INI_RECV_LCP", Value::Hex),
    (27, "LAST_SENT_LCP", Value::Hex),
    (28, "LAST_RECV_LCP", Value::Hex),
    (29, "PROXY_AUTH_TYPE", Value::Login),
    (30, "PROXY_AUTH_NAME", Value::Text),
    (31, "PROXY_AUTH_CHAL", Value::Hex),
    (32, "PROXY_AUTH_ID", Value::Id),
    (33, "PROXY_AUTH_RESP", Value::Hex),
    (34, "CALL_ERRORS", Value::Errors),
    (35, "ACCM", Value::Accm),
    (36, "RANDOM_VECTOR", Value::Hex),
    (37, "PRIVATE_GRP_ID", Value::Text),
    (38, "RX_CONN_SPEED", Value::Long),
    (39, "SEQ_REQUIRED", Value::None),
    (46, "PPP_DISCON_CC", Value::End),
];
const MESSAGES: &[(u32, &str)] = &[
    (1, "SCCRQ"),
    (2, "SCCRP"),
    (3, "SCCCN"),
    (4, "StopCCN"),
    (6, "HELLO"),
    (7, "OCRQ"),
    (8, "OCRP"),
    (9, "OCCN"),
    (10, "ICRQ"),
    (11, "ICRP"),
    (12, "ICCN"),
    (14, "CDN"),
    (15, "WEN"),
    (16, "SLI"),
];
const LOGINS: &[(u32, &str)] = &[
    (0, "Reserved"),
    (1, "Textual"),
    (2, "CHAP"),
    (3, "PAP"),
    (4, "No Auth"),
    (5, "MS-CHAPv1"),
];
/// Whose doing the end was.
const SIDES: &[(u32, &str)] = &[(0, "global error"), (1, "at peer"), (2, "at local")];

impl Show {
    pub(super) fn l2tp(&mut self, p: Part<'_>) -> Done {
        self.proto = "l2tp";
        let flags = p.u16(0)?;
        match flags & 15 {
            2 => self.o.s(" l2tp:["),
            1 => {
                self.o.s(" l2f:");
                return Ok(());
            }
            _ => {
                self.o.s(" Unknown Version, neither L2F(1) nor L2TP(2)");
                return Ok(());
            }
        }
        for (bit, letter) in [
            (0x8000, b'T'),
            (0x4000, b'L'),
            (0x0800, b'S'),
            (0x0200, b'O'),
            (0x0100, b'P'),
        ] {
            if flags & bit != 0 {
                self.o.c(letter);
            }
        }
        self.o.c(b']');
        let mut rest = p.skip(2);
        let mut length = None;
        if flags & 0x4000 != 0 {
            length = Some(rest.size(0)?);
            rest = rest.skip(2);
        }
        say!(self, "({}/", rest.u16(0)?);
        say!(self, "{})", rest.u16(2)?);
        rest = rest.skip(4);
        if flags & 0x0800 != 0 {
            say!(self, "Ns={},", rest.u16(0)?);
            say!(self, "Nr={}", rest.u16(2)?);
            rest = rest.skip(4);
        }
        if flags & 0x0200 != 0 {
            let size = rest.size(0)?;
            if size + 2 > rest.len {
                return Err(Cut);
            }
            rest = rest.skip(2 + size);
        }
        self.o.s(" ");
        let head = p.len - rest.len;
        if let Some(length) = length {
            if length < head {
                say!(self, "Length {length} smaller than header length");
                return Ok(());
            }
            if length > p.len {
                say!(self, "Length {length} larger than packet");
                return Ok(());
            }
            rest = rest.limit(length - head);
        }
        if flags & 0x8000 == 0 {
            self.o.c(b'{');
            if self.ppp(rest).is_err() {
                say!(self, " [|{}]", self.proto);
            }
            self.o.c(b'}');
            return Ok(());
        }
        if length.is_none() {
            self.o.s("No length");
            return Ok(());
        }
        if rest.len == 0 {
            self.o.s("ZLB");
            return Ok(());
        }
        let mut first = true;
        while rest.len > 0 {
            if !first {
                self.o.c(b' ');
            }
            first = false;
            let head = rest.u16(0)?;
            let size = usize::from(head & 0x3ff);
            if size < 6 || size > rest.len {
                return Err(Cut);
            }
            self.l2tp_attribute(head, rest.limit(size))?;
            rest = rest.skip(size);
        }
        Ok(())
    }
    fn l2tp_attribute(&mut self, head: u16, whole: Part<'_>) -> Done {
        if head & 0x8000 != 0 {
            self.o.c(b'*');
        }
        let hidden = head & 0x4000 != 0;
        if hidden {
            self.o.c(b'?');
        }
        let (vendor, kind, p) = (whole.u16(2)?, whole.u16(4)?, whole.skip(6));
        let mut value = Value::Hex;
        if vendor != 0 {
            say!(self, "VENDOR{vendor:04x}:ATTR{kind:04x}");
        } else if let Some((_, name, what)) = ATTRIBUTES.iter().find(|a| a.0 == kind) {
            self.o.s(name);
            value = *what;
        } else {
            say!(self, "AVP-#{kind}");
            value = Value::None;
        }
        self.o.c(b'(');
        if hidden {
            self.o.s("???");
        } else {
            self.l2tp_value(value, p)?;
        }
        self.o.c(b')');
        Ok(())
    }
    /// A value that its attribute's length leaves no room for says so; one that the capture
    /// left out ends the packet.
    fn l2tp_value(&mut self, value: Value, p: Part<'_>) -> Done {
        let need = match value {
            Value::Kind | Value::Result | Value::Version | Value::Short | Value::Login => 2,
            Value::Id => 2,
            Value::Letters(..) | Value::Long => 4,
            Value::Bytes(n) => n,
            Value::Cause => 3,
            Value::Errors => 26,
            Value::Accm => 6,
            Value::End => 5,
            Value::Hex | Value::Text | Value::Delay | Value::None => 0,
        };
        if p.len < need {
            self.o.s("AVP too short");
            return Ok(());
        }
        match value {
            Value::Kind => self.named(MESSAGES, p.u16(0)?, "MSGTYPE-#%"),
            Value::Result => {
                say!(self, "{}", p.u16(0)?);
                if p.len >= 4 {
                    say!(self, "/{}", p.u16(2)?);
                    if p.len > 4 {
                        self.o.c(b' ');
                        self.o.text(p.get(4, p.len - 4)?);
                    }
                }
            }
            Value::Version => say!(self, "{}.{}", p.u8(0)?, p.u8(1)?),
            Value::Letters(second, first) => {
                let bits = p.u32(0)?;
                if bits & 2 != 0 {
                    self.o.c(second);
                }
                if bits & 1 != 0 {
                    self.o.c(first);
                }
            }
            Value::Hex => self.o.hexes(p.get(0, p.len)?),
            Value::Bytes(n) => self.o.hexes(p.get(0, n)?),
            Value::Short => say!(self, "{}", p.u16(0)?),
            Value::Id => say!(self, "{}", p.u8(1)?),
            Value::Long => say!(self, "{}", p.u32(0)?),
            Value::Text => self.o.text(p.get(0, p.len)?),
            Value::Cause => {
                say!(self, "{}, {:02x}", p.u16(0)?, p.u8(2)?);
                if p.len > 3 {
                    self.o.c(b' ');
                    self.o.text(p.get(3, p.len - 3)?);
                }
            }
            Value::Delay => self.o.s("obsolete"),
            Value::Login => self.named(LOGINS, p.u16(0)?, "AuthType-#%"),
            Value::Errors => {
                for (i, name) in ["CRCErr", "FrameErr", "HardOver", "BufOver", "Timeout", "AlignErr"]
                    .into_iter()
                    .enumerate()
                {
                    say!(self, "{name}={} ", p.u32(2 + 4 * i)?);
                }
            }
            Value::Accm => {
                say!(self, "send={:08x} ", p.u32(2)?);
                if p.len < 10 {
                    self.o.s("AVP too short");
                } else {
                    say!(self, "recv={:08x} ", p.u32(6)?);
                }
            }
            Value::End => {
                say!(self, "{:04x}, {:04x} ", p.u16(0)?, p.u16(2)?);
                self.named(SIDES, p.u8(4)?, "Direction-#%");
                if p.len > 5 {
                    self.o.c(b' ');
                    self.o.text(p.get(5, p.len - 5)?);
                }
            }
            Value::None => {}
        }
        Ok(())
    }
}
