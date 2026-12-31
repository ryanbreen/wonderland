//! The Precision Time Protocol, version 2 (IEEE 1588, whose messages RFC 8173 and RFC 9760 describe too).
use super::*;

const FLAGS: &[(u32, &str)] = &[
    (0x0001, "l1 61"),
    (0x0002, "l1 59"),
    (0x0004, "utc reasonable"),
    (0x0008, "timescale"),
    (0x0010, "time tracable"),
    (0x0020, "frequency tracable"),
    (0x0100, "alternate master"),
    (0x0200, "two step"),
    (0x0400, "unicast"),
    (0x1000, "profile specific 1"),
    (0x2000, "profile specific 2"),
    (0x4000, "security mask"),
];
const CONTROLS: [&str; 6] = ["Sync", "Delay_Req", "Follow_Up", "Delay_Resp", "Management", "Other"];
const HEAD: usize = 34;

impl Show {
    pub(super) fn ptp(&mut self, p: Part<'_>) -> Done {
        self.proto = "ptp";
        if p.len < HEAD {
            say!(self, " [length {} < {HEAD}]", p.len);
            return self.invalid();
        }
        let version = p.u8(1)?;
        say!(self, "PTPv{}", version & 15);
        if version >> 4 != 0 {
            say!(self, ".{}", version >> 4);
        }
        match version & 15 {
            1 => self.o.s(" (not implemented)"),
            2 => return self.ptp2(p),
            _ => {}
        }
        Ok(())
    }
    fn ptp2(&mut self, p: Part<'_>) -> Done {
        let first = p.u8(0)?;
        let kind = first & 15;
        say!(self, ", majorSdoId : 0x{:x}", first >> 4);
        self.o.s(", msg type : ");
        self.o.s(match kind {
            0 => "sync msg",
            1 => "delay req msg",
            2 => "peer delay req msg",
            3 => "peer delay resp msg",
            8 => "follow up msg",
            9 => "delay resp msg",
            10 => "pdelay resp fup msg",
            11 => "announce msg",
            12 => "signaling msg",
            13 => "management msg",
            _ => "Reserved",
        });
        say!(self, ", length : {}", p.u16(2)?);
        let [domain, reserved] = p.array(4)?;
        say!(self, ", domain : {domain}, reserved1 : {reserved}");
        let flags = p.u16(6)?;
        self.o.s(", Flags ");
        self.flags(flags.into(), FLAGS);
        // Nanoseconds, with 16 bits behind the point.
        say!(self, ", NS correction : {}", u64::from(p.u32(8)?) << 16 | u64::from(p.u16(12)?));
        say!(self, ", sub NS correction : {}", p.u16(14)?);
        say!(self, ", reserved2 : {}", p.u32(16)?);
        say!(self, ", clock identity : 0x{:x}", p.u64(20)?);
        say!(self, ", port id : {}", p.u16(28)?);
        say!(self, ", seq id : {}", p.u16(30)?);
        let control = p.u8(32)?;
        let name = CONTROLS.get(usize::from(control)).unwrap_or(&"Reserved");
        say!(self, ", control : {control} ({name})");
        say!(self, ", log message interval : {}", p.u8(33)?);
        let body = p.skip(HEAD);
        match kind {
            0 | 1 => self.ptp_time(", originTimeStamp :", body, ",")?,
            2 | 10 => {
                self.ptp_time(", preciseOriginTimeStamp :", body, ",")?;
                self.ptp_port(body.skip(10))?;
            }
            3 | 9 => {
                self.ptp_time(", receiveTimeStamp :", body, ",")?;
                self.ptp_port(body.skip(10))?;
            }
            8 => self.ptp_time(", preciseOriginTimeStamp :", body, ",")?,
            11 => {
                self.ptp_time(", originTimeStamp :", body, "")?;
                say!(self, ", origin cur utc :{}", body.u16(10)?);
                say!(self, ", rsvd : {}", body.u8(12)?);
                say!(self, ", gm priority_1 : {}", body.u8(13)?);
                say!(self, ", gm clock class : {}", body.u8(14)?);
                say!(self, ", gm clock accuracy : {}", body.u8(15)?);
                say!(self, ", gm clock variance : {}", body.u16(16)?);
                say!(self, ", gm priority_2 : {}", body.u8(18)?);
                say!(self, ", gm clock id : 0x{:x}", body.u64(19)?);
                say!(self, ", steps removed : {}", body.u16(27)?);
                say!(self, ", time source : 0x{:x}", body.u8(29)?);
            }
            12 => self.ptp_port(body)?,
            13 => {
                self.ptp_port(body)?;
                say!(self, ", , start boundary hops  {}", body.u8(10)?);
                say!(self, ", , boundary hops  {}", body.u8(11)?);
                say!(self, ", , flags  0x{:x}", body.u8(12)?);
                say!(self, ", , reserved  0x{:x}", body.u8(13)?);
            }
            _ => {}
        }
        Ok(())
    }
    /// Seconds in 48 bits, and nanoseconds.
    fn ptp_time(&mut self, name: &str, p: Part<'_>, between: &str) -> Done {
        self.o.s(name);
        let seconds = u64::from(p.u16(0)?) << 32 | u64::from(p.u32(2)?);
        say!(self, " {seconds} seconds{between}");
        say!(self, " {} nanoseconds", p.u32(6)?);
        Ok(())
    }
    fn ptp_port(&mut self, p: Part<'_>) -> Done {
        say!(self, ", port identity : 0x{:x}", p.u64(0)?);
        say!(self, ", port id : {}", p.u16(8)?);
        Ok(())
    }
}
