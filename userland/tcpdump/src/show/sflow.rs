//! sFlow version 5 (sflow.org's description of it, July 2004): what a switch counted, and the packets that it picked.
use super::*;

const SAMPLES: &[(u32, &str)] = &[
    (1, "flow sample"),
    (2, "counter sample"),
    (3, "expanded flow sample"),
    (4, "expanded counter sample"),
];
const FLOWS: &[(u32, &str)] = &[
    (1, "Raw packet"),
    (2, "Ethernet frame"),
    (3, "IPv4 Data"),
    (4, "IPv6 Data"),
    (1001, "Extended Switch data"),
    (1002, "Extended Router data"),
    (1003, "Extended Gateway data"),
    (1004, "Extended User data"),
    (1005, "Extended URL data"),
    (1006, "Extended MPLS data"),
    (1007, "Extended NAT data"),
    (1008, "Extended MPLS tunnel"),
    (1009, "Extended MPLS VC"),
    (1010, "Extended MPLS FEC"),
    (1011, "Extended MPLS LVP FEC"),
    (1012, "Extended VLAN Tunnel"),
];
const COUNTERS: &[(u32, &str)] = &[
    (1, "Generic counter"),
    (2, "Ethernet counter"),
    (3, "Token ring counter"),
    (4, "100 BaseVG counter"),
    (5, "Vlan counter"),
    (1001, "Processor counter"),
];
const HEADERS: &[(u32, &str)] = &[(1, "Ethernet"), (11, "IPv4"), (12, "IPv6")];
const DIRECTIONS: &[(u32, &str)] = &[
    (0, "unknown"),
    (1, "full-duplex"),
    (2, "half-duplex"),
    (3, "in"),
    (4, "out"),
];

/// The counters of each kind: the text before each one, and its size in bytes.
type Fields = &'static [(&'static str, usize)];
const ETHERNET: Fields = &[
    ("\n\t      align errors ", 4),
    (", fcs errors ", 4),
    (", single collision ", 4),
    (", multiple collision ", 4),
    (", test error ", 4),
    ("\n\t      deferred ", 4),
    (", late collision ", 4),
    (", excessive collision ", 4),
    (", mac trans error ", 4),
    ("\n\t      carrier error ", 4),
    (", frames too long ", 4),
    (", mac receive errors ", 4),
    (", symbol errors ", 4),
];
/// Behind the state of the interface.
const GENERIC: Fields = &[
    ("\n\t      In octets ", 8),
    (", unicast pkts ", 4),
    (", multicast pkts ", 4),
    (", broadcast pkts ", 4),
    (", discards ", 4),
    ("\n\t      In errors ", 4),
    (", unknown protos ", 4),
    ("\n\t      Out octets ", 8),
    (", unicast pkts ", 4),
    (", multicast pkts ", 4),
    (", broadcast pkts ", 4),
    (", discards ", 4),
    ("\n\t      Out errors ", 4),
    (", promisc mode ", 4),
];
const ANY_LAN: Fields = &[
    ("\n\t      in high prio frames ", 4),
    (", in high prio octets ", 8),
    ("\n\t      in norm prio frames ", 4),
    (", in norm prio octets ", 8),
    ("\n\t      in ipm errors ", 4),
    (", oversized ", 4),
    (", in data errors ", 4),
    (", null addressed frames ", 4),
    ("\n\t      out high prio frames ", 4),
    (", out high prio octets ", 8),
    (", trans into frames ", 4),
    ("\n\t      in hc high prio octets ", 8),
    (", in hc norm prio octets ", 8),
    (", out hc high prio octets ", 8),
];
const VLAN: Fields = &[
    ("\n\t      vlan_id ", 4),
    (", octets ", 8),
    (", unicast_pkt ", 4),
    (", multicast_pkt ", 4),
    (", broadcast_pkt ", 4),
    (", discards ", 4),
];
const PROCESSOR: Fields = &[
    ("\n\t      5sec ", 4),
    (", 1min ", 4),
    (", 5min ", 4),
    (", total_mem ", 8),
    (", free_mem ", 8),
];
const FRAME: Fields = &[("\n\t      frame len ", 4)];
const SWITCH: Fields = &[
    ("\n\t      src vlan ", 4),
    (", src pri ", 4),
    (", dst vlan ", 4),
    (", dst pri ", 4),
];

impl Show {
    pub(super) fn sflow(&mut self, p: Part<'_>) -> Done {
        self.proto = "sflow";
        let version = p.u32(0)?;
        if version != 5 {
            say!(self, "sFlow version {version} packet not supported");
            return Ok(());
        }
        let six = p.u32(4)? != 1;
        let size = if six { 40 } else { 28 };
        self.o.s("sFlowv5");
        if p.len < size {
            say!(self, " [length {} < {size}]", p.len);
            return self.invalid_in(p);
        }
        p.need(size)?;
        self.o.s(if six { ", IPv6 agent " } else { ", IPv4 agent " });
        if six {
            self.ip6(p.array(8)?);
        } else {
            self.ip4(p.array(8)?);
        }
        let head = p.skip(size - 16);
        say!(self, ", agent-id {}", head.u32(0)?);
        if self.opt.verbose == 0 {
            say!(self, ", length {}", p.len);
            return Ok(());
        }
        let samples = head.u32(12)?;
        let (number, uptime) = (head.u32(4)?, head.u32(8)?);
        say!(self, ", seqnum {number}, uptime {uptime}, samples {samples}, length {}", p.len);
        let mut rest = p.skip(size);
        for _ in 0..samples {
            if rest.len == 0 {
                break;
            }
            let (kind, size) = (rest.u32(0)? & 0xfff, rest.u32(4)? as usize);
            self.o.s("\n\t");
            self.named(SAMPLES, kind, "Unknown");
            say!(self, " ({kind}), length {size},");
            let sample = rest.skip(8);
            if size > sample.len {
                return self.invalid_in(p);
            }
            let sample = sample.limit(size);
            let good = match kind {
                1 | 3 => self.sflow_flows(sample, kind == 3)?,
                2 | 4 => self.sflow_counts(sample, kind == 4)?,
                _ => {
                    self.dump_under("\n\t    ", sample, size);
                    sample.need(size)?;
                    true
                }
            };
            if !good {
                return self.invalid_in(p);
            }
            rest = rest.skip(8 + size);
        }
        Ok(())
    }

    /// The number of a sample, and where it was taken: the kind of the place in one byte and its number in three, or
    /// each in four. Returns what follows.
    fn sflow_source<'a>(&mut self, p: Part<'a>, wide: bool) -> Done<Part<'a>> {
        let (kind, index) = if wide {
            (p.u32(4)?, p.u32(8)?)
        } else {
            (u32::from(p.u8(4)?), p.u24(5)?)
        };
        say!(self, " seqnum {}, type {kind}, idx {index}", p.u32(0)?);
        Ok(p.skip(if wide { 12 } else { 8 }))
    }

    /// `false`: a length contradicts another, as for the next ones.
    fn sflow_flows(&mut self, p: Part<'_>, wide: bool) -> Done<bool> {
        let size = if wide { 44 } else { 32 };
        if p.len < size {
            return Ok(false);
        }
        p.need(size)?;
        let b = self.sflow_source(p, wide)?;
        say!(self, ", rate {}, pool {}, drops {}", b.u32(0)?, b.u32(4)?, b.u32(8)?);
        if !wide {
            say!(self, ", input {} output {}", b.u32(12)?, b.u32(16)?);
        }
        let records = p.u32(size - 4)?;
        say!(self, "{} records {records}", if wide { "," } else { "" });
        self.sflow_records(p.skip(size), records, true)
    }

    fn sflow_counts(&mut self, p: Part<'_>, wide: bool) -> Done<bool> {
        let size = if wide { 16 } else { 12 };
        if p.len < size {
            return Ok(false);
        }
        p.need(size)?;
        self.sflow_source(p, wide)?;
        let records = p.u32(size - 4)?;
        say!(self, ", records {records}");
        self.sflow_records(p.skip(size), records, false)
    }

    fn sflow_records(&mut self, mut p: Part<'_>, records: u32, flows: bool) -> Done<bool> {
        for _ in 0..records {
            if p.len < 8 {
                return Ok(false);
            }
            // The enterprise that gave the number, in the first 20 bits.
            let (kind, size) = (p.u32(0)?, p.u32(4)? as usize);
            let (enterprise, kind) = (kind >> 12, kind & 0xfff);
            let names = match (enterprise, flows) {
                (0, true) => FLOWS,
                (0, false) => COUNTERS,
                _ => &[],
            };
            say!(self, "\n\t    enterprise {enterprise}{}", if flows { " " } else { ", " });
            self.named(names, kind, "Unknown");
            say!(self, " ({kind}) length {size}");
            p = p.skip(8);
            if size > p.len {
                return Ok(false);
            }
            let record = p.limit(size);
            let good = match (enterprise, flows, kind) {
                (0, true, 1) => self.sflow_raw(record)?,
                (0, true, 2) => {
                    let good = record.len >= 20 && self.sflow_fields(record, FRAME)?;
                    if good {
                        say!(self, ", type {}", record.u32(20)?);
                    }
                    good
                }
                (0, true, 1001) => self.sflow_fields(record, SWITCH)?,
                (0, false, 1) => self.sflow_generic(record)?,
                (0, false, 2) => self.sflow_fields(record, ETHERNET)?,
                (0, false, 4) => self.sflow_fields(record, ANY_LAN)?,
                (0, false, 5) => self.sflow_fields(record, VLAN)?,
                (0, false, 1001) => self.sflow_fields(record, PROCESSOR)?,
                _ if name_of(names, kind).is_some() => true,
                _ => {
                    self.dump_under("\n\t\t", record, size);
                    record.need(size)?;
                    true
                }
            };
            if !good {
                return Ok(false);
            }
            p = p.skip(size);
        }
        Ok(true)
    }

    fn sflow_raw(&mut self, p: Part<'_>) -> Done<bool> {
        if p.len < 16 {
            return Ok(false);
        }
        p.need(16)?;
        let kind = p.u32(0)?;
        self.o.s("\n\t      protocol ");
        self.named(HEADERS, kind, "Unknown");
        let (length, stripped) = (p.u32(4)?, p.u32(8)?);
        say!(self, " ({kind}), length {length}, stripped bytes {stripped}, header_size {}", p.u32(12)?);
        Ok(true)
    }

    fn sflow_generic(&mut self, p: Part<'_>) -> Done<bool> {
        if p.len < 88 {
            return Ok(false);
        }
        p.need(24)?;
        let direction = p.u32(16)?;
        say!(self, "\n\t      ifindex {}, iftype {}, ifspeed {}", p.u32(0)?, p.u32(4)?, p.u64(8)?);
        say!(self, ", ifdirection {direction} (");
        self.named(DIRECTIONS, direction, "Unknown");
        let status = p.u32(20)?;
        let state = |bit| if status & bit != 0 { "up" } else { "down" };
        say!(self, ")\n\t      ifstatus {status}, adminstatus: {}, operstatus: {}", state(1), state(2));
        self.sflow_fields(p.skip(24), GENERIC)
    }

    fn sflow_fields(&mut self, p: Part<'_>, fields: Fields) -> Done<bool> {
        let size = fields.iter().map(|field| field.1).sum();
        if p.len < size {
            return Ok(false);
        }
        p.need(size)?;
        let mut at = 0;
        for &(text, size) in fields {
            self.o.s(text);
            let value = if size == 8 { p.u64(at)? } else { p.u32(at)?.into() };
            say!(self, "{value}");
            at += size;
        }
        Ok(true)
    }
}
