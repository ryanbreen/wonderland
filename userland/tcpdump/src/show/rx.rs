//! Rx, the remote procedure calls of AFS (the Rx protocol specification draft by Zeldovich), and what the services of a
//! cell are asked for. The numbers of the calls, and the order of their arguments, were seen from outside, in what a
//! packaged program says of packets that were made for it.
use super::{app::Calls, ip::Hosts, *};

/// Who waits for an answer: the number of the call, the service, and both ends. An answer has only these.
type Key = (u32, u16, u16, ip::Address, ip::Address);
/// What was asked is a service by its place in `SERVICES`, and the number of its call.
pub(super) type Known = Calls<Key, (u8, u32)>;

/// A call by its number, its name, what it asks with, and what it is answered with. See `rx_say` for the letters.
pub(super) struct Call(u32, &'static str, &'static str, &'static str);

const PACKETS: &[(u32, &str)] = &[
    (1, "data"),
    (2, "ack"),
    (3, "busy"),
    (4, "abort"),
    (5, "ackall"),
    (6, "challenge"),
    (7, "response"),
    (8, "debug"),
    (9, "params"),
    (10, "params"),
    (11, "params"),
    (12, "params"),
    (13, "version"),
];
const REASONS: &[(u32, &str)] = &[
    (1, "ack requested"),
    (2, "duplicate packet"),
    (3, "out of sequence"),
    (4, "exceeds window"),
    (5, "no buffer space"),
    (6, "ping"),
    (7, "ping response"),
    (8, "delay"),
    (9, "idle"),
];
/// The errors of a file server.
const ERRORS: &[(u32, &str)] = &[
    (101, "salvage volume"),
    (102, "no such vnode"),
    (103, "no such volume"),
    (104, "volume exist"),
    (105, "no service"),
    (106, "volume offline"),
    (107, "volume online"),
    (108, "diskfull"),
    (109, "diskquota exceeded"),
    (110, "volume busy"),
    (111, "volume moved"),
    (112, "AFS IO error"),
];
const RIGHTS: &[(u32, u8)] = &[
    (1, b'r'),
    (8, b'l'),
    (4, b'i'),
    (16, b'd'),
    (2, b'w'),
    (32, b'k'),
    (64, b'a'),
];

/// The services from port 7000 on.
const SERVICES: [(&str, &[Call]); 8] = [
    ("fs", FILES),
    ("cb", CALLBACKS),
    ("pt", PROTECTION),
    ("vldb", LOCATIONS),
    ("kauth", TICKETS),
    ("vol", VOLUMES),
    ("", &[]),
    ("bos", OVERSEER),
];
const FILES: &[Call] = &[
    Call(130, "fetch-data", " fid %f offset %u length %u", ""),
    Call(131, "fetch-acl", " fid %f", "%A"),
    Call(132, "fetch-status", " fid %f", ""),
    Call(
        133,
        "store-data",
        " fid %f%S offset %u length %u flen %u",
        "",
    ),
    Call(134, "store-acl", " fid %f%A", ""),
    Call(135, "store-status", " fid %f%S", ""),
    Call(136, "remove-file", " fid %f %s", ""),
    Call(137, "create-file", " fid %f %s%S", " new fid %f"),
    Call(138, "rename", " old fid %f %s new fid %f %s", ""),
    Call(139, "symlink", " fid %f %s link to %s", ""),
    Call(140, "link", " fid %f %s link to fid %f", ""),
    Call(141, "makedir", " fid %f %s%S", " new fid %f"),
    Call(142, "rmdir", " fid %f %s", ""),
    Call(143, "oldsetlock", " fid %f", ""),
    Call(144, "oldextlock", " fid %f", ""),
    Call(145, "oldrellock", " fid %f", ""),
    Call(146, "get-stats", "", ""),
    Call(147, "give-cbs", "", ""),
    Call(148, "get-vlinfo", " %s", ""),
    Call(149, "get-vlstats", " volid %u", ""),
    Call(150, "set-vlstats", " volid %u", ""),
    Call(151, "get-rootvl", "", " root volume %s"),
    Call(152, "check-token", "", ""),
    Call(153, "get-time", "", " %t"),
    Call(154, "nget-vlinfo", " volname %s", ""),
    Call(155, "bulk-stat", "%F", ""),
    Call(156, "setlock", " fid %f", ""),
    Call(157, "extlock", " fid %f", ""),
    Call(158, "rellock", " fid %f", ""),
    Call(159, "xstat-ver", "", ""),
    Call(160, "get-xstat", "", ""),
    Call(161, "dfs-lookup", "", ""),
    Call(162, "dfs-flushcps", "", ""),
    Call(163, "dfs-symlink", "", ""),
    Call(220, "residency", "", ""),
    Call(65536, "inline-bulk-status", "%F", ""),
    Call(65537, "fetch-data-64", " fid %f offset %q length %q", ""),
    Call(
        65538,
        "store-data-64",
        " fid %f%S offset %q length %q flen %q",
        "",
    ),
    Call(65539, "give-up-all-cbs", "", ""),
    Call(65540, "get-caps", "", ""),
    Call(65541, "cb-rx-conn-addr", " addr %u", ""),
];
const CALLBACKS: &[Call] = &[
    Call(204, "callback", "%F%C", ""),
    Call(205, "initcb", "", ""),
    Call(206, "probe", "", ""),
    Call(207, "getlock", "", ""),
    Call(208, "getce", "", ""),
    Call(209, "xstatver", "", ""),
    Call(210, "getxstat", "", ""),
    Call(211, "initcb2", "", ""),
    Call(212, "whoareyou", "", ""),
    Call(213, "initcb3", "", " %U"),
    Call(214, "probeuuid", " afsuuid %U", ""),
    Call(215, "getsrvprefs", "", ""),
    Call(216, "getcellservdb", "", ""),
    Call(217, "getlocalcell", "", ""),
    Call(218, "getcacheconf", "", ""),
    Call(65536, "getce64", "", ""),
    Call(65537, "getcellbynum", "", ""),
    Call(65538, "tellmeaboutyourself", "", ""),
];
const PROTECTION: &[Call] = &[
    Call(500, "new-user", " %s id %u oldid %u", ""),
    Call(501, "where-is-it", " id %d", ""),
    Call(502, "dump-entry", " pos %d", ""),
    Call(503, "add-to-group", " uid %d gid %d", ""),
    Call(504, "name-to-id", "%P", " ids:%I"),
    Call(505, "id-to-name", " ids:%I", "%P"),
    Call(506, "delete", " id %d", ""),
    Call(507, "remove-from-group", " uid %d gid %d", ""),
    Call(508, "get-cps", " id %d", "%I"),
    Call(509, "new-entry", " %s flag %d oid %d", ""),
    Call(510, "list-max", "", " maxuid %d maxgid %d"),
    Call(511, "set-max", " id %d gflag %d", ""),
    Call(512, "list-entry", " id %d", ""),
    Call(513, "change-entry", " id %d %s oldid %d newid %d", ""),
    Call(514, "list-elements", " id %d", "%I"),
    Call(515, "same-mbr-of", " uid %d gid %d", ""),
    Call(516, "set-fld-sentry", "", ""),
    Call(517, "list-owned", " id %d", "%I"),
    Call(518, "get-cps2", " id %d", "%I"),
    Call(519, "get-host-cps", " id %d", "%I"),
    Call(520, "update-entry", " id %d %s", ""),
    Call(521, "list-entries", "", ""),
    Call(530, "list-super-groups", " id %d", ""),
];
const LOCATIONS: &[Call] = &[
    Call(501, "create-entry", " %v", ""),
    Call(502, "delete-entry", " volid %d%T", ""),
    Call(503, "get-entry-by-id", " volid %d%T", "%E"),
    Call(504, "get-entry-by-name", " %s", "%E"),
    Call(505, "get-new-volume-id", " bump %d", " newvol %u"),
    Call(506, "replace-entry", " volid %d%T %v", ""),
    Call(507, "update-entry", " volid %d%T", ""),
    Call(508, "setlock", " volid %d%T", ""),
    Call(509, "releaselock", " volid %d%T", ""),
    Call(510, "list-entry", " index %d", " count %u nextindex %u%E"),
    Call(511, "list-attrib", "", ""),
    Call(512, "linked-list", "", ""),
    Call(513, "get-stats", "", ""),
    Call(514, "probe", "", ""),
    Call(515, "get-addrs", "", ""),
    Call(516, "change-addr", "", ""),
    Call(517, "create-entry-n", " %v", ""),
    Call(518, "get-entry-by-id-n", " volid %d%T", "%N"),
    Call(519, "get-entry-by-name-n", " %s", "%N"),
    Call(520, "replace-entry-n", " volid %d%T %v", ""),
    Call(521, "list-entry-n", " index %d", " count %u nextindex %u%N"),
    Call(522, "list-attrib-n", "", ""),
    Call(523, "linked-list-n", "", ""),
    Call(524, "update-entry-by-name", " %s", ""),
    Call(525, "create-entry-u", "", ""),
    Call(526, "get-entry-by-id-u", "", "%X"),
    Call(527, "get-entry-by-name-u", " %s", "%X"),
    Call(528, "replace-entry-u", "", ""),
    Call(529, "list-entry-u", "", " count %u nextindex %u%X"),
    Call(530, "list-attrib-u", "", ""),
    Call(531, "linked-list-u", "", ""),
    Call(532, "regaddr", "", ""),
    Call(533, "get-addrs-u", "", ""),
    Call(534, "list-attrib-n2", "", ""),
];
const TICKETS: &[Call] = &[
    Call(1, "auth-old", " principal %s %s", ""),
    Call(2, "change-pw", " principal %s %s", ""),
    Call(
        3,
        "get-ticket-old",
        " kvno %d domain %s%z principal %s %s",
        "",
    ),
    Call(4, "set-pw", " principal %s %s kvno %d", ""),
    Call(5, "set-fields", " principal %s %s", ""),
    Call(6, "create-user", " principal %s %s", ""),
    Call(7, "delete-user", " principal %s %s", ""),
    Call(8, "get-entry", " principal %s %s", ""),
    Call(9, "list-entry", "", ""),
    Call(10, "get-stats", "", ""),
    Call(11, "debug", "", ""),
    Call(12, "get-pw", " name %s", ""),
    Call(13, "get-random-key", "", ""),
    Call(14, "unlock", " principal %s %s", ""),
    Call(15, "lock-status", " principal %s %s", ""),
    Call(21, "authenticate", " principal %s %s", ""),
    Call(22, "authenticate-v2", " principal %s %s", ""),
    Call(23, "get-ticket", " kvno %d domain %s%z principal %s %s", ""),
];
const VOLUMES: &[Call] = &[
    Call(
        100,
        "create-volume",
        " partition %u name %s type %u parent %u",
        " volid %u trans %u",
    ),
    Call(101, "delete-volume", " trans %u", ""),
    Call(102, "restore", " totrans %u flags %u", ""),
    Call(
        103,
        "forward",
        " fromtrans %u fromdate %t server %V desttrans %d",
        "",
    ),
    Call(104, "end-trans", " trans %u", " %u"),
    Call(
        105,
        "clone",
        " trans %u purgevol %u newtype %u newname %s",
        " newvol %u",
    ),
    Call(106, "set-flags", " trans %u flags %u", ""),
    Call(107, "get-flags", " trans %u", " %u"),
    Call(
        108,
        "trans-create",
        " vol %u partition %u flags %u",
        " trans %u",
    ),
    Call(109, "dump", " fromtrans %u fromdate %t", ""),
    Call(
        110,
        "get-nth-volume",
        " index %u",
        " volume %u partition %u",
    ),
    Call(111, "set-forwarding", " tid %u newsite %u", ""),
    Call(112, "get-name", " tid %u", " %s"),
    Call(
        113,
        "get-status",
        " tid %u",
        " volid %u nextuniq %u type %u parentid %u clone %u backup %u restore %u maxquota %u minquota %u owner %u \
         create %t access %t update %t expire %t backup %t copy %t",
    ),
    Call(114, "sig-restore", " name %s type %u pid %u cloneid %u", ""),
    Call(115, "list-partitions", "", ""),
    Call(116, "list-volumes", " partition %u flags %u", "%L"),
    Call(
        117,
        "set-id-types",
        " tid %u name %s type %u pid %u clone %u backup %u",
        "",
    ),
    Call(118, "monitor", "", ""),
    Call(119, "partition-info", " name %s", ""),
    Call(120, "reclone", " tid %u", ""),
    Call(121, "list-one-volume", " partid %u volid %u", "%L"),
    Call(122, "nuke", " partid %u volid %u", ""),
    Call(123, "set-date", " tid %u date %t", ""),
    Call(124, "x-list-volumes", " partid %u volid %u", ""),
    Call(125, "x-list-one-volume", " partid %u volid %u", ""),
    Call(126, "set-info", " tid %u", ""),
    Call(127, "x-list-partitions", "", ""),
    Call(128, "forward-multiple", " fromtrans %u fromdate %t%W", ""),
    Call(65536, "convert-ro", " partid %u volid %u", ""),
    Call(65537, "get-size", "", ""),
    Call(65538, "dump-v2", " fromtrans %u fromdate %t flags %u", ""),
];
const OVERSEER: &[Call] = &[
    Call(80, "create-bnode", " type %s instance %s", ""),
    Call(81, "delete-bnode", " %s", ""),
    Call(82, "set-status", " %s status %d", ""),
    Call(83, "get-status", " %s", ""),
    Call(84, "enumerate-instance", " %d", ""),
    Call(85, "get-instance-info", " %s", ""),
    Call(86, "get-instance-parm", " %s num %d", ""),
    Call(87, "add-superuser", " %s", ""),
    Call(88, "delete-superuser", " %s", ""),
    Call(89, "list-superusers", " %d", ""),
    Call(90, "list-keys", " %d", ""),
    Call(91, "add-key", " %d", ""),
    Call(92, "delete-key", " %d", ""),
    Call(93, "set-cell-name", " %s", ""),
    Call(94, "get-cell-name", "", ""),
    Call(95, "get-cell-host", " %d", ""),
    Call(96, "add-cell-host", " %s", ""),
    Call(97, "delete-cell-host", " %s", ""),
    Call(98, "set-t-status", " %s status %d", ""),
    Call(99, "shutdown-all", "", ""),
    Call(100, "restart-all", "", ""),
    Call(101, "startup-all", "", ""),
    Call(102, "set-noauth-flag", "", ""),
    Call(103, "re-bozo", "", ""),
    Call(104, "restart", " %s", ""),
    Call(
        105,
        "start-bozo-install",
        " %s size %d flags %d date %d",
        "",
    ),
    Call(106, "uninstall", " %s", ""),
    Call(107, "get-dates", "", ""),
    Call(108, "exec", " %s", ""),
    Call(109, "prune", "", ""),
    Call(110, "set-restart-time", "", ""),
    Call(111, "get-restart-time", "", ""),
    Call(112, "start-bozo-log", " %s", ""),
    Call(113, "wait-all", "", ""),
    Call(114, "get-instance-strings", " %s", ""),
    Call(115, "get-restricted", "", ""),
    Call(116, "set-restricted", "", ""),
];
/// What the copies of a database say to each other, on the ports of the services that have one.
const UBIK: &[Call] = &[
    Call(
        VOTE,
        "vote-beacon",
        " syncsite %Y votestart %t dbversion %w tid %w",
        " vote no",
    ),
    Call(10001, "vote-debug-old", "", ""),
    Call(10002, "vote-sdebug-old", "", ""),
    Call(10003, "vote-getsyncsite", " site %u", ""),
    Call(10004, "vote-debug", "", ""),
    Call(10005, "vote-sdebug", "", ""),
    Call(10006, "vote-xdebug", "", ""),
    Call(10007, "vote-xsdebug", "", ""),
    Call(20000, "disk-begin", " tid %w", ""),
    Call(20001, "disk-commit", " tid %w", ""),
    Call(20002, "disk-lock", " tid %w file %d pos %d length %d", ""),
    Call(20003, "disk-write", " tid %w file %d pos %d", ""),
    Call(20004, "disk-getversion", "", " dbversion %w"),
    Call(20005, "disk-getfile", " file %d", ""),
    Call(
        20006,
        "disk-sendfile",
        " file %d length %d dbversion %w",
        "",
    ),
    Call(20007, "disk-abort", " tid %w", ""),
    Call(20008, "disk-releaselocks", " tid %w", ""),
    Call(20009, "disk-truncate", " tid %w file %d length %d", ""),
    Call(20010, "disk-probe", " tid %w", ""),
    Call(20011, "disk-writev", "", ""),
    Call(
        20012,
        "disk-interfaceaddr",
        " tid %w oldversion %w newversion %w",
        "",
    ),
    Call(20013, "disk-setversion", "", ""),
];
/// The vote that a server is asked for. An abort packet gives it, until the time that it has in place of an error.
const VOTE: u32 = 10000;

const CLIENT: u8 = 1;
const HEADER: usize = 28;

impl Show {
    pub(super) fn rx(&mut self, p: Part<'_>, h: &Hosts, from: u16, to: u16) -> Done {
        self.o.s(" ");
        self.proto = "rx";
        let done = self.rx_packet(p, h, from, to);
        if done.is_err() {
            self.cut();
        }
        say!(self, " ({})", p.len);
        Ok(())
    }

    fn rx_packet(&mut self, p: Part<'_>, h: &Hosts, from: u16, to: u16) -> Done {
        if p.len < HEADER || p.d.len() < HEADER {
            // The space in front is there already.
            self.o.0.pop();
            return Err(Cut);
        }
        let (call, sequence, kind) = (p.u32(8)?, p.u32(12)?, p.u8(20)?);
        let (flags, service) = (p.u8(21)?, p.u16(26)?);
        self.o.s("rx ");
        self.named(PACKETS, kind, "type %");
        if self.opt.verbose > 1 {
            say!(self, " cid {:08x} call# {call}", p.u32(4)?);
        }
        if self.opt.verbose > 0 {
            say!(self, " seq {sequence} ser {}", p.u32(16)?);
        }
        if self.opt.verbose > 2 {
            say!(self, " secindex {} serviceid {service}", p.u8(23)?);
        }
        if self.opt.verbose > 1 {
            let mut before = " <";
            for (bit, name) in [
                (CLIENT, "client-init"),
                (2, "req-ack"),
                (4, "last-pckt"),
                (8, "more-pckts"),
                (16, "free-pckt"),
                (32, if kind == 2 { "slow-start" } else { "jumbogram" }),
            ] {
                if flags & bit != 0 && (bit != 32 || kind < 3) {
                    self.o.s(before);
                    self.o.s(name);
                    self.o.c(b'>');
                    before = ",<";
                }
            }
        }
        let body = p.skip(HEADER);
        if kind == 2 {
            return self.rx_ack(body);
        }
        // What was asked for is in the first packet of a call, and the answer in the first one of the other direction.
        let first = kind == 1 && sequence == 1;
        if first && flags & CLIENT != 0 {
            let Some(place) = to.checked_sub(7000).map(usize::from) else {
                return Ok(());
            };
            if SERVICES
                .get(place)
                .is_none_or(|service| service.1.is_empty())
                || body.d.len() < 4
            {
                return Ok(());
            }
            let number = body.u32(0)?;
            let key = (call, service, from, h.from, h.to);
            self.rx_calls.put(key, (place as u8, number));
            let Some(asked) = self.rx_name(place, number, "call") else {
                return Ok(());
            };
            return self.rx_say(body.skip(4), asked.2);
        }
        if (first || kind == 4) && flags & CLIENT == 0 {
            let key = (call, service, to, h.to, h.from);
            let Some(&(place, number)) = self.rx_calls.known.get(&key) else {
                return Ok(());
            };
            let asked = self.rx_name(place.into(), number, "reply");
            if kind == 1 {
                return asked.map_or(Ok(()), |asked| self.rx_say(body, asked.3));
            }
            if number == VOTE {
                self.o.s(" vote");
                let until = body.u32(0)?;
                if until == 0 {
                    self.o.s(" no");
                } else {
                    self.o.s(" yes until ");
                    self.rx_date(until);
                }
                return Ok(());
            }
            let code = body.u32(0)?;
            match name_of(ERRORS, code) {
                Some(name) if place == 0 => say!(self, " error {name}"),
                None if place == 0 => say!(self, " error #{}", code as i32),
                _ => say!(self, " errcode {}", code as i32),
            }
        }
        Ok(())
    }
    /// Says what is asked for or answered, and makes the service the present protocol.
    fn rx_name(&mut self, place: usize, number: u32, what: &str) -> Option<&'static Call> {
        let (service, calls) = SERVICES[place];
        self.proto = service;
        say!(self, " {service}");
        let ubik = ["pt", "vldb", "kauth"].contains(&service);
        let shared = if ubik { UBIK } else { &[] };
        let found = |calls: &'static [Call]| calls.iter().find(|call| call.0 == number);
        if let Some(call) = found(shared) {
            say!(self, " ubik {what} {}", call.1);
            return Some(call);
        }
        let call = found(calls);
        match call {
            Some(call) => say!(self, " {what} {}", call.1),
            None => say!(self, " {what} op#{number}"),
        }
        call
    }

    fn rx_ack(&mut self, p: Part<'_>) -> Done {
        self.proto = "ack";
        p.need(18)?;
        if self.opt.verbose > 2 {
            say!(self, " bufspace {} maxskew {}", p.u16(0)?, p.u16(2)?);
        }
        let (first, serial, reason) = (p.u32(4)?, p.u32(12)?, p.u8(16)?);
        say!(self, " first {first} serial {serial} reason ");
        self.named(REASONS, reason, "#%");
        let count = usize::from(p.u8(17)?);
        let marks = p.get(18, count)?;
        for (label, mark) in [(" acked", 1), (" nacked", 0)] {
            let mut before = ' ';
            let mut at = 0;
            while at < count {
                let run = marks[at..].iter().take_while(|m| **m == mark).count();
                if run == 0 {
                    at += 1;
                    continue;
                }
                if before == ' ' {
                    self.o.s(label);
                }
                let start = first.wrapping_add(at as u32);
                say!(self, "{before}{start}");
                if run > 1 {
                    say!(self, "-{}", start.wrapping_add(run as u32 - 1));
                }
                before = ',';
                at += run;
            }
        }
        if self.opt.verbose > 1 {
            // Three bytes for nothing are between, and an old program leaves out what is behind them.
            for (i, label) in ["ifmtu", "maxmtu", "rwind", "maxpackets"]
                .iter()
                .enumerate()
            {
                let at = 21 + count + 4 * i;
                if p.len < at + 4 {
                    break;
                }
                let value = p.u32(at)?;
                say!(self, " {label} {value}");
            }
        }
        Ok(())
    }

    fn rx_date(&mut self, seconds: u32) {
        self.utc((seconds as i32).into(), b"%Y-%m-%d %H:%M:%S");
    }
    fn rx_quoted(&mut self, bytes: &[u8]) {
        self.o.c(b'"');
        self.o.text(bytes);
        self.o.c(b'"');
    }

    /// Arguments, each as a letter behind `%` in `form` says it, with the text around them.
    fn rx_say(&mut self, p: Part<'_>, form: &str) -> Done {
        let mut a = Arguments { p, at: 0 };
        let mut parts = form.split('%');
        let mut text = parts.next().unwrap_or_default();
        for part in parts {
            // The space in front of a value comes with the value.
            let shown = text.trim_end_matches(' ');
            self.o.s(shown);
            let gap = &text[shown.len()..];
            let (letter, rest) = part.split_at(1);
            self.rx_value(&mut a, letter.as_bytes()[0], gap)?;
            text = rest;
        }
        self.o.s(text);
        Ok(())
    }
    fn rx_value(&mut self, a: &mut Arguments<'_>, letter: u8, gap: &str) -> Done {
        match letter {
            b'u' => {
                let n = a.word()?;
                say!(self, "{gap}{n}");
            }
            b'd' => {
                let n = a.word()? as i32;
                say!(self, "{gap}{n}");
            }
            b'q' => {
                let n = u64::from(a.word()?) << 32 | u64::from(a.word()?);
                say!(self, "{gap}{n}");
            }
            b't' => {
                let n = a.word()?;
                self.o.s(gap);
                self.rx_date(n);
            }
            b'w' => {
                let (n, m) = (a.word()?, a.word()?);
                say!(self, "{gap}{n}.{m}");
            }
            b'Y' => {
                let yes = a.word()? != 0;
                self.o.s(gap);
                self.o.s(if yes { "yes" } else { "no" });
            }
            // A file: its volume, its vnode, and its generation.
            b'f' => {
                let (volume, node, unique) = (a.word()?, a.word()?, a.word()?);
                say!(self, "{gap}{volume}/{node}/{unique}");
            }
            b's' => {
                let text = a.bytes()?;
                self.o.s(gap);
                self.rx_quoted(text);
            }
            // A name of a fixed size, with a word for each letter.
            b'v' => {
                let name = a.letters(65)?;
                self.o.s(gap);
                self.rx_quoted(&name);
            }
            b'S' => self.rx_status(a)?,
            b'A' => {
                let text = a.bytes()?;
                self.rx_access(text);
            }
            b'F' => {
                let mut before = " ";
                for _ in 0..self.rx_count(a)? {
                    self.o.s(before);
                    self.o.s("fid");
                    self.rx_value(a, b'f', " ")?;
                    before = ", ";
                }
            }
            b'C' => {
                // How long the server tells of changes. Not every server says it.
                if a.p.len <= a.at {
                    return Ok(());
                }
                let count = a.word()?;
                for i in 0..count {
                    self.o.s(if i == 0 { "; ver" } else { " ver" });
                    self.rx_value(a, b'u', " ")?;
                    self.o.s(" expires");
                    self.rx_value(a, b't', " ")?;
                    // Its kind.
                    a.word()?;
                }
            }
            b'I' => {
                for _ in 0..self.rx_count(a)? {
                    self.rx_value(a, b'd', " ")?;
                }
            }
            b'P' => {
                for _ in 0..self.rx_count(a)? {
                    let name = a.letters(64)?;
                    self.o.c(b' ');
                    self.rx_quoted(&name);
                }
            }
            b'U' => {
                let id = a.unique()?;
                self.o.s(gap);
                self.o.s(&id);
            }
            // A ticket, which is nothing to show.
            b'z' => {
                a.bytes()?;
            }
            b'T' => {
                if let Some(kind) = Self::volume(a.word()?) {
                    say!(self, " type {kind}");
                }
            }
            b'V' => {
                let (n, m, k) = (a.word()?, a.word()?, a.word()?);
                say!(self, "{gap}{n}:{m}:{k}");
            }
            b'W' => {
                let mut before = " ";
                for _ in 0..self.rx_count(a)? {
                    self.o.s(before);
                    self.o.s("server");
                    self.rx_value(a, b'V', " ")?;
                    before = ", ";
                }
            }
            b'L' => {
                let mut before = " ";
                for _ in 0..self.rx_count(a)? {
                    let name = a.letters(32)?;
                    say!(self, "{before}name ");
                    self.rx_quoted(&name);
                    self.o.s(" volid");
                    self.rx_value(a, b'u', " ")?;
                    match a.word()? {
                        kind @ 0..=2 => {
                            say!(self, " type {}", Self::volume(kind).unwrap_or_default());
                        }
                        kind => say!(self, " type {kind}"),
                    }
                    // Its relatives, its dates, and its sizes.
                    a.pass(20);
                    before = ", ";
                }
            }
            b'E' | b'N' | b'X' => self.rx_location(a, letter)?,
            _ => {}
        }
        Ok(())
    }
    fn volume(kind: u32) -> Option<&'static str> {
        name_of(&[(0, "read-write"), (1, "read-only"), (2, "backup")], kind)
    }
    /// How many of something follow.
    fn rx_count(&mut self, a: &mut Arguments<'_>) -> Done<u32> {
        let count = a.word()?;
        if count == 0 {
            self.o.s(" <none!>");
        }
        Ok(count)
    }

    /// What a client sets of a file: a word says which of the next five it is.
    fn rx_status(&mut self, a: &mut Arguments<'_>) -> Done {
        let which = a.word()?;
        let mut values = [0; 5];
        for value in &mut values {
            *value = a.word()?;
        }
        if which == 0 {
            return Ok(());
        }
        self.o.s(" StoreStatus");
        for (i, value) in values.into_iter().enumerate() {
            if which & 1 << i == 0 {
                continue;
            }
            match i {
                0 => {
                    self.o.s(" date ");
                    self.rx_date(value);
                }
                3 => say!(self, " mode {:o}", value & 0o7777),
                _ => say!(
                    self,
                    " {} {value}",
                    ["", "owner", "group", "", "segsize"][i]
                ),
            }
        }
        if which & 0x400 != 0 {
            self.o.s(" fsync");
        }
        Ok(())
    }

    /// Who may do what: how many lines give rights, how many take them away, and then the lines.
    fn rx_access(&mut self, text: &[u8]) {
        let mut words = text
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty());
        let mut number =
            || -> Option<i32> { std::str::from_utf8(words.next()?).ok()?.parse().ok() };
        let (Some(given), Some(taken)) = (number(), number()) else {
            return;
        };
        for (count, sign) in [(given, '+'), (taken, '-')] {
            for _ in 0..count {
                let Some(name) = words.next() else { return };
                let rights = words.next().and_then(|w| std::str::from_utf8(w).ok());
                let Some(rights) = rights.and_then(|w| w.parse::<i32>().ok()) else {
                    return;
                };
                say!(self, " {sign}{{");
                self.o.text(name);
                self.o.c(b' ');
                for (bit, letter) in RIGHTS {
                    if rights as u32 & bit != 0 {
                        self.o.c(*letter);
                    }
                }
                self.o.c(b'}');
            }
        }
    }

    /// Where a volume is, in one of the three forms that it has had.
    fn rx_location(&mut self, a: &mut Arguments<'_>, form: u8) -> Done {
        let name = a.letters(65)?;
        self.o.c(b' ');
        self.rx_quoted(&name);
        if form == b'E' {
            // What kind it is, which the numbers below say as well.
            a.word()?;
        }
        self.o.s(" numservers");
        let count = a.word()?;
        say!(self, " {count} servers");
        let most = if form == b'E' { 8 } else { 13 };
        for i in 0..most {
            if form == b'X' {
                let id = a.unique()?;
                if i < count {
                    say!(self, " afsuuid {id}");
                }
                continue;
            }
            let address = a.word()?;
            if i < count {
                self.o.c(b' ');
                self.o.ip4(address.to_be_bytes());
            }
        }
        if form == b'X' {
            // How often each server has changed its addresses.
            a.pass(most as usize);
        }
        self.o.s(" partitions");
        for i in 0..most {
            let partition = a.word()?;
            if i < count {
                match partition {
                    0..=25 => say!(self, " {}", char::from(b'a' + partition as u8)),
                    _ => say!(self, " {partition}"),
                }
            }
        }
        a.pass(most as usize);
        for label in [" rwvol", " rovol", " backup"] {
            self.o.s(label);
            self.rx_value(a, b'u', " ")?;
        }
        Ok(())
    }
}

/// The arguments of a call, which are words of four bytes (RFC 4506).
struct Arguments<'a> {
    p: Part<'a>,
    at: usize,
}
impl<'a> Arguments<'a> {
    fn word(&mut self) -> Done<u32> {
        let word = self.p.u32(self.at)?;
        self.at += 4;
        Ok(word)
    }
    fn pass(&mut self, words: usize) {
        self.at += 4 * words;
    }
    fn bytes(&mut self) -> Done<&'a [u8]> {
        let size = self.word()? as usize;
        let bytes = self.p.get(self.at, size)?;
        self.at += size.next_multiple_of(4);
        Ok(bytes)
    }
    /// Text with a word for each letter, up to the first zero.
    fn letters(&mut self, words: usize) -> Done<Vec<u8>> {
        let field = self.p.get(self.at, 4 * words)?;
        self.pass(words);
        let letters = field.chunks(4).map(|word| word[3]);
        Ok(letters.take_while(|letter| *letter != 0).collect())
    }
    /// The number of a server or of a cache, in eleven words, each of which has a part of it.
    fn unique(&mut self) -> Done<String> {
        let mut text = format!("{:08x}", self.word()?);
        for _ in 0..2 {
            text += &format!("{:04x}", self.word()? & 0xffff);
        }
        for _ in 0..8 {
            text += &format!("{:02x}", self.word()? & 0xff);
        }
        Ok(text)
    }
}
