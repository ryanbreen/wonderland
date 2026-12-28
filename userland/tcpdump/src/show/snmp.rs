//! Network management messages (RFC 1157, 3416, and 3412), which are written in BER.
use super::*;
use std::fmt;

/// A value: its class, form, and number in one byte, and its bytes.
struct Item<'a> {
    first: u8,
    d: &'a [u8],
}
const INTEGER: u8 = 2;
const STRING: u8 = 4;
const OBJECT: u8 = 6;
const SEQUENCE: u8 = 0x30;

const REQUESTS: [&str; 9] = [
    "GetRequest",
    "GetNextRequest",
    "GetResponse",
    "SetRequest",
    "Trap",
    "GetBulk",
    "Inform",
    "V2Trap",
    "Report",
];
const ERRORS: [&str; 19] = [
    "",
    "tooBig",
    "noSuchName",
    "badValue",
    "readOnly",
    "genErr",
    "noAccess",
    "wrongType",
    "wrongLength",
    "wrongEncoding",
    "wrongValue",
    "noCreation",
    "inconsistentValue",
    "resourceUnavailable",
    "commitFailed",
    "undoFailed",
    "authorizationError",
    "notWritable",
    "inconsistentName",
];
const TRAPS: [&str; 7] = [
    "coldStart",
    "warmStart",
    "linkDown",
    "linkUp",
    "authenticationFailure",
    "egpNeighborLoss",
    "enterpriseSpecific",
];
/// The names of the values that ASN.1 and this protocol have.
const UNIVERSAL: [&str; 25] = [
    "U-0-?",
    "Boolean",
    "Integer",
    "Bitstring",
    "String",
    "Null",
    "OID",
    "OD",
    "External",
    "Real",
    "Enum",
    "Embedded PDV",
    "U-12-?",
    "U-13-?",
    "U-14-?",
    "U-15-?",
    "Sequence",
    "Set",
    "NumericString",
    "PrintableString",
    "TeletexString",
    "VideotexString",
    "IA5String",
    "UTCTIME",
    "GeneralTime",
];
const APPLICATION: [&str; 7] = [
    "IpAddress",
    "Counter",
    "Gauge",
    "TimeTicks",
    "Opaque",
    "C64",
    "Uinteger32",
];

/// What stops the rest: text that says why was put down already.
struct Stop;
type Read<T = ()> = Result<T, Stop>;

impl Show {
    pub(super) fn snmp(&mut self, p: Part<'_>) -> Done {
        self.proto = "snmp";
        self.o.c(b' ');
        let _ = self.snmp_message(p.d);
        Ok(())
    }
    fn stop<T>(&mut self, why: fmt::Arguments<'_>) -> Read<T> {
        self.o.fmt(why);
        Err(Stop)
    }

    /// The next value, and the bytes behind it.
    fn item<'a>(&mut self, d: &'a [u8]) -> Read<(Item<'a>, &'a [u8])> {
        let Some(&first) = d.first() else {
            return self.stop(format_args!("[nothing to parse]"));
        };
        if first & 31 == 31 {
            // Numbers above 30 have more bytes. Nothing in this protocol uses one.
            return self.stop(format_args!("[Xtagfield?]"));
        }
        let header = d.get(1).and_then(|&length| {
            if length < 128 {
                return Some((usize::from(length), 2));
            }
            let n = usize::from(length & 127);
            let bytes = d.get(2..2 + n)?;
            Some((
                bytes.iter().fold(0usize, |sum, &b| {
                    sum.saturating_mul(256).saturating_add(b.into())
                }),
                2 + n,
            ))
        });
        let Some((length, at)) = header else {
            self.cut();
            return Err(Stop);
        };
        let rest = &d[at..];
        if length > rest.len() {
            return self.stop(format_args!("[len{}<asnlen{length}]", rest.len()));
        }
        Ok((
            Item {
                first,
                d: &rest[..length],
            },
            &rest[length..],
        ))
    }
    /// A value that must be of one kind.
    fn expect<'a>(&mut self, d: &'a [u8], first: u8, name: &str) -> Read<(&'a [u8], &'a [u8])> {
        let (item, rest) = self.item(d)?;
        if item.first != first {
            self.o.s("[");
            self.o.s(name);
            self.item_shown(&item);
            self.o.s("]");
            return Err(Stop);
        }
        Ok((item.d, rest))
    }
    fn number<'a>(&mut self, d: &'a [u8], name: &str) -> Read<(i64, &'a [u8])> {
        let (bytes, rest) = self.expect(d, INTEGER, name)?;
        Ok((signed(bytes), rest))
    }

    fn snmp_message(&mut self, d: &[u8]) -> Read {
        let told = self.opt.verbose > 0;
        let (d, extra) = self.expect(d, SEQUENCE, "!init SEQ: ")?;
        if !extra.is_empty() {
            say!(self, "[{} extra after iSEQ]", extra.len());
        }
        let (version, d) = self.number(d, "version!=INT: ")?;
        let name = match version {
            0 => "v1",
            1 => "v2c",
            3 => "v3",
            _ => {
                say!(self, "SNMP [version = {version}]");
                return Ok(());
            }
        };
        if told {
            say!(self, "{{ SNMP{name} ");
        }
        if version == 3 {
            self.snmp3(d)?;
        } else {
            let (community, d) = self.expect(d, STRING, "comm!=STR: ")?;
            if community != b"public" {
                self.o.s("C=");
                self.octets(community);
                self.o.c(b' ');
            }
            self.request(version, d)?;
        }
        if told {
            self.o.s("} ");
        }
        Ok(())
    }
    fn snmp3(&mut self, d: &[u8]) -> Read {
        let told = self.opt.verbose > 0;
        let (head, d) = self.expect(d, SEQUENCE, "message!=SEQ: ")?;
        let (_, head) = self.number(head, "msgID!=INT: ")?;
        let (_, head) = self.number(head, "msgMaxSize!=INT: ")?;
        let (flags, head) = self.expect(head, STRING, "msgFlags!=INT: ")?;
        let flags = flags.first().copied().unwrap_or(0);
        if told {
            self.o.s("{ ");
        }
        self.o.s("F=");
        for (bit, letter) in [(1, b'a'), (2, b'p'), (4, b'r')] {
            if flags & bit != 0 {
                self.o.c(letter);
            }
        }
        self.o.c(b' ');
        let (model, _) = self.number(head, "msgSecurityModel!=INT: ")?;
        if model != 3 {
            return self.stop(format_args!("[security model {model}]"));
        }
        if told {
            self.o.s("} ");
        }
        let (user, d) = self.expect(d, STRING, "msgSecurityParameters!=STR: ")?;
        if told {
            self.o.s("{ USM ");
        }
        let (user, _) = self.expect(user, SEQUENCE, "!usm SEQ: ")?;
        let (_, user) = self.expect(user, STRING, "msgEngineID!=STR: ")?;
        let (boots, user) = self.number(user, "msgEngineBoots!=INT: ")?;
        let (time, user) = self.number(user, "msgEngineTime!=INT: ")?;
        if told {
            say!(self, "B={boots} T={time} ");
        }
        let (name, _) = self.expect(user, STRING, "msgUserName!=STR: ")?;
        if !name.is_empty() {
            self.o.s("U=");
            self.octets(name);
            self.o.c(b' ');
        }
        if told {
            self.o.s("} ");
        }
        if flags & 2 != 0 {
            return self.stop(format_args!("[!scoped PDU SEQ: encrypted]"));
        }
        if told {
            self.o.s("{ ScopedPDU ");
        }
        let (scoped, _) = self.expect(d, SEQUENCE, "!scoped PDU SEQ: ")?;
        let (engine, scoped) = self.expect(scoped, STRING, "contextEngineID!=STR: ")?;
        if !engine.is_empty() {
            self.o.s("E=");
            self.underlined(engine);
            self.o.c(b' ');
        }
        let (context, scoped) = self.expect(scoped, STRING, "contextName!=STR: ")?;
        if !context.is_empty() {
            self.o.s("C=");
            self.octets(context);
            self.o.c(b' ');
        }
        self.request(3, scoped)?;
        if told {
            self.o.s("} ");
        }
        Ok(())
    }

    fn request(&mut self, version: i64, d: &[u8]) -> Read {
        let told = self.opt.verbose > 0;
        let (item, rest) = self.item(d)?;
        if !rest.is_empty() {
            say!(self, "[{} extra after PDU]", rest.len());
        }
        if told {
            self.o.s("{ ");
        }
        let kind = usize::from(item.first & 31);
        // The later requests are not of the first version.
        let known = item.first & 0xe0 == 0xa0 && (version != 0 || kind < 5);
        let Some(name) = REQUESTS.get(kind).filter(|_| known) else {
            self.item_shown(&item);
            return Err(Stop);
        };
        say!(self, "{name}({}) ", item.d.len());
        if kind == 4 {
            self.trap(item.d)?;
        } else {
            let (id, d) = self.number(item.d, "reqId!=INT: ")?;
            if told {
                say!(self, "R={id} ");
            }
            let (first, d) = self.number(d, "errorStatus!=INT: ")?;
            let (second, d) = self.number(d, "errorIndex!=INT: ")?;
            if kind == 5 {
                say!(self, " N={first} M={second}");
            } else if first != 0 {
                match usize::try_from(first).ok().and_then(|n| ERRORS.get(n)) {
                    Some(name) => say!(self, " {name}"),
                    None => say!(self, " err={first}"),
                }
                say!(self, "@{second}");
            } else if second != 0 {
                say!(self, " [errorIndex={second}]");
            }
            self.bindings(kind, d)?;
        }
        if told {
            self.o.s(" } ");
        }
        Ok(())
    }
    fn trap(&mut self, d: &[u8]) -> Read {
        let (enterprise, d) = self.expect(d, OBJECT, "enterprise!=OID: ")?;
        self.o.c(b' ');
        self.object(enterprise);
        let (agent, d) = self.expect(d, 0x40, "agent-addr!=INETADDR: ")?;
        self.o.c(b' ');
        self.internet(agent);
        let (kind, d) = self.number(d, "generic-Trap!=INT: ")?;
        match usize::try_from(kind).ok().and_then(|n| TRAPS.get(n)) {
            Some(name) => say!(self, " {name}"),
            None => say!(self, " generic-trap={kind}"),
        }
        let (own, d) = self.number(d, "specific-Trap!=INT: ")?;
        if kind == 6 {
            say!(self, " s={own}");
        }
        let (time, d) = self.expect(d, 0x43, "timestamp!=TIMETICKS: ")?;
        say!(self, " {}", unsigned(time));
        if d.is_empty() {
            Ok(())
        } else {
            self.bindings(4, d)
        }
    }
    /// Pairs of an object and its value.
    fn bindings(&mut self, kind: usize, d: &[u8]) -> Read {
        let (mut list, rest) = self.expect(d, SEQUENCE, "varBindList!=SEQ: ")?;
        if !rest.is_empty() {
            say!(self, "[{} extra after SEQ of varBind]", rest.len());
        }
        while !list.is_empty() {
            let (pair, more) = self.expect(list, SEQUENCE, "varBind!=SEQ: ")?;
            list = more;
            let (object, value) = self.expect(pair, OBJECT, "objName!=OID: ")?;
            self.o.c(b' ');
            self.object(object);
            let (value, _) = self.item(value)?;
            // A question has no value, and says so with a null.
            if matches!(kind, 0 | 1 | 5) {
                if value.first != 5 {
                    self.o.s("[objVal!=NULL]");
                }
                continue;
            }
            self.o.c(b'=');
            self.item_shown(&value);
        }
        Ok(())
    }

    fn item_shown(&mut self, item: &Item<'_>) {
        let form = item.first & 0x20 != 0;
        let number = usize::from(item.first & 31);
        match item.first {
            INTEGER => return say!(self, "{}", signed(item.d)),
            STRING => return self.octets(item.d),
            5 => return,
            OBJECT => return self.object(item.d),
            0x40 => return self.internet(item.d),
            0x41..=0x43 | 0x46 => return say!(self, "{}", unsigned(item.d)),
            0x80 => return self.o.s("[noSuchObject]"),
            0x81 => return self.o.s("[noSuchInstance]"),
            0x82 => return self.o.s("[endOfMibView]"),
            _ => {}
        }
        let letter = if form { 'C' } else { 'P' };
        let (class, names): (char, &[&str]) = match item.first >> 6 {
            0 => ('U', &UNIVERSAL),
            1 => ('A', &APPLICATION),
            2 if form => ('C', &REQUESTS),
            2 => ('C', &["noSuchObject", "noSuchInstance", "endOfMibView"]),
            _ => ('P', &[]),
        };
        match names.get(number) {
            Some(name) => {
                say!(self, "[{letter}/{class}/{name}]");
                self.underlined(item.d);
            }
            None => say!(self, "[id?{letter}/x/{number}]"),
        }
    }
    /// `_01_02`
    fn underlined(&mut self, d: &[u8]) {
        for &byte in d {
            self.o.c(b'_');
            self.o.hex2(byte);
        }
    }
    /// Text if all of it can be shown, or hex.
    fn octets(&mut self, d: &[u8]) {
        if d.iter()
            .all(|c| c.is_ascii_graphic() || c.is_ascii_whitespace())
        {
            self.o.c(b'"');
            self.o.text(d);
            self.o.c(b'"');
            return;
        }
        for (i, &byte) in d.iter().enumerate() {
            if i > 0 {
                self.o.c(b'_');
            }
            self.o.hex2(byte);
        }
    }
    fn internet(&mut self, d: &[u8]) {
        match <[u8; 4]>::try_from(d) {
            Ok(address) => self.o.ip4(address),
            Err(_) => say!(self, "[inetaddr len != 4: {}]", d.len()),
        }
    }
    /// The parts of an object's name, seven bits to a byte. Without -n the parts that have
    /// a name show it, and the four roots that everything hangs from are shortened.
    fn object(&mut self, d: &[u8]) {
        let mut parts = Vec::with_capacity(d.len() + 1);
        let mut number = 0u32;
        for &byte in d {
            number = number << 7 | u32::from(byte & 127);
            if byte & 128 != 0 {
                continue;
            }
            if parts.is_empty() {
                // The first two share a byte.
                let top = (number / 40).min(2);
                parts.push(top);
                number -= top * 40;
            }
            parts.push(number);
            number = 0;
        }
        if self.opt.numeric > 0 {
            for part in parts {
                say!(self, ".{part}");
            }
            return;
        }
        let (mut at, mark) = ROOTS
            .iter()
            .find(|(root, _)| parts.starts_with(root))
            .map_or((0, ""), |(root, mark)| (root.len(), *mark));
        self.o.s(mark);
        let mut dot = at == 0;
        while let Some(&part) = parts.get(at) {
            if dot {
                self.o.s(".");
            }
            dot = true;
            match name_of_part(&parts[..at], part) {
                Some(name) => self.o.s(name),
                None => say!(self, "{part}"),
            }
            at += 1;
        }
    }
}

fn name_of_part(parent: &[u32], part: u32) -> Option<&'static str> {
    let (_, children) = OBJECTS.iter().find(|(p, _)| *p == parent)?;
    let nth = usize::try_from(part.checked_sub(1)?).ok()?;
    children.split(' ').nth(nth).filter(|name| *name != "-")
}

fn signed(d: &[u8]) -> i64 {
    let start = if d.first().is_some_and(|b| b & 128 != 0) {
        -1
    } else {
        0
    };
    d.iter().fold(start, |n, &b| n << 8 | i64::from(b))
}
fn unsigned(d: &[u8]) -> u64 {
    d.iter().fold(0, |n, &b| n << 8 | u64::from(b))
}

/// The roots of most objects, and what stands for them.
const ROOTS: &[(&[u32], &str)] = &[
    (&[1, 3, 6, 1, 2, 1], ""),
    (&[1, 3, 6, 1, 4, 1], "E:"),
    (&[1, 3, 6, 1, 3], "X:"),
    (&[1, 3, 6, 1, 6, 3], "S:"),
];
/// The names of the parts of an object's name that RFC 1213 and its time gave: the
/// parent, and its children from the first one on, a dash for one without a name.
const OBJECTS: &[(&[u32], &str)] = &[
    (&[], "iso"),
    (&[1], "- - org"),
    (&[1, 3], "- - - - - dod"),
    (&[1, 3, 6], "internet"),
    (&[1, 3, 6, 1], "directory mgmt - private security snmpV2"),
    (
        &[1, 3, 6, 1, 2, 1],
        "system interfaces at ip icmp tcp udp egp - transmission snmp",
    ),
    (
        &[1, 3, 6, 1, 2, 1, 1],
        "sysDescr sysObjectID sysUpTime sysContact sysName sysLocation sysServices",
    ),
    (&[1, 3, 6, 1, 2, 1, 2], "ifNumber ifTable"),
    (&[1, 3, 6, 1, 2, 1, 2, 2], "ifEntry"),
    (
        &[1, 3, 6, 1, 2, 1, 2, 2, 1],
        "ifIndex ifDescr ifType ifMtu ifSpeed ifPhysAddress ifAdminStatus ifOperStatus \
        ifLastChange ifInOctets ifInUcastPkts ifInNUcastPkts ifInDiscards ifInErrors \
        ifInUnknownProtos ifOutOctets ifOutUcastPkts ifOutNUcastPkts ifOutDiscards \
        ifOutErrors ifOutQLen ifSpecific",
    ),
    (&[1, 3, 6, 1, 2, 1, 3], "atTable"),
    (&[1, 3, 6, 1, 2, 1, 3, 1], "atEntry"),
    (
        &[1, 3, 6, 1, 2, 1, 3, 1, 1],
        "atIfIndex atPhysAddress atNetAddress",
    ),
    (
        &[1, 3, 6, 1, 2, 1, 4],
        "ipForwarding ipDefaultTTL ipInReceives ipInHdrErrors ipInAddrErrors ipForwDatagrams \
        ipInUnknownProtos ipInDiscards ipInDelivers ipOutRequests ipOutDiscards ipOutNoRoutes \
        ipReasmTimeout ipReasmReqds ipReasmOKs ipReasmFails ipFragOKs ipFragFails \
        ipFragCreates ipAddrTable ipRoutingTable ipNetToMediaTable",
    ),
    (&[1, 3, 6, 1, 2, 1, 4, 20], "ipAddrEntry"),
    (
        &[1, 3, 6, 1, 2, 1, 4, 20, 1],
        "ipAdEntAddr ipAdEntIfIndex ipAdEntNetMask ipAdEntBcastAddr ipAdEntReasmMaxSize",
    ),
    (&[1, 3, 6, 1, 2, 1, 4, 21], "ipRouteEntry"),
    (
        &[1, 3, 6, 1, 2, 1, 4, 21, 1],
        "ipRouteDest ipRouteIfIndex ipRouteMetric1 ipRouteMetric2 ipRouteMetric3 \
        ipRouteMetric4 ipRouteNextHop ipRouteType ipRouteProto ipRouteAge ipRouteMask",
    ),
    (&[1, 3, 6, 1, 2, 1, 4, 22], "ipNetToMediaEntry"),
    (
        &[1, 3, 6, 1, 2, 1, 4, 22, 1],
        "ipNetToMediaIfIndex ipNetToMediaPhysAddress ipNetToMediaNetAddress ipNetToMediaType",
    ),
    (
        &[1, 3, 6, 1, 2, 1, 5],
        "icmpInMsgs icmpInErrors icmpInDestUnreachs icmpInTimeExcds icmpInParmProbs \
        icmpInSrcQuenches icmpInRedirects icmpInEchos icmpInEchoReps icmpInTimestamps \
        icmpInTimestampReps icmpInAddrMasks icmpInAddrMaskReps icmpOutMsgs icmpOutErrors \
        icmpOutDestUnreachs icmpOutTimeExcds icmpOutParmProbs icmpOutSrcQuenches \
        icmpOutRedirects icmpOutEchos icmpOutEchoReps icmpOutTimestamps icmpOutTimestampReps \
        icmpOutAddrMasks",
    ),
    (
        &[1, 3, 6, 1, 2, 1, 6],
        "tcpRtoAlgorithm tcpRtoMin tcpRtoMax tcpMaxConn tcpActiveOpens tcpPassiveOpens \
        tcpAttemptFails tcpEstabResets tcpCurrEstab tcpInSegs tcpOutSegs tcpRetransSegs \
        tcpConnTable tcpInErrs tcpOutRsts",
    ),
    (&[1, 3, 6, 1, 2, 1, 6, 13], "tcpConnEntry"),
    (
        &[1, 3, 6, 1, 2, 1, 6, 13, 1],
        "tcpConnState tcpConnLocalAddress tcpConnLocalPort tcpConnRemAddress tcpConnRemPort",
    ),
    (
        &[1, 3, 6, 1, 2, 1, 7],
        "udpInDatagrams udpNoPorts udpInErrors udpOutDatagrams udpTable",
    ),
    (&[1, 3, 6, 1, 2, 1, 7, 5], "udpEntry"),
    (&[1, 3, 6, 1, 2, 1, 7, 5, 1], "udpLocalAddress udpLocalPort"),
    (
        &[1, 3, 6, 1, 2, 1, 8],
        "egpInMsgs egpInErrors egpOutMsgs egpOutErrors egpNeighTable egpAs",
    ),
    (&[1, 3, 6, 1, 2, 1, 8, 5], "egpNeighEntry"),
    (
        &[1, 3, 6, 1, 2, 1, 8, 5, 1],
        "egpNeighState egpNeighAddr egpNeighAs egpNeighInMsgs egpNeighInErrs egpNeighOutMsgs \
        egpNeighOutErrs egpNeighInErrMsgs egpNeighOutErrMsgs egpNeighStateUps \
        egpNeighStateDowns egpNeighIntervalHello egpNeighIntervalPoll egpNeighMode \
        egpNeighEventTrigger",
    ),
    (
        &[1, 3, 6, 1, 2, 1, 11],
        "snmpInPkts snmpOutPkts snmpInBadVersions snmpInBadCommunityNames \
        snmpInBadCommunityUses snmpInASNParseErrs snmpInBadTypes snmpInTooBigs \
        snmpInNoSuchNames snmpInBadValues snmpInReadOnlys snmpInGenErrs snmpInTotalReqVars \
        snmpInTotalSetVars snmpInGetRequests snmpInGetNexts snmpInSetRequests \
        snmpInGetResponses snmpInTraps snmpOutTooBigs snmpOutNoSuchNames snmpOutBadValues \
        snmpOutReadOnlys snmpOutGenErrs snmpOutGetRequests - - - - snmpEnableAuthTraps",
    ),
    (
        &[1, 3, 6, 1, 4, 1],
        "proteon ibm cmu unix acc twg cayman nysernet cisco nsc hp epilogue utennessee bbn \
        xylogics unisys canstar wellfleet trw mit eon spartacus excelan spider nsfnet sytek \
        intergraph interlan vitalink ulana nswc santacruzoperation xyplex cray \
        bellnorthernresearch dec touch networkresearchcorp baylor nmfeccllnl sri sun 3com cmc \
        synoptics cheyenne prime mcnc chipcom opticaldatasystems gated cabletron apollo \
        desktalksystems ssds castlerock mips tgv silicongraphics ubc merit fibercom apple \
        gandalf dartmouth davidsystems reuter cornell tmac locus nasa retix boeing att \
        ungermannbass digitalanalysis hplanman netlabs icl auspex lannet ncd raycom \
        pirellifocom datability networkappltech link nyu rnd intercon learningtree \
        webstercomputer frontier nokia allenbradley cern sigma emergingtech snmpresearch \
        ohiostate ultra - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - \
        ccur",
    ),
];
