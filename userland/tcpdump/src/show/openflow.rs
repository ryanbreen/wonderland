//! OpenFlow 1.0 and 1.3 (the OpenFlow Switch Specification 1.0.0, 1.3.0, and 1.3.1): what a controller and its switches say.
use super::*;

type Names = &'static [(u32, &'static str)];

const VERSIONS: Names = &[
    (1, "1.0"),
    (2, "1.1"),
    (3, "1.2"),
    (4, "1.3"),
    (5, "1.4"),
    (6, "1.5"),
];
const VENDORS: Names = &[
    (0x002320, "Nicira Networks"),
    (0x001018, "Broadcom"),
    (0x002481, "HP"),
    (0x5c16c7, "Big Switch Networks"),
    (0x748771, "Infoblox Inc"),
    (0x4f4e_4600, "ONF Extensions"),
];
const TYPES_10: Names = &[
    (0, "HELLO"),
    (1, "ERROR"),
    (2, "ECHO_REQUEST"),
    (3, "ECHO_REPLY"),
    (4, "VENDOR"),
    (5, "FEATURES_REQUEST"),
    (6, "FEATURES_REPLY"),
    (7, "GET_CONFIG_REQUEST"),
    (8, "GET_CONFIG_REPLY"),
    (9, "SET_CONFIG"),
    (10, "PACKET_IN"),
    (11, "FLOW_REMOVED"),
    (12, "PORT_STATUS"),
    (13, "PACKET_OUT"),
    (14, "FLOW_MOD"),
    (15, "PORT_MOD"),
    (16, "STATS_REQUEST"),
    (17, "STATS_REPLY"),
    (18, "BARRIER_REQUEST"),
    (19, "BARRIER_REPLY"),
    (20, "QUEUE_GET_CONFIG_REQUEST"),
    (21, "QUEUE_GET_CONFIG_REPLY"),
];
const TYPES_13: Names = &[
    (0, "HELLO"),
    (1, "ERROR"),
    (2, "ECHO_REQUEST"),
    (3, "ECHO_REPLY"),
    (4, "EXPERIMENTER"),
    (5, "FEATURES_REQUEST"),
    (6, "FEATURES_REPLY"),
    (7, "GET_CONFIG_REQUEST"),
    (8, "GET_CONFIG_REPLY"),
    (9, "SET_CONFIG"),
    (10, "PACKET_IN"),
    (11, "FLOW_REMOVED"),
    (12, "PORT_STATUS"),
    (13, "PACKET_OUT"),
    (14, "FLOW_MOD"),
    (15, "GROUP_MOD"),
    (16, "PORT_MOD"),
    (17, "TABLE_MOD"),
    (18, "MULTIPART_REQUEST"),
    (19, "MULTIPART_REPLY"),
    (20, "BARRIER_REQUEST"),
    (21, "BARRIER_REPLY"),
    (22, "QUEUE_GET_CONFIG_REQUEST"),
    (23, "QUEUE_GET_CONFIG_REPLY"),
    (24, "ROLE_REQUEST"),
    (25, "ROLE_REPLY"),
    (26, "GET_ASYNC_REQUEST"),
    (27, "GET_ASYNC_REPLY"),
    (28, "SET_ASYNC"),
    (29, "METER_MOD"),
];

/// The kinds of errors, by their numbers, and the codes of each one, by theirs.
type Errors = &'static [(&'static str, &'static [&'static str])];
const ERRORS_10: Errors = &[
    ("HELLO_FAILED", &["INCOMPATIBLE", "EPERM"]),
    (
        "BAD_REQUEST",
        &[
            "BAD_VERSION",
            "BAD_TYPE",
            "BAD_STAT",
            "BAD_VENDOR",
            "BAD_SUBTYPE",
            "EPERM",
            "BAD_LEN",
            "BUFFER_EMPTY",
            "BUFFER_UNKNOWN",
        ],
    ),
    (
        "BAD_ACTION",
        &[
            "BAD_TYPE",
            "BAD_LEN",
            "BAD_VENDOR",
            "BAD_VENDOR_TYPE",
            "BAD_OUT_PORT",
            "BAD_ARGUMENT",
            "EPERM",
            "TOO_MANY",
            "BAD_QUEUE",
        ],
    ),
    (
        "FLOW_MOD_FAILED",
        &[
            "ALL_TABLES_FULL",
            "OVERLAP",
            "EPERM",
            "BAD_EMERG_TIMEOUT",
            "BAD_COMMAND",
            "UNSUPPORTED",
        ],
    ),
    ("PORT_MOD_FAILED", &["BAD_PORT", "BAD_HW_ADDR"]),
    ("QUEUE_OP_FAILED", &["BAD_PORT", "BAD_QUEUE", "EPERM"]),
];
const ERRORS_13: Errors = &[
    ("HELLO_FAILED", &["INCOMPATIBLE", "EPERM"]),
    (
        "BAD_REQUEST",
        &[
            "BAD_VERSION",
            "BAD_TYPE",
            "BAD_MULTIPART",
            "BAD_EXPERIMENTER",
            "BAD_EXP_TYPE",
            "EPERM",
            "BAD_LEN",
            "BUFFER_EMPTY",
            "BUFFER_UNKNOWN",
            "BAD_TABLE_ID",
            "IS_SLAVE",
            "BAD_PORT",
            "BAD_PACKET",
            "MULTIPART_BUFFER_OVERFLOW",
        ],
    ),
    (
        "BAD_ACTION",
        &[
            "BAD_TYPE",
            "BAD_LEN",
            "BAD_EXPERIMENTER",
            "BAD_EXP_TYPE",
            "BAD_OUT_PORT",
            "BAD_ARGUMENT",
            "EPERM",
            "TOO_MANY",
            "BAD_QUEUE",
            "BAD_OUT_GROUP",
            "MATCH_INCONSISTENT",
            "UNSUPPORTED_ORDER",
            "BAD_TAG",
            "BAD_SET_TYPE",
            "BAD_SET_LEN",
            "BAD_SET_ARGUMENT",
        ],
    ),
    (
        "BAD_INSTRUCTION",
        &[
            "UNKNOWN_INST",
            "UNSUP_INST",
            "BAD_TABLE_ID",
            "UNSUP_METADATA",
            "UNSUP_METADATA_MASK",
            "BAD_EXPERIMENTER",
            "BAD_EXP_TYPE",
            "BAD_LEN",
            "EPERM",
        ],
    ),
    (
        "BAD_MATCH",
        &[
            "BAD_TYPE",
            "BAD_LEN",
            "BAD_TAG",
            "BAD_DL_ADDR_MASK",
            "BAD_NW_ADDR_MASK",
            "BAD_WILDCARDS",
            "BAD_FIELD",
            "BAD_VALUE",
            "BAD_MASK",
            "BAD_PREREQ",
            "DUP_FIELD",
            "EPERM",
        ],
    ),
    (
        "FLOW_MOD_FAILED",
        &[
            "UNKNOWN",
            "TABLE_FULL",
            "BAD_TABLE_ID",
            "OVERLAP",
            "EPERM",
            "BAD_TIMEOUT",
            "BAD_COMMAND",
            "BAD_FLAGS",
        ],
    ),
    (
        "GROUP_MOD_FAILED",
        &[
            "GROUP_EXISTS",
            "INVALID_GROUP",
            "WEIGHT_UNSUPPORTED",
            "OUT_OF_GROUPS",
            "OUT_OF_BUCKETS",
            "CHAINING_UNSUPPORTED",
            "WATCH_UNSUPPORTED",
            "LOOP",
            "UNKNOWN_GROUP",
            "CHAINED_GROUP",
            "BAD_TYPE",
            "BAD_COMMAND",
            "BAD_BUCKET",
            "BAD_WATCH",
            "EPERM",
        ],
    ),
    (
        "PORT_MOD_FAILED",
        &[
            "BAD_PORT",
            "BAD_HW_ADDR",
            "BAD_CONFIG",
            "BAD_ADVERTISE",
            "EPERM",
        ],
    ),
    ("TABLE_MOD_FAILED", &["BAD_TABLE", "BAD_CONFIG", "EPERM"]),
    ("QUEUE_OP_FAILED", &["BAD_PORT", "BAD_QUEUE", "EPERM"]),
    ("SWITCH_CONFIG_FAILED", &["BAD_FLAGS", "BAD_LEN", "EPERM"]),
    ("ROLE_REQUEST_FAILED", &["STALE", "UNSUP", "BAD_ROLE"]),
    (
        "METER_MOD_FAILED",
        &[
            "UNKNOWN",
            "METER_EXISTS",
            "INVALID_METER",
            "UNKNOWN_METER",
            "BAD_COMMAND",
            "BAD_FLAGS",
            "BAD_RATE",
            "BAD_BURST",
            "BAD_BAND",
            "BAD_BAND_VALUE",
            "OUT_OF_METERS",
            "OUT_OF_BANDS",
        ],
    ),
    (
        "TABLE_FEATURES_FAILED",
        &[
            "BAD_TABLE",
            "BAD_METADATA",
            "BAD_TYPE",
            "BAD_LEN",
            "BAD_ARGUMENT",
            "EPERM",
        ],
    ),
];

const CAPABILITIES_10: Names = &[
    (1, "FLOW_STATS"),
    (2, "TABLE_STATS"),
    (4, "PORT_STATS"),
    (8, "STP"),
    (0x10, "RESERVED"),
    (0x20, "IP_REASM"),
    (0x40, "QUEUE_STATS"),
    (0x80, "ARP_MATCH_IP"),
];
const CAPABILITIES_13: Names = &[
    (1, "FLOW_STATS"),
    (2, "TABLE_STATS"),
    (4, "PORT_STATS"),
    (8, "GROUP_STATS"),
    (0x20, "IP_REASM"),
    (0x40, "QUEUE_STATS"),
    (0x100, "PORT_BLOCKED"),
];
const CONFIG_10: Names = &[
    (1, "PORT_DOWN"),
    (2, "NO_STP"),
    (4, "NO_RECV"),
    (8, "NO_RECV_STP"),
    (0x10, "NO_FLOOD"),
    (0x20, "NO_FWD"),
    (0x40, "NO_PACKET_IN"),
];
const CONFIG_13: Names = &[
    (1, "PORT_DOWN"),
    (4, "NO_RECV"),
    (0x20, "NO_FWD"),
    (0x40, "NO_PACKET_IN"),
];
const STATE_13: Names = &[(1, "LINK_DOWN"), (2, "BLOCKED"), (4, "LIVE")];
const FEATURES_10: Names = &[
    (1, "10MB_HD"),
    (2, "10MB_FD"),
    (4, "100MB_HD"),
    (8, "100MB_FD"),
    (0x10, "1GB_HD"),
    (0x20, "1GB_FD"),
    (0x40, "10GB_FD"),
    (0x80, "COPPER"),
    (0x100, "FIBER"),
    (0x200, "AUTONEG"),
    (0x400, "PAUSE"),
    (0x800, "PAUSE_ASYM"),
];
const FEATURES_13: Names = &[
    (1, "10MB_HD"),
    (2, "10MB_FD"),
    (4, "100MB_HD"),
    (8, "100MB_FD"),
    (0x10, "1GB_HD"),
    (0x20, "1GB_FD"),
    (0x40, "10GB_FD"),
    (0x80, "40GB_FD"),
    (0x100, "100GB_FD"),
    (0x200, "1TB_FD"),
    (0x400, "OTHER"),
    (0x800, "COPPER"),
    (0x1000, "FIBER"),
    (0x2000, "AUTONEG"),
    (0x4000, "PAUSE"),
    (0x8000, "PAUSE_ASYM"),
];
const FRAGMENTS: Names = &[(0, "FRAG_NORMAL"), (1, "FRAG_DROP"), (2, "FRAG_REASM")];
const COMMANDS: Names = &[
    (0, "ADD"),
    (1, "MODIFY"),
    (2, "MODIFY_STRICT"),
    (3, "DELETE"),
    (4, "DELETE_STRICT"),
];
const FLOW_FLAGS: Names = &[(1, "SEND_FLOW_REM"), (2, "CHECK_OVERLAP"), (4, "EMERG")];
const STATS: Names = &[
    (0, "DESC"),
    (1, "FLOW"),
    (2, "AGGREGATE"),
    (3, "TABLE"),
    (4, "PORT"),
    (5, "QUEUE"),
    (0xffff, "VENDOR"),
];
const WILDCARDS: Names = &[
    (IN_PORT, "IN_PORT"),
    (DL_VLAN, "DL_VLAN"),
    (DL_SRC, "DL_SRC"),
    (DL_DST, "DL_DST"),
    (DL_TYPE, "DL_TYPE"),
    (NW_PROTO, "NW_PROTO"),
    (TP_SRC, "TP_SRC"),
    (TP_DST, "TP_DST"),
    (DL_VLAN_PCP, "DL_VLAN_PCP"),
    (NW_TOS, "NW_TOS"),
];
const IN_PORT: u32 = 1;
const DL_VLAN: u32 = 2;
const DL_SRC: u32 = 4;
const DL_DST: u32 = 8;
const DL_TYPE: u32 = 0x10;
const NW_PROTO: u32 = 0x20;
const TP_SRC: u32 = 0x40;
const TP_DST: u32 = 0x80;
const DL_VLAN_PCP: u32 = 1 << 20;
const NW_TOS: u32 = 1 << 21;
/// All of them, with the six bits each for how much of the two addresses is left out.
const ALL_WILDCARDS: u32 = 0x3f_ffff;

const ACTIONS: Names = &[
    (0, "OUTPUT"),
    (1, "SET_VLAN_VID"),
    (2, "SET_VLAN_PCP"),
    (3, "STRIP_VLAN"),
    (4, "SET_DL_SRC"),
    (5, "SET_DL_DST"),
    (6, "SET_NW_SRC"),
    (7, "SET_NW_DST"),
    (8, "SET_NW_TOS"),
    (9, "SET_TP_SRC"),
    (10, "SET_TP_DST"),
    (11, "ENQUEUE"),
    (0xffff, "VENDOR"),
];
const ACTION_BITS: Names = &[
    (1, "OUTPUT"),
    (2, "SET_VLAN_VID"),
    (4, "SET_VLAN_PCP"),
    (8, "STRIP_VLAN"),
    (0x10, "SET_DL_SRC"),
    (0x20, "SET_DL_DST"),
    (0x40, "SET_NW_SRC"),
    (0x80, "SET_NW_DST"),
    (0x100, "SET_NW_TOS"),
    (0x200, "SET_TP_SRC"),
    (0x400, "SET_TP_DST"),
    (0x800, "ENQUEUE"),
];
const IN_REASONS: Names = &[(0, "NO_MATCH"), (1, "ACTION")];
const REMOVED_REASONS: Names = &[(0, "IDLE_TIMEOUT"), (1, "HARD_TIMEOUT"), (2, "DELETE")];
const PORT_REASONS: Names = &[(0, "ADD"), (1, "DELETE"), (2, "MODIFY")];
const ROLES: Names = &[(0, "NOCHANGE"), (1, "EQUAL"), (2, "MASTER"), (3, "SLAVE")];
const IN_MASK: Names = &[(1, "NO_MATCH"), (2, "ACTION"), (4, "INVALID_TTL")];
const PORT_MASK: Names = &[(1, "ADD"), (2, "DELETE"), (4, "MODIFY")];
const REMOVED_MASK: Names = &[
    (1, "IDLE_TIMEOUT"),
    (2, "HARD_TIMEOUT"),
    (4, "DELETE"),
    (8, "GROUP_DELETE"),
];
const VERSION_BITS: Names = &[
    (2, "1.0"),
    (4, "1.1"),
    (8, "1.2"),
    (0x10, "1.3"),
    (0x20, "1.4"),
    (0x40, "1.5"),
];
/// The numbers behind the ports of a switch, without the bits above the lowest eight.
const PORTS: Names = &[
    (0x00, "MAX"),
    (0xf8, "IN_PORT"),
    (0xf9, "TABLE"),
    (0xfa, "NORMAL"),
    (0xfb, "FLOOD"),
    (0xfc, "ALL"),
    (0xfd, "CONTROLLER"),
    (0xfe, "LOCAL"),
];

impl Show {
    /// The messages of one segment.
    pub(super) fn openflow(&mut self, mut p: Part<'_>) -> Done {
        self.proto = "openflow";
        self.o.s(": OpenFlow");
        while p.len > 0 {
            let version = p.u8(0)?;
            self.o.s("\n\tversion ");
            self.openflow_name(VERSIONS, version.into(), 2, "unknown");
            if p.len < 2 {
                self.o.s(" (end of TCP payload)");
                return Ok(());
            }
            let kind = p.u8(1)?;
            let types = match version {
                1 => TYPES_10,
                4 => TYPES_13,
                _ => &[],
            };
            self.o.s(", type ");
            self.openflow_name(types, kind.into(), 2, "unknown");
            if p.len < 4 {
                self.o.s(" (end of TCP payload)");
                return Ok(());
            }
            let length = p.size(2)?;
            say!(self, ", length {length}");
            if length < 8 {
                self.o.s(" (too short!)");
            }
            if p.len < 8 {
                self.o.s(" (end of TCP payload)");
                return Ok(());
            }
            let xid = p.u32(4)?;
            say!(self, ", xid 0x{xid:08x}");
            if length < 8 {
                return self.invalid_in(p);
            }
            let body = p.within(8, length - 8);
            let body = Part {
                d: &body.d[..body.d.len().min(body.len)],
                ..body
            };
            match version {
                1 => self.openflow_10(kind, body)?,
                4 => self.openflow_13(kind, body)?,
                _ => body.need(body.len)?,
            }
            self.proto = "openflow";
            p = p.skip(length);
        }
        Ok(())
    }

    /// A name, or a word with the number in so many digits of base 16.
    fn openflow_name(&mut self, table: Names, value: u32, digits: usize, word: &str) {
        match name_of(table, value) {
            Some(name) => self.o.s(name),
            None => say!(self, "{word} (0x{value:0digits$x})"),
        }
    }
    /// A set of flags, the names of the ones that are set, and whether there are more than those.
    fn openflow_bits(&mut self, value: u32, digits: usize, names: Names, known: u32) {
        say!(self, "0x{value:0digits$x}");
        if names.iter().any(|(bit, _)| value & bit != 0) {
            self.o.s(" (");
            self.bits(value, names);
            self.o.c(b')');
        }
        if value & !known != 0 {
            self.o.s(" (bogus)");
        }
    }
    fn openflow_flags(&mut self, value: u32, names: Names) {
        let known = names.iter().fold(0, |all, (bit, _)| all | bit);
        self.openflow_bits(value, 8, names, known);
    }
    /// Bytes that nothing here explains.
    fn openflow_data(&mut self, p: Part<'_>) -> Done {
        if p.len > 0 {
            say!(self, "\n\t data ({} octets)", p.len);
            if self.opt.verbose > 1 {
                self.hex_ascii("\n\t  ", p.d, 0);
            }
        }
        p.need(p.len)
    }
    /// A packet that the switch and the controller hand to each other.
    fn openflow_frame(&mut self, p: Part<'_>) -> Done {
        if p.len > 0 {
            say!(self, "\n\t data ({} octets)", p.len);
            if self.opt.verbose > 2 {
                self.o.s(", frame decoding below\n");
                // In a few words.
                let verbose = std::mem::take(&mut self.opt.verbose);
                let done = self.ethernet(p);
                self.opt.verbose = verbose;
                done?;
            }
        }
        p.need(p.len)
    }
    fn openflow_vendor(&mut self, vendor: u32) {
        say!(self, "0x{vendor:08x} (");
        self.o.s(name_of(VENDORS, vendor)
            .or_else(|| name_of(super::link::OUIS, vendor))
            .unwrap_or("unknown"));
        self.o.c(b')');
    }
    /// A port of version 1.0, whose reserved numbers begin at 0xff00.
    fn openflow_port(&mut self, port: u16) {
        match port {
            0xffff => self.o.s("NONE"),
            0xff00.. => match name_of(PORTS, (port & 0xff).into()) {
                Some(name) => self.o.s(name),
                None => self.o.dec(port),
            },
            _ => self.o.dec(port),
        }
    }
    /// A port of version 1.3, whose reserved numbers begin at 0xffffff00.
    fn openflow_wide_port(&mut self, port: u32) {
        let last = port.checked_sub(0xffff_ff00);
        match last.and_then(|n| name_of(PORTS, n)) {
            Some(name) => self.o.s(name),
            None if port == u32::MAX => self.o.s("ANY"),
            None => self.o.dec(port),
        }
    }
    fn openflow_buffer(&mut self, buffer: u32) {
        match buffer {
            u32::MAX => self.o.s("NONE"),
            _ => say!(self, "0x{buffer:08x}"),
        }
    }
    fn openflow_error(&mut self, errors: Errors, p: Part<'_>) -> Done {
        if p.len < 4 {
            return self.invalid_in(p);
        }
        let (kind, code) = (p.u16(0)?, p.size(2)?);
        self.o.s("\n\t type ");
        let codes = match errors.get(usize::from(kind)) {
            Some((name, codes)) => {
                self.o.s(name);
                *codes
            }
            None if kind == 0xffff && errors.len() > 6 => {
                say!(self, "EXPERIMENTER, exp_type 0x{code:04x}");
                return self.openflow_data(p.skip(4));
            }
            None => {
                say!(self, "invalid (0x{kind:04x})");
                &[]
            }
        };
        self.o.s(", code ");
        match codes.get(code) {
            Some(name) => self.o.s(name),
            None => say!(self, "invalid (0x{code:04x})"),
        }
        self.openflow_data(p.skip(4))
    }

    // Version 1.0.

    fn openflow_10(&mut self, kind: u8, p: Part<'_>) -> Done {
        // What the message has at least, and whether it has no more than that.
        let (least, exact) = match kind {
            1 | 4 | 16 | 17 => (4, false),
            5 | 7 | 18 | 19 => (0, true),
            6 => (24, false),
            8 | 9 | 20 => (4, true),
            10 => (10, false),
            11 => (80, true),
            12 => (56, true),
            13 | 21 => (8, false),
            14 => (64, false),
            15 => (24, true),
            _ => (0, false),
        };
        if p.len < least || exact && p.len > least {
            return self.invalid_in(p);
        }
        if self.opt.verbose == 0 {
            return p.need(p.len);
        }
        match kind {
            0 | 2 | 3 => self.openflow_data(p),
            1 => self.openflow_error(ERRORS_10, p),
            4 => {
                let vendor = p.u32(0)?;
                self.o.s(", vendor ");
                self.openflow_vendor(vendor);
                self.openflow_data(p.skip(4))
            }
            6 => self.openflow_features(p),
            8 | 9 => {
                let (flags, most) = (p.u16(0)?, p.u16(2)?);
                self.o.s("\n\t flags ");
                self.openflow_name(FRAGMENTS, flags.into(), 4, "invalid");
                say!(self, ", miss_send_len {most}");
                Ok(())
            }
            10 => {
                let (buffer, total) = (p.u32(0)?, p.u16(4)?);
                let (port, reason) = (p.u16(6)?, p.u8(8)?);
                self.o.s("\n\t buffer_id ");
                self.openflow_buffer(buffer);
                say!(self, ", total_len {total}, in_port ");
                self.openflow_port(port);
                self.o.s(", reason ");
                self.openflow_name(IN_REASONS, reason.into(), 2, "invalid");
                self.openflow_frame(p.skip(10))
            }
            11 => {
                self.openflow_match("\n\t match ", p)?;
                let (cookie, priority) = (p.u64(40)?, p.u16(48)?);
                let reason = p.u8(50)?;
                say!(self, "\n\t cookie 0x{cookie:016x}");
                if priority != 0 {
                    say!(self, ", priority {priority}");
                }
                self.o.s(", reason ");
                self.openflow_name(REMOVED_REASONS, reason.into(), 2, "unknown");
                let (seconds, rest, idle) = (p.u32(52)?, p.u32(56)?, p.u16(60)?);
                say!(self, ", duration_sec {seconds}, duration_nsec {rest}");
                if idle != 0 {
                    say!(self, ", idle_timeout {idle}");
                }
                let (packets, bytes) = (p.u64(64)?, p.u64(72)?);
                say!(self, ", packet_count {packets}, byte_count {bytes}");
                Ok(())
            }
            12 => {
                let reason = p.u8(0)?;
                self.o.s("\n\t reason ");
                self.openflow_name(PORT_REASONS, reason.into(), 2, "invalid");
                self.openflow_phy(p.skip(8))
            }
            13 => {
                let (buffer, port, size) = (p.u32(0)?, p.u16(4)?, p.size(6)?);
                say!(self, "\n\t buffer_id 0x{buffer:08x}, in_port ");
                self.openflow_port(port);
                say!(self, ", actions_len {size}");
                let rest = p.skip(8);
                if size > rest.len {
                    say!(self, " [actions_len {size} > {}]", rest.len);
                    return self.invalid_in(p);
                }
                self.openflow_actions("\n\t action ", rest.limit(size))?;
                self.openflow_frame(rest.skip(size))
            }
            14 => self.openflow_flow_mod(p),
            15 => {
                let (port, address) = (p.u16(0)?, p.get(2, 6)?);
                self.o.s("\n\t port_no ");
                self.openflow_port(port);
                self.o.s(", hw_addr ");
                self.mac(address);
                self.openflow_port_mod(p.skip(8), CONFIG_10, FEATURES_10)
            }
            16 => self.openflow_stats_request(p),
            17 => self.openflow_stats_reply(p),
            20 => {
                let port = p.u16(0)?;
                self.o.s("\n\t port ");
                self.openflow_port(port);
                Ok(())
            }
            21 => self.openflow_queues(p),
            _ => p.need(p.len),
        }
    }

    fn openflow_features(&mut self, p: Part<'_>) -> Done {
        let (path, buffers, tables) = (p.u64(0)?, p.u32(8)?, p.u8(12)?);
        say!(
            self,
            "\n\t dpid 0x{path:016x}, n_buffers {buffers}, n_tables {tables}"
        );
        let capabilities = p.u32(16)?;
        self.o.s("\n\t capabilities ");
        // The reserved bit shall be zero.
        self.openflow_bits(capabilities, 8, CAPABILITIES_10, 0xef);
        let actions = p.u32(20)?;
        self.o.s("\n\t actions ");
        self.openflow_flags(actions, ACTION_BITS);
        let mut p = p.skip(24);
        while p.len > 0 {
            if p.len < 48 {
                say!(self, "\n\t  [remaining length {} < 48]", p.len);
                return self.invalid_in(p);
            }
            self.openflow_phy(p.limit(48))?;
            p = p.skip(48);
        }
        Ok(())
    }

    /// A port, as version 1.0 describes it.
    fn openflow_phy(&mut self, p: Part<'_>) -> Done {
        let (port, address, name) = (p.u16(0)?, p.get(2, 6)?, p.get(8, 16)?);
        self.o.s("\n\t  port_no ");
        self.openflow_port(port);
        self.openflow_phy_name(address, name);
        if self.opt.verbose < 2 {
            return Ok(());
        }
        let (config, state) = (p.u32(24)?, p.u32(28)?);
        self.o.s("\n\t   config ");
        self.openflow_flags(config, CONFIG_10);
        say!(self, "\n\t   state 0x{state:08x} (STP_");
        self.o
            .s(["LISTEN", "LEARN", "FORWARD", "BLOCK"][(state >> 8 & 3) as usize]);
        self.o.s(if state & 1 != 0 { ", LINK_DOWN)" } else { ")" });
        if state & !0x301 != 0 {
            self.o.s(" (bogus)");
        }
        self.openflow_phy_features(p.skip(32), FEATURES_10)
    }
    fn openflow_phy_name(&mut self, address: &[u8], name: &[u8]) {
        self.o.s(", hw_addr ");
        self.mac(address);
        self.o.s(", name '");
        self.word(name);
        self.o.c(b'\'');
    }
    fn openflow_phy_features(&mut self, p: Part<'_>, names: Names) -> Done {
        for (i, label) in ["curr", "advertised", "supported", "peer"]
            .iter()
            .enumerate()
        {
            let value = p.u32(4 * i)?;
            say!(self, "\n\t   {label} ");
            self.openflow_flags(value, names);
        }
        Ok(())
    }
    /// The end of a message that sets up a port.
    fn openflow_port_mod(&mut self, p: Part<'_>, config: Names, features: Names) -> Done {
        for (i, label) in ["config", "mask", "advertise"].iter().enumerate() {
            let value = p.u32(4 * i)?;
            say!(self, "\n\t  {label} ");
            self.openflow_flags(value, if i < 2 { config } else { features });
        }
        Ok(())
    }

    /// The 40 bytes that say which packets a flow has.
    fn openflow_match(&mut self, indent: &str, p: Part<'_>) -> Done {
        p.need(40)?;
        let wild = p.u32(0)?;
        let has = |bit| wild & bit == 0;
        if wild & !ALL_WILDCARDS != 0 {
            let before = indent.trim_end_matches("match ");
            say!(self, "{before}wildcards 0x{wild:08x} (bogus)");
        }
        if has(IN_PORT) {
            say!(self, "{indent}in_port ");
            self.openflow_port(p.u16(4)?);
        }
        for (bit, at, label) in [(DL_SRC, 6, "dl_src "), (DL_DST, 12, "dl_dst ")] {
            if has(bit) {
                say!(self, "{indent}{label}");
                self.mac(p.get(at, 6)?);
            }
        }
        if has(DL_VLAN) {
            say!(self, "{indent}dl_vlan ");
            self.openflow_vlan(p.u16(18)?);
        }
        if has(DL_VLAN_PCP) {
            say!(self, "{indent}dl_vlan_pcp ");
            self.openflow_priority(p.u8(20)?);
        }
        let (ether, protocol) = (p.u16(22)?, p.u8(25)?);
        if has(DL_TYPE) {
            say!(self, "{indent}dl_type 0x{ether:04x}");
        }
        if has(NW_TOS) {
            let tos = p.u8(24)?;
            say!(self, "{indent}nw_tos 0x{tos:02x}");
        }
        if has(NW_PROTO) {
            let arp = has(DL_TYPE) && ether == 0x806;
            let label = if arp { "arp_opcode" } else { "nw_proto" };
            say!(self, "{indent}{label} {protocol}");
        }
        for (shift, at, label) in [(8, 28, "nw_src "), (14, 32, "nw_dst ")] {
            let left_out = wild >> shift & 63;
            if left_out < 32 {
                say!(self, "{indent}{label}");
                self.ip4(p.array(at)?);
                say!(self, "/{}", 32 - left_out);
            }
        }
        let icmp = has(DL_TYPE) && ether == 0x800 && has(NW_PROTO) && protocol == 1;
        let labels = if icmp {
            ["icmp_type", "icmp_code"]
        } else {
            ["tp_src", "tp_dst"]
        };
        for (i, bit) in [TP_SRC, TP_DST].into_iter().enumerate() {
            if has(bit) {
                let port = p.u16(36 + 2 * i)?;
                say!(self, "{indent}{} {port}", labels[i]);
            }
        }
        Ok(())
    }
    fn openflow_vlan(&mut self, vlan: u16) {
        match vlan {
            0xffff => self.o.s("NONE"),
            _ => {
                self.o.dec(vlan);
                if !(1..0xfff).contains(&vlan) {
                    self.o.s(" (bogus)");
                }
            }
        }
    }
    fn openflow_priority(&mut self, priority: u8) {
        self.o.dec(priority);
        if priority > 7 {
            self.o.s(" (bogus)");
        }
    }

    fn openflow_flow_mod(&mut self, p: Part<'_>) -> Done {
        self.openflow_match("\n\t match ", p)?;
        let (cookie, command) = (p.u64(40)?, p.u16(48)?);
        say!(self, "\n\t cookie 0x{cookie:016x}, command ");
        self.openflow_name(COMMANDS, command.into(), 4, "invalid");
        self.openflow_times(&[
            (", idle_timeout ", p.u16(50)?),
            (", hard_timeout ", p.u16(52)?),
            (", priority ", p.u16(54)?),
        ]);
        let (buffer, port, flags) = (p.u32(56)?, p.u16(60)?, p.u16(62)?);
        match command {
            0..=2 => {
                self.o.s(", buffer_id ");
                self.openflow_buffer(buffer);
            }
            3 | 4 => {
                self.o.s(", out_port ");
                self.openflow_port(port);
            }
            _ => {}
        }
        self.o.s(", flags ");
        self.openflow_bits(flags.into(), 4, FLOW_FLAGS, 7);
        self.openflow_actions("\n\t action ", p.skip(64))
    }
    /// The ones of these that are not zero.
    fn openflow_times(&mut self, times: &[(&str, u16)]) {
        for (label, value) in times {
            if *value != 0 {
                say!(self, "{label}{value}");
            }
        }
    }

    fn openflow_actions(&mut self, indent: &str, mut p: Part<'_>) -> Done {
        while p.len > 0 {
            self.o.s(indent);
            if p.len < 8 {
                say!(self, "[remaining length {} < 8]", p.len);
                return self.invalid_in(p);
            }
            let (kind, size) = (p.u16(0)?, p.size(2)?);
            self.o.s("type ");
            self.openflow_name(ACTIONS, kind.into(), 4, "invalid");
            say!(self, ", len {size}");
            if size < 8 {
                say!(self, " [alen {size} < 8]");
                return self.invalid_in(p);
            }
            if size > p.len {
                say!(self, " [alen {size} > {}]", p.len);
                return self.invalid_in(p);
            }
            let one = p.limit(size);
            p = p.skip(size);
            let right = match kind {
                0..=3 | 6..=10 => size == 8,
                4 | 5 | 11 => size == 16,
                _ => true,
            };
            if !right {
                self.o.s(" (bogus)");
                one.need(size)?;
                continue;
            }
            match kind {
                0 => {
                    let (port, most) = (one.u16(4)?, one.u16(6)?);
                    self.o.s(", port ");
                    self.openflow_port(port);
                    if port == 0xfffd {
                        say!(self, ", max_len {most}");
                    }
                }
                1 => {
                    let vlan = one.u16(4)?;
                    self.o.s(", vlan_vid ");
                    self.openflow_vlan(vlan);
                }
                2 => {
                    let priority = one.u8(4)?;
                    self.o.s(", vlan_pcp ");
                    self.openflow_priority(priority);
                }
                4 | 5 => {
                    let address = one.get(4, 6)?;
                    self.o.s(", dl_addr ");
                    self.mac(address);
                }
                6 | 7 => {
                    let address = one.array(4)?;
                    self.o.s(", nw_addr ");
                    self.ip4(address);
                }
                8 => {
                    let tos = one.u8(4)?;
                    say!(self, ", nw_tos 0x{tos:02x}");
                }
                9 | 10 => {
                    let port = one.u16(4)?;
                    say!(self, ", tp_port {port}");
                }
                11 => {
                    let (port, queue) = (one.u16(4)?, one.u32(12)?);
                    self.o.s(", port ");
                    self.openflow_port(port);
                    say!(self, ", queue_id {queue}");
                }
                0xffff => {
                    let vendor = one.u32(4)?;
                    self.o.s(", vendor ");
                    self.openflow_vendor(vendor);
                    self.openflow_data(one.skip(8))?;
                }
                _ => one.need(size)?,
            }
        }
        Ok(())
    }

    fn openflow_stats_request(&mut self, p: Part<'_>) -> Done {
        let (kind, flags) = (p.u16(0)?, p.u16(2)?);
        self.o.s("\n\t type ");
        self.openflow_name(STATS, kind.into(), 4, "invalid");
        self.o.s(", flags ");
        self.openflow_bits(flags.into(), 4, &[], 0);
        let p = p.skip(4);
        let size = match kind {
            0 | 3 => 0,
            1 | 2 => 44,
            4 | 5 => 8,
            0xffff => return self.openflow_stats_vendor(p),
            _ => return p.need(p.len),
        };
        if p.len != size {
            say!(self, " [len {} != {size}]", p.len);
            return self.invalid_in(p);
        }
        match kind {
            1 | 2 => {
                self.openflow_match("\n\t match ", p)?;
                let (table, port) = (p.u8(40)?, p.u16(42)?);
                self.o.s("\n\t table_id ");
                self.openflow_table(table);
                self.o.s(", out_port ");
                self.openflow_port(port);
            }
            4 => {
                let port = p.u16(0)?;
                self.o.s("\n\t port_no ");
                self.openflow_port(port);
            }
            5 => {
                let (port, queue) = (p.u16(0)?, p.u32(4)?);
                self.o.s("\n\t port_no ");
                self.openflow_port(port);
                self.o.s(", queue_id ");
                match queue {
                    u32::MAX => self.o.s("ALL"),
                    _ => self.o.dec(queue),
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn openflow_table(&mut self, table: u8) {
        match table {
            0xfe => self.o.s("EMERG"),
            0xff => self.o.s("ALL"),
            _ => self.o.dec(table),
        }
    }
    fn openflow_stats_vendor(&mut self, p: Part<'_>) -> Done {
        if p.len < 4 {
            say!(self, " [len {} < 4]", p.len);
            return self.invalid_in(p);
        }
        let vendor = p.u32(0)?;
        self.o.s(", vendor ");
        self.openflow_vendor(vendor);
        self.openflow_data(p.skip(4))
    }
    fn openflow_stats_reply(&mut self, p: Part<'_>) -> Done {
        let (kind, flags) = (p.u16(0)?, p.u16(2)?);
        self.o.s("\n\t type ");
        self.openflow_name(STATS, kind.into(), 4, "invalid");
        self.o.s(", flags ");
        self.openflow_bits(flags.into(), 4, &[(1, "MORE")], 1);
        let mut p = p.skip(4);
        // The size of each entry.
        let size = match kind {
            0 => {
                if p.len != 1056 {
                    say!(self, "\n\t  [len {} != 1056]", p.len);
                    return self.invalid_in(p);
                }
                for (at, size, label) in [
                    (0, 256, "mfr_desc"),
                    (256, 256, "hw_desc"),
                    (512, 256, "sw_desc"),
                    (768, 32, "serial_num"),
                    (800, 256, "dp_desc"),
                ] {
                    let text = p.get(at, size)?;
                    say!(self, "\n\t  {label} '");
                    self.word(text);
                    self.o.c(b'\'');
                }
                return Ok(());
            }
            1 => return self.openflow_flow_stats(p),
            2 => {
                if p.len != 24 {
                    say!(self, "\n\t [remaining length {} != 24]", p.len);
                    return self.invalid_in(p);
                }
                let (packets, bytes, flows) = (p.u64(0)?, p.u64(8)?, p.u32(16)?);
                say!(
                    self,
                    "\n\t packet_count {packets}, byte_count {bytes}, flow_count {flows}"
                );
                return Ok(());
            }
            3 => 64,
            4 => 104,
            5 => 32,
            0xffff => return self.openflow_stats_vendor(p),
            _ => return p.need(p.len),
        };
        while p.len > 0 {
            if p.len < size {
                say!(self, "\n\t  [remaining length {} < {size}]", p.len);
                return self.invalid_in(p);
            }
            let one = p.limit(size);
            p = p.skip(size);
            if kind == 3 {
                self.openflow_table_stats(one)?;
                continue;
            }
            let port = one.u16(0)?;
            self.o.s("\n\t  port_no ");
            self.openflow_port(port);
            let labels: &[&str] = if kind == 4 {
                if self.opt.verbose < 2 {
                    continue;
                }
                &[
                    "rx_packets",
                    "tx_packets",
                    "rx_bytes",
                    "tx_bytes",
                    "rx_dropped",
                    "tx_dropped",
                    "rx_errors",
                    "tx_errors",
                    "rx_frame_err",
                    "rx_over_err",
                    "rx_crc_err",
                    "collisions",
                ]
            } else {
                let queue = one.u32(4)?;
                say!(self, ", queue_id {queue}");
                &["tx_bytes", "tx_packets", "tx_errors"]
            };
            for (i, label) in labels.iter().enumerate() {
                let value = one.u64(8 + 8 * i)?;
                say!(self, ", {label} {value}");
            }
        }
        Ok(())
    }
    fn openflow_table_stats(&mut self, p: Part<'_>) -> Done {
        let (table, name) = (p.u8(0)?, p.get(4, 32)?);
        self.o.s("\n\t table_id ");
        self.openflow_table(table);
        self.o.s(", name '");
        self.word(name);
        self.o.c(b'\'');
        let wild = p.u32(36)?;
        self.o.s("\n\t  wildcards ");
        self.openflow_bits(wild, 8, WILDCARDS, ALL_WILDCARDS);
        let (most, active) = (p.u32(40)?, p.u32(44)?);
        say!(self, "\n\t  max_entries {most}, active_count {active}");
        let (lookups, matches) = (p.u64(48)?, p.u64(56)?);
        say!(self, ", lookup_count {lookups}, matched_count {matches}");
        Ok(())
    }
    fn openflow_flow_stats(&mut self, mut p: Part<'_>) -> Done {
        while p.len > 0 {
            if p.len < 88 {
                say!(self, "\n\t  [remaining length {} < 88]", p.len);
                return self.invalid_in(p);
            }
            let size = p.size(0)?;
            say!(self, "\n\t length {size}");
            if size < 88 {
                say!(self, " [entry_len {size} < 88]");
                return self.invalid_in(p);
            }
            if size > p.len {
                say!(self, " [entry_len {size} > {}]", p.len);
                return self.invalid_in(p);
            }
            let one = p.limit(size);
            p = p.skip(size);
            let table = one.u8(2)?;
            self.o.s(", table_id ");
            self.openflow_table(table);
            self.openflow_match("\n\t  match ", one.slice(4, 40))?;
            let (seconds, rest) = (one.u32(44)?, one.u32(48)?);
            say!(self, "\n\t  duration_sec {seconds}, duration_nsec {rest}");
            self.openflow_times(&[
                (", priority ", one.u16(52)?),
                (", idle_timeout ", one.u16(54)?),
                (", hard_timeout ", one.u16(56)?),
            ]);
            let (cookie, packets, bytes) = (one.u64(64)?, one.u64(72)?, one.u64(80)?);
            say!(
                self,
                ", cookie 0x{cookie:016x}, packet_count {packets}, byte_count {bytes}"
            );
            self.openflow_actions("\n\t  action ", one.skip(88))?;
        }
        Ok(())
    }

    fn openflow_queues(&mut self, p: Part<'_>) -> Done {
        let port = p.u16(0)?;
        self.o.s("\n\t port ");
        self.openflow_port(port);
        let mut p = p.skip(8);
        while p.len > 0 {
            if p.len < 8 {
                say!(self, "\n\t  [remaining length {} < 8]", p.len);
                return self.invalid_in(p);
            }
            let (queue, size) = (p.u32(0)?, p.size(4)?);
            say!(self, "\n\t  queue_id {queue}, len {size}");
            if size < 8 {
                say!(self, " [prop. desc. length {size} < 8]");
                return self.invalid_in(p);
            }
            if size > p.len {
                say!(self, " [prop. desc. length {size} > {}]", p.len);
                return self.invalid_in(p);
            }
            if self.opt.verbose > 1 {
                self.openflow_properties(p.limit(size).skip(8))?;
            }
            p = p.skip(size);
        }
        Ok(())
    }
    /// What a queue promises.
    fn openflow_properties(&mut self, mut p: Part<'_>) -> Done {
        while p.len > 0 {
            if p.len < 8 {
                say!(self, "\n\t   [remaining length {} < 8]", p.len);
                return self.invalid_in(p);
            }
            let (kind, size) = (p.u16(0)?, p.size(2)?);
            self.o.s("\n\t   property ");
            self.openflow_name(&[(0, "NONE"), (1, "MIN_RATE")], kind.into(), 4, "invalid");
            say!(self, ", len {size}");
            if size < 8 {
                say!(self, " [property length {size} < 8]");
                return self.invalid_in(p);
            }
            if size > p.len {
                say!(self, " [property length {size} > {}]", p.len);
                return self.invalid_in(p);
            }
            if kind == 1 {
                if size == 16 {
                    // In tenths of a percent.
                    let rate = p.u16(8)?;
                    match rate {
                        0..=1000 => say!(self, ", rate {}.{}%", rate / 10, rate % 10),
                        _ => self.o.s(", rate disabled"),
                    }
                } else {
                    self.o.s(" (bogus)");
                }
            }
            p = p.skip(size);
        }
        Ok(())
    }

    // Version 1.3.

    fn openflow_13(&mut self, kind: u8, p: Part<'_>) -> Done {
        let (least, exact) = match kind {
            1 => (4, false),
            4 => (8, false),
            5 | 7 | 20 | 21 | 26 => (0, true),
            6 | 27 | 28 => (24, true),
            8 | 9 => (4, true),
            12 => (72, true),
            16 => (32, true),
            17 | 22 => (8, true),
            24 | 25 => (16, true),
            _ => (0, false),
        };
        if p.len < least || exact && p.len > least {
            return self.invalid_in(p);
        }
        if self.opt.verbose == 0 {
            return p.need(p.len);
        }
        match kind {
            0 => self.openflow_hello(p),
            1 => self.openflow_error(ERRORS_13, p),
            2 | 3 => self.openflow_data(p),
            4 => {
                let (vendor, kind) = (p.u32(0)?, p.u32(4)?);
                self.o.s("\n\t experimenter ");
                self.openflow_vendor(vendor);
                say!(self, ", exp_type 0x{kind:08x}");
                self.openflow_data(p.skip(8))
            }
            6 => {
                let (path, buffers) = (p.u64(0)?, p.u32(8)?);
                let (tables, auxiliary) = (p.u8(12)?, p.u8(13)?);
                say!(self, "\n\t dpid 0x{path:016x}, n_buffers {buffers}");
                say!(self, ", n_tables {tables}, auxiliary_id {auxiliary}");
                let capabilities = p.u32(16)?;
                self.o.s("\n\t capabilities ");
                self.openflow_flags(capabilities, CAPABILITIES_13);
                Ok(())
            }
            8 | 9 => {
                let (flags, most) = (p.u16(0)?, p.u16(2)?);
                self.o.s("\n\t flags ");
                self.openflow_name(FRAGMENTS, flags.into(), 4, "invalid");
                self.o.s(", miss_send_len ");
                match most {
                    0xffe5 => self.o.s("MAX"),
                    0xffff => self.o.s("NO_BUFFER"),
                    _ => self.o.dec(most),
                }
                Ok(())
            }
            12 => {
                let reason = p.u8(0)?;
                self.o.s("\n\t reason ");
                self.openflow_name(PORT_REASONS, reason.into(), 2, "invalid");
                self.openflow_wide_phy(p.skip(8))
            }
            16 => {
                let (port, address) = (p.u32(0)?, p.get(8, 6)?);
                self.o.s("\n\t port_no ");
                self.openflow_wide_port(port);
                self.o.s(", hw_addr ");
                self.mac(address);
                self.openflow_port_mod(p.skip(16), CONFIG_13, FEATURES_13)
            }
            17 => {
                let (table, config) = (p.u8(0)?, p.u32(4)?);
                self.o.s("\n\t table_id ");
                match table {
                    0xfe => self.o.s("MAX"),
                    _ => self.openflow_table(table),
                }
                say!(self, ", config 0x{config:08x}");
                Ok(())
            }
            22 => {
                let port = p.u32(0)?;
                self.o.s("\n\t port ");
                self.openflow_wide_port(port);
                Ok(())
            }
            24 | 25 => {
                let (role, generation) = (p.u32(0)?, p.u64(8)?);
                self.o.s("\n\t role ");
                self.openflow_name(ROLES, role, 8, "invalid");
                say!(self, ", generation_id 0x{generation:016x}");
                Ok(())
            }
            27 | 28 => {
                for (i, (label, names)) in [
                    ("packet_in", IN_MASK),
                    ("port_status", PORT_MASK),
                    ("flow_removed", REMOVED_MASK),
                ]
                .into_iter()
                .enumerate()
                {
                    // For a controller that is a master or an equal, and for a slave.
                    for (k, role) in ["EM", "S"].into_iter().enumerate() {
                        let mask = p.u32(8 * i + 4 * k)?;
                        say!(self, "\n\t {label}_mask[{role}] ");
                        self.openflow_flags(mask, names);
                    }
                }
                Ok(())
            }
            // The others have parts that only their names tell here.
            _ => p.need(p.len),
        }
    }
    /// The elements of a greeting, of which the versions are the one that is defined.
    fn openflow_hello(&mut self, mut p: Part<'_>) -> Done {
        while p.len > 0 {
            self.o.s("\n\t ");
            if p.len < 4 {
                say!(self, "[remaining length {} < 4]", p.len);
                return self.invalid_in(p);
            }
            let (kind, size) = (p.u16(0)?, p.size(2)?);
            self.o.s("type ");
            self.openflow_name(&[(1, "VERSIONBITMAP")], kind.into(), 4, "unknown");
            say!(self, ", length {size}");
            if size < 4 {
                say!(self, " [bitmap length {size} < 4]");
                return self.invalid_in(p);
            }
            if size > p.len {
                say!(self, " [bitmap length {size} > {}]", p.len);
                return self.invalid_in(p);
            }
            if kind == 1 {
                if size >= 8 && size % 4 == 0 {
                    let versions = p.u32(4)?;
                    self.o.s(", bitmap ");
                    self.openflow_flags(versions, VERSION_BITS);
                    // Versions from 32 on, of which there are none so far.
                    for word in 2..size / 4 {
                        let more = p.u32(4 * word)?;
                        say!(self, " 0x{more:08x}");
                    }
                } else {
                    self.o.s(" (bogus)");
                }
            }
            // Zeros fill an element up to eight bytes.
            p = p.skip(size.next_multiple_of(8));
        }
        Ok(())
    }
    /// A port, as version 1.3 describes it.
    fn openflow_wide_phy(&mut self, p: Part<'_>) -> Done {
        let (port, address, name) = (p.u32(0)?, p.get(8, 6)?, p.get(16, 16)?);
        self.o.s("\n\t  port_no ");
        self.openflow_wide_port(port);
        self.openflow_phy_name(address, name);
        if self.opt.verbose < 2 {
            return Ok(());
        }
        let (config, state) = (p.u32(32)?, p.u32(36)?);
        self.o.s("\n\t   config ");
        self.openflow_flags(config, CONFIG_13);
        self.o.s("\n\t   state ");
        self.openflow_flags(state, STATE_13);
        self.openflow_phy_features(p.skip(40), FEATURES_13)?;
        let (now, most) = (p.u32(56)?, p.u32(60)?);
        say!(self, "\n\t   curr_speed {now}kbps");
        say!(self, "\n\t   max_speed {most}kbps");
        Ok(())
    }
}
