//! Bidirectional Forwarding Detection: RFC 5880, and RFC 5881, 5883, and 7130 for its ports.
use super::*;

/// The ports of BFD's control packets, with what runs over each (RFC 5881, 5883, and 7130).
pub(super) const BFD: [(u16, &str); 3] =
    [(3784, "Control"), (4784, "Multihop"), (6784, "Lag")];

const DIAGNOSTICS: &[(u32, &str)] = &[
    (0, "No Diagnostic"),
    (1, "Control Detection Time Expired"),
    (2, "Echo Function Failed"),
    (3, "Neighbor Signaled Session Down"),
    (4, "Forwarding Plane Reset"),
    (5, "Path Down"),
    (6, "Concatenated Path Down"),
    (7, "Administratively Down"),
    (8, "Reverse Concatenated Path Down"),
];
const STATES: [&str; 4] = ["AdminDown", "Down", "Init", "Up"];
const FLAGS: &[(u32, &str)] = &[
    (1, "Multipoint"),
    (2, "Demand"),
    (4, "Authentication Present"),
    (8, "Control Plane Independent"),
    (16, "Final"),
    (32, "Poll"),
];
/// Version 0 had its flags at other places (draft-ietf-bfd-base-00).
const OLD_FLAGS: &[(u32, &str)] = &[
    (0x80, "I Hear You"),
    (0x40, "Demand"),
    (0x20, "Poll"),
    (0x10, "Final"),
    (0x08, "Control Plane Independent"),
    (0x04, "Authentication Present"),
];
const SECRETS: &[(u32, &str)] = &[
    (1, "Simple Password"),
    (2, "Keyed MD5"),
    (3, "Meticulous Keyed MD5"),
    (4, "Keyed SHA1"),
    (5, "Meticulous Keyed SHA1"),
];

impl Show {
    pub(super) fn bfd_echo(&mut self, p: Part<'_>) -> Done {
        self.proto = "bfd";
        say!(self, "BFD, Echo, length: {}", p.len);
        if self.opt.verbose > 0 {
            self.dump_under("\n\t", p, p.len);
        }
        Ok(())
    }
    /// A control packet, whose port says what KIND it is of.
    pub(super) fn bfd(&mut self, p: Part<'_>, kind: &str) -> Done {
        self.proto = "bfd";
        // Nothing stands there before all of it can be read.
        p.need(4)?;
        let (version, state) = (p.u8(0)? >> 5, p.u8(1)?);
        if version > 1 {
            say!(self, "BFDv{version}, {kind}, length: {}", p.len);
            if self.opt.verbose > 0 {
                self.dump_under("\n\t", p, p.len);
            }
            return Ok(());
        }
        p.need(24)?;
        let (flags, signed) = match version {
            0 => (OLD_FLAGS, state & 4 != 0),
            _ => (FLAGS, state & 4 != 0),
        };
        let bits = if version == 0 { state } else { state & 63 };
        let verbose = self.opt.verbose > 0;
        say!(self, "BFDv{version}, ");
        if verbose {
            say!(self, "length: {}\n\t", p.len);
        }
        say!(self, "{kind}, ");
        if version == 1 {
            say!(self, "State {}, ", STATES[usize::from(state >> 6)]);
        }
        self.o.s("Flags: ");
        self.flags(bits.into(), flags);
        if !verbose {
            say!(self, ", length: {}", p.len);
            return Ok(());
        }
        let diagnostic = p.u8(0)? & 31;
        self.o.s(", Diagnostic: ");
        self.named(DIAGNOSTICS, diagnostic, "unknown");
        say!(self, " (0x{diagnostic:02x})");
        // Times are in microseconds.
        let times = [p.u32(12)?, p.u32(16)?, p.u32(20)?].map(|time| time / 1000);
        let missed = u64::from(p.u8(2)?);
        let wait = missed * u64::from(times[0]);
        say!(self, "\n\tDetection Timer Multiplier: {missed} ({wait} ms Detection time)");
        say!(self, ", BFD Length: {}", p.u8(3)?);
        say!(self, "\n\tMy Discriminator: 0x{:08x}", p.u32(4)?);
        say!(self, ", Your Discriminator: 0x{:08x}", p.u32(8)?);
        for (name, time) in ["Desired min Tx Interval:   ", "Required min Rx Interval:  ", "Required min Echo Interval:"]
            .into_iter()
            .zip(times)
        {
            say!(self, "\n\t  {name} {time:4} ms");
        }
        if signed {
            self.bfd_secret(p.skip(24))?;
        }
        Ok(())
    }
    fn bfd_secret(&mut self, p: Part<'_>) -> Done {
        let (kind, size) = (p.u8(0)?, usize::from(p.u8(1)?));
        self.o.s("\n\tAuthentication: ");
        self.named(SECRETS, kind, "Unknown");
        say!(self, " ({kind}), length: {size}");
        say!(self, "\n\t  Auth Key ID: {}", p.u8(2)?);
        let wrong = match kind {
            1 => !(4..=19).contains(&size),
            2 | 3 => size != 24,
            4 | 5 => size != 28,
            _ => return Ok(()),
        };
        if wrong {
            say!(self, "[invalid length {size}]");
            return Ok(());
        }
        if kind == 1 {
            self.o.s(", Password: ");
            let word = p.get(3, size - 3)?;
            self.o.text(word);
            return Ok(());
        }
        say!(self, ", Sequence Number: 0x{:08x}", p.u32(4)?);
        self.o.s(if kind < 4 { "\n\t  Digest: " } else { "\n\t  Hash: " });
        let digest = p.get(8, size - 8)?;
        self.o.hexes(digest);
        Ok(())
    }
}
