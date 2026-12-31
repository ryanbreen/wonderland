//! The settings of each kind of virtual link: ip-link(8), the words after a
//! link's kind, and the lines that -details prints. Attribute numbers are
//! those of the kernel's published if_link.h, if_bridge.h, and if_vlan.h.
use crate::args::*;
use crate::link::{hexadecimal, Link};
use crate::names::Set;
use crate::out::{Fields, Json, Row};
use crate::{extra, macsec, wrap, Ip};
use bu_netcfg::kernel::{word, Attrs, Request};
use bu_netcfg::{invalid, refuse, Result};
use std::net::IpAddr;

/// The attributes of one kind, as numbers and contents.
pub type Data = Vec<(u16, Vec<u8>)>;

/// What a setting holds, which says how it is read and shown.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    U8,
    U16,
    U32,
    U64,
    I32,
    /// One of these names, or its number, in 8 bits.
    Choice(&'static [&'static str]),
    /// The same in 32 bits.
    WideChoice(&'static [&'static str]),
    /// One of these names, but only its number can be given.
    State(&'static [&'static str]),
    /// off or on.
    Switch,
    /// This bit of the bridge's options, shown as 0 or 1.
    Bit(u32),
    /// A set of bits in 16 bits.
    Mask,
    /// The protocols that a mask of a bridge port forwards.
    Forwarded,
    /// A 16-bit number that is only shown, in hexadecimal.
    Port,
    /// Hundredths of a second.
    Timer,
    /// A bridge's priority and hardware address.
    Bridge,
    /// A hardware address.
    Mac,
    /// The protocol of a VLAN tag.
    Tag,
    /// The index of another link, or none.
    Device,
    /// A routing table.
    Table,
    /// IPv4 or IPv6 addresses.
    Hosts(u8),
    /// The state of the querier of a bridge.
    Querier,
    /// What 802.3ad negotiated.
    Aggregator,
    /// The state of an 802.3ad port, as a set of bits.
    Negotiated,
    /// A word without a value.
    Flush,
}
use Form::*;

struct Setting {
    word: &'static str,
    /// Its name in JSON. An empty one is left out.
    key: &'static str,
    attr: u16,
    form: Form,
    /// Whether it can be set.
    set: bool,
}
const fn set(word: &'static str, attr: u16, form: Form) -> Setting {
    Setting {
        word,
        key: word,
        attr,
        form,
        set: true,
    }
}
const fn show(word: &'static str, attr: u16, form: Form) -> Setting {
    Setting {
        set: false,
        ..set(word, attr, form)
    }
}
impl Setting {
    const fn key(self, key: &'static str) -> Self {
        Self { key, ..self }
    }
}

/// The options of a bridge that share one attribute, struct br_boolopt_multi.
const OPTIONS: u16 = 46;
const BRIDGE: &[Setting] = &[
    set("forward_delay", 1, U32),
    set("hello_time", 2, U32),
    set("max_age", 3, U32),
    set("ageing_time", 4, U32),
    set("stp_state", 5, U32),
    set("priority", 6, U16),
    set("vlan_filtering", 7, U8),
    set("vlan_protocol", 8, Tag),
    show("bridge_id", 11, Bridge),
    show("designated_root", 10, Bridge).key("root_id"),
    show("root_port", 12, U16),
    show("root_path_cost", 13, U32),
    show("topology_change", 14, U8),
    show("topology_change_detected", 15, U8),
    show("hello_timer", 16, Timer),
    show("tcn_timer", 17, Timer),
    show("topology_change_timer", 18, Timer),
    show("gc_timer", 19, Timer),
    show("fdb_n_learned", 48, U32),
    set("fdb_max_learned", 49, U32),
    set("vlan_default_pvid", 39, U16),
    set("vlan_stats_enabled", 41, U8),
    set("vlan_stats_per_port", 45, U8),
    set("group_fwd_mask", 9, Mask),
    set("group_address", 20, Mac).key("group_addr"),
    set("mcast_snooping", 23, U8),
    set("no_linklocal_learn", OPTIONS, Bit(1)),
    set("mcast_vlan_snooping", OPTIONS, Bit(2)),
    set("mst_enabled", OPTIONS, Bit(4)),
    set("mcast_router", 22, U8),
    set("mcast_query_use_ifaddr", 24, U8),
    set("mcast_querier", 25, U8),
    show("mcast_querier_state", 47, Querier),
    set("mcast_hash_elasticity", 26, U32),
    set("mcast_hash_max", 27, U32),
    set("mcast_last_member_count", 28, U32).key("mcast_last_member_cnt"),
    set("mcast_startup_query_count", 29, U32).key("mcast_startup_query_cnt"),
    set("mcast_last_member_interval", 30, U64).key("mcast_last_member_intvl"),
    set("mcast_membership_interval", 31, U64).key("mcast_membership_intvl"),
    set("mcast_querier_interval", 32, U64).key("mcast_querier_intvl"),
    set("mcast_query_interval", 33, U64).key("mcast_query_intvl"),
    set("mcast_query_response_interval", 34, U64).key("mcast_query_response_intvl"),
    set("mcast_startup_query_interval", 35, U64).key("mcast_startup_query_intvl"),
    set("mcast_stats_enabled", 42, U8),
    set("mcast_igmp_version", 43, U8),
    set("mcast_mld_version", 44, U8),
    set("nf_call_iptables", 36, U8),
    set("nf_call_ip6tables", 37, U8),
    set("nf_call_arptables", 38, U8),
    set("fdb_flush", 21, Flush),
];
const PORT_STATES: &[&str] = &[
    "disabled",
    "listening",
    "learning",
    "forwarding",
    "blocking",
];
const BRIDGE_PORT: &[Setting] = &[
    set("state", 1, State(PORT_STATES)),
    set("priority", 2, U16),
    set("cost", 3, U32),
    set("hairpin", 4, Switch),
    set("guard", 5, Switch),
    set("root_block", 6, Switch),
    set("fastleave", 7, Switch),
    set("learning", 8, Switch),
    set("flood", 9, Switch),
    show("port_id", 17, Port).key("id"),
    show("port_no", 18, Port).key("no"),
    show("designated_port", 15, U16),
    show("designated_cost", 16, U16),
    show("designated_bridge", 14, Bridge).key("bridge_id"),
    show("designated_root", 13, Bridge).key("root_id"),
    show("hold_timer", 23, Timer),
    show("message_age_timer", 21, Timer),
    show("forward_delay_timer", 22, Timer),
    show("topology_change_ack", 19, U8),
    show("config_pending", 20, U8),
    set("proxy_arp", 10, Switch),
    set("proxy_arp_wifi", 12, Switch),
    set("mcast_router", 25, U8).key("multicast_router"),
    // Another word for fastleave.
    set("mcast_fast_leave", 7, Switch).key(""),
    set("mcast_flood", 27, Switch),
    set("bcast_flood", 30, Switch),
    set("mcast_to_unicast", 28, Switch),
    set("neigh_suppress", 32, Switch),
    set("neigh_vlan_suppress", 43, Switch),
    set("group_fwd_mask", 31, Mask),
    show("group_fwd_mask_str", 31, Forwarded),
    set("vlan_tunnel", 29, Switch),
    set("isolated", 33, Switch),
    set("locked", 39, Switch),
    set("mab", 40, Switch),
    set("backup_port", 34, Device),
    set("backup_nhid", 44, U32),
    set("fdb_flush", 24, Flush),
];
const BOND_MODES: &[&str] = &[
    "balance-rr",
    "active-backup",
    "balance-xor",
    "broadcast",
    "802.3ad",
    "balance-tlb",
    "balance-alb",
];
const ARP_VALIDATE: u16 = 9;
const VALIDATE: &[&str] = &[
    "none",
    "active",
    "backup",
    "all",
    "filter",
    "filter_active",
    "filter_backup",
];
const HASHES: &[&str] = &[
    "layer2",
    "layer3+4",
    "layer2+3",
    "encap2+3",
    "encap3+4",
    "vlan+srcmac",
];
const BOND: &[Setting] = &[
    set("mode", 1, Choice(BOND_MODES)),
    set("active_slave", 2, Device),
    set("miimon", 3, U32),
    set("updelay", 4, U32),
    set("downdelay", 5, U32),
    set("peer_notify_delay", 28, U32),
    set("use_carrier", 6, U8),
    set("arp_interval", 7, U32),
    set("arp_missed_max", 30, U8),
    set("arp_ip_target", 8, Hosts(INET)),
    set("ns_ip6_target", 31, Hosts(INET6)),
    set("arp_validate", ARP_VALIDATE, WideChoice(VALIDATE)),
    set("arp_all_targets", 10, WideChoice(&["any", "all"])),
    set("primary", 11, Device),
    set(
        "primary_reselect",
        12,
        Choice(&["always", "better", "failure"]),
    ),
    set("fail_over_mac", 13, Choice(&["none", "active", "follow"])),
    set("xmit_hash_policy", 14, Choice(HASHES)),
    set("resend_igmp", 15, U32),
    set("num_grat_arp", 16, U8).key("num_peer_notif"),
    set("all_slaves_active", 17, U8),
    set("min_links", 18, U32),
    set("lp_interval", 19, U32),
    set("packets_per_slave", 20, U32),
    set("lacp_active", 29, Choice(&["off", "on"])).key("ad_lacp_active"),
    set("lacp_rate", 21, Choice(&["slow", "fast"])).key("ad_lacp_rate"),
    set("coupled_control", 32, Switch),
    set("ad_select", 22, Choice(&["stable", "bandwidth", "count"])),
    show("ad_info", 23, Aggregator),
    set("ad_actor_sys_prio", 24, U16),
    set("ad_user_port_key", 25, U16),
    set("ad_actor_system", 26, Mac),
    set("tlb_dynamic_lb", 27, U8),
];
const MII: &[&str] = &["UP", "GOING_DOWN", "DOWN", "GOING_BACK"];
const BOND_PORT: &[Setting] = &[
    show("state", 1, State(&["ACTIVE", "BACKUP"])),
    show("mii_status", 2, State(MII)),
    show("link_failure_count", 3, U32),
    show("perm_hwaddr", 4, Mac),
    set("queue_id", 5, U16),
    set("prio", 9, I32),
    show("ad_aggregator_id", 6, U16),
    show("ad_actor_oper_port_state", 7, Negotiated).key("ad_actor_oper_port_state_str"),
    show("ad_partner_oper_port_state", 8, Negotiated).key("ad_partner_oper_port_state_str"),
];
/// The bits of an 802.3ad port's state, LACP_STATE_* of if_bonding.h.
const NEGOTIATED: [&str; 8] = [
    "active",
    "short_timeout",
    "aggregating",
    "in_sync",
    "collecting",
    "distributing",
    "defaulted",
    "expired",
];
/// The most addresses that a bond watches, BOND_MAX_ARP_TARGETS.
const TARGETS: usize = 16;

/// A VLAN's flags: bit, name, and argument, in the order they are shown.
const VLAN_FLAGS: [(u32, &str, &str); 5] = [
    (1, "REORDER_HDR", "reorder_hdr"),
    (2, "GVRP", "gvrp"),
    (8, "MVRP", "mvrp"),
    (4, "LOOSE_BINDING", "loose_binding"),
    (16, "BRIDGE_BINDING", "bridge_binding"),
];
/// The maps between a VLAN's priorities and the kernel's.
const VLAN_MAPS: [(u16, &str, &str); 2] = [
    (4, "ingress-qos-map", "ingress_qos"),
    (3, "egress-qos-map", "egress_qos"),
];

const MACVLAN_MODES: [(u32, &str); 5] = [
    (1, "private"),
    (2, "vepa"),
    (4, "bridge"),
    (8, "passthru"),
    (16, "source"),
];
const PASSTHRU: u32 = 8;
const SOURCE: u32 = 16;
const MACVLAN_FLAGS: [(u16, &str); 2] = [(1, "nopromisc"), (2, "nodst")];
const IPVLAN_MODES: [&str; 3] = ["l2", "l3", "l3s"];
const IPVLAN_FLAGS: [(u16, &str); 3] = [(0, "bridge"), (1, "private"), (2, "vepa")];

const VRF: &[Setting] = &[set("table", 1, Table)];

/// What a tunnel does or does not do: the argument, the attribute, the
/// name in JSON, the word that -details adds, and when it does.
type Ability = (&'static str, u16, &'static str, &'static str, bool);
const VXLAN: [Ability; 13] = [
    ("external", 25, "external", "external", true),
    ("vnifilter", 30, "vnifilter", "vnifilter", true),
    ("learning", 7, "learning", "nolearning", false),
    ("proxy", 11, "proxy", "proxy", true),
    ("rsc", 12, "rsc", "rsc", true),
    ("l2miss", 13, "l2miss", "l2miss", true),
    ("l3miss", 14, "l3miss", "l3miss", true),
    ("udpcsum", 18, "udp_csum", "noudp_csum", false),
    (
        "udp6zerocsumtx",
        19,
        "udp_zero_csum6_tx",
        "udp_zero_csum6_tx",
        true,
    ),
    (
        "udp6zerocsumrx",
        20,
        "udp_zero_csum6_rx",
        "udp_zero_csum6_rx",
        true,
    ),
    ("remcsumtx", 21, "remcsum_tx", "remcsum_tx", true),
    ("remcsumrx", 22, "remcsum_rx", "remcsum_rx", true),
    ("localbypass", 31, "localbypass", "nolocalbypass", false),
];
/// The same for geneve, whose external has no value.
const GENEVE: [Ability; 5] = [
    ("external", 6, "external", "external", true),
    ("udpcsum", 8, "udp_csum", "udpcsum", true),
    (
        "udp6zerocsumtx",
        9,
        "udp_zero_csum6_tx",
        "udp6zerocsumtx",
        true,
    ),
    (
        "udp6zerocsumrx",
        10,
        "udp_zero_csum6_rx",
        "udp6zerocsumrx",
        true,
    ),
    (
        "innerprotoinherit",
        14,
        "inner_proto_inherit",
        "innerprotoinherit",
        true,
    ),
];
const DF: [&str; 3] = ["unset", "set", "inherit"];

/// Kinds with arguments that this ip does not know. The kernel can make most
/// of them without any.
const OTHERS: [&str; 9] = [
    "can",
    "dsa",
    "ipoib",
    "netdevsim",
    "pfcp",
    "rmnet",
    "team",
    "virt_wifi",
    "wwan",
];

/// The table of a kind whose settings all take one of the forms above.
fn table(kind: &[u8]) -> Option<&'static [Setting]> {
    match kind {
        b"bridge" => Some(BRIDGE),
        b"bridge_slave" => Some(BRIDGE_PORT),
        b"bond" => Some(BOND),
        b"bond_slave" => Some(BOND_PORT),
        b"vrf" => Some(VRF),
        _ => None,
    }
}

/// How to give the arguments of a kind.
pub fn help(kind: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(kind).ok()?;
    let mut text = format!("Arguments of a link of type {name}:");
    if let Some(table) = table(kind) {
        text.push('\n');
        for s in table.iter().filter(|s| s.set) {
            let value = match s.form {
                U8 | U16 | U32 | U64 | I32 | State(_) => " NUMBER".into(),
                Bit(_) => " {0 | 1}".into(),
                Choice(list) | WideChoice(list) => format!(" {{{}}}", list.join(" | ")),
                Switch => " {off | on}".into(),
                Mask => " MASK".into(),
                Mac => " LLADDR".into(),
                Tag => " {802.1Q | 802.1ad}".into(),
                Device => " IFACE".into(),
                Table => " TABLE".into(),
                Hosts(_) => " ADDRESS[,ADDRESS]...".into(),
                _ => String::new(),
            };
            text.push_str(&format!("  {}{value}\n", s.word));
            text.push_str(match s.word {
                "active_slave" => "  clear_active_slave\n",
                "backup_port" => "  nobackup_port\n",
                "num_grat_arp" => "  num_unsol_na NUMBER\n",
                _ => "",
            })
        }
        return Some(text);
    }
    text.push_str(match kind {
        b"amt" => {
            "
  mode {gateway | relay}
  local ADDRESS
  dev IFACE
  discovery ADDRESS
  relay_port PORT
  gateway_port PORT
  max_tunnels NUMBER
"
        }
        b"bareudp" => {
            "
  dstport PORT
  ethertype {ipv4 | ipv6 | mpls_uc | mpls_mc | NUMBER}
  srcportmin PORT
  [no]multiproto
"
        }
        b"gtp" => {
            "
  role {ggsn | sgsn}
  hsize NUMBER
  restart_count NUMBER
"
        }
        b"vlan" => {
            "
  id NUMBER
  protocol {802.1Q | 802.1ad}
  reorder_hdr {on | off}
  gvrp {on | off}
  mvrp {on | off}
  loose_binding {on | off}
  bridge_binding {on | off}
  ingress-qos-map FROM:TO...
  egress-qos-map FROM:TO...
"
        }
        b"vxlan" => {
            "
  {id NUMBER | external}
  remote ADDRESS
  group ADDRESS
  local ADDRESS
  dev IFACE
  dstport PORT
  srcport PORT PORT
  ttl {NUMBER | auto | inherit}
  tos {TOS | inherit}
  df {unset | set | inherit}
  flowlabel LABEL
  ageing {SECONDS | none}
  maxaddress {NUMBER | unlimited}
  reserved_bits BITS
  gbp
  gpe
  [no]learning, [no]proxy, [no]rsc, [no]l2miss, [no]l3miss, [no]udpcsum,
  [no]udp6zerocsumtx, [no]udp6zerocsumrx, [no]remcsumtx, [no]remcsumrx,
  [no]localbypass, [no]vnifilter
"
        }
        b"geneve" => {
            "
  {id NUMBER | external}
  remote ADDRESS
  dstport PORT
  ttl {NUMBER | auto | inherit}
  tos {TOS | inherit}
  df {unset | set | inherit}
  flowlabel LABEL
  innerprotoinherit
  [no]udpcsum, [no]udp6zerocsumtx, [no]udp6zerocsumrx
"
        }
        b"macvlan" | b"macvtap" => {
            "
  mode {private | vepa | bridge | passthru | source}
  flag {nopromisc | nodst | null}
  macaddr {add | del} LLADDR
  macaddr set [LLADDR]...
  macaddr flush
  bcqueuelen NUMBER
  bclim NUMBER
"
        }
        b"ipvlan" | b"ipvtap" => {
            "
  mode {l2 | l3 | l3s}
  {bridge | private | vepa}
"
        }
        b"veth" => "\n  peer [[name] NAME] [SETTING]...\n",
        b"macsec" => macsec::ARGUMENTS,
        _ => match wrap::help(kind) {
            Some(more) => {
                text.push_str(&more);
                return Some(text);
            }
            None => extra::help(kind)?,
        },
    });
    Some(text)
}
/// Refuse with a line about the arguments, and how to give them.
pub fn misused(kind: &[u8], line: &[&[u8]]) -> std::io::Error {
    let usage = help(kind).unwrap_or_default();
    refuse([&line.concat()[..], usage.as_bytes()].concat(), 1)
}
pub fn unknown_word(kind: &[u8], what: &str, key: &[u8]) -> std::io::Error {
    if key == b"help" {
        return misused(kind, &[]);
    }
    let line: [&[u8]; 6] = [kind, b": unknown ", what.as_bytes(), b" \"", key, b"\"?\n"];
    misused(kind, &line)
}

/// A number in base 0, as `number` reads it, of up to 64 bits.
pub fn wide(word: &[u8]) -> Option<u64> {
    let (digits, base) = match word {
        [b'0', b'x' | b'X', rest @ ..] => (rest, 16),
        [b'0', rest @ ..] if !rest.is_empty() => (rest, 8),
        _ => (word, 10),
    };
    let text = std::str::from_utf8(digits).ok()?;
    if text.starts_with('+') {
        return None;
    }
    u64::from_str_radix(text, base).ok()
}
fn signed(word: &[u8]) -> Option<i32> {
    match word.strip_prefix(b"-") {
        Some(rest) => i32::try_from(-i64::from(number(rest)?)).ok(),
        None => i32::try_from(number(word)?).ok(),
    }
}
fn short(word: &[u8]) -> Option<u16> {
    u16::try_from(number(word)?).ok()
}
pub fn tag(word: &[u8]) -> Option<u16> {
    match word.to_ascii_lowercase().as_slice() {
        b"802.1q" => Some(0x8100),
        b"802.1ad" => Some(0x88a8),
        _ => None,
    }
}
pub fn tag_name(n: u16, numeric: bool) -> String {
    match n {
        n if numeric => format!("[{n}]"),
        0x8100 => "802.1Q".into(),
        0x88a8 => "802.1ad".into(),
        other => format!("[{other}]"),
    }
}
/// Marks an attribute that holds others.
const NESTED: u16 = 0x8000;
/// Attributes in a row, for one that holds them.
pub fn pack(list: Data) -> Vec<u8> {
    let mut r = Request::new(0, 0, &[]);
    for (kind, value) in list {
        r.attr(kind, &value);
    }
    r.header().to_vec()
}

impl Setting {
    /// Why a value is refused.
    fn why(&self, port: bool) -> String {
        match self.word {
            word if port && !matches!(word, "mcast_router" | "group_fwd_mask") => {
                format!("{word} is invalid")
            }
            "num_grat_arp" => "invalid num_grat_arp|num_unsol_na".into(),
            word => format!("invalid {word}"),
        }
    }
    /// The contents of the attribute for the words that follow.
    fn read(&self, ip: &mut Ip, words: &mut Words, port: bool) -> Result<Vec<u8>> {
        let most = match self.form {
            Hosts(family) => return hosts(words, family),
            Flush => return Ok(vec![]),
            Device if port => return Ok(ip.master(words)?.to_ne_bytes().into()),
            Switch => return Ok(vec![words.off_on(self.word)?.into()]),
            Table => {
                let n = ip.numbered(Set::Table, words.value()?, "invalid table ID\n")?;
                return Ok(n.to_ne_bytes().into());
            }
            Bit(_) => 1,
            U8 | State(_) => u8::MAX.into(),
            U16 | Mask => u16::MAX.into(),
            U32 => u32::MAX.into(),
            _ => u64::MAX,
        };
        let word = words.value()?;
        let bad = || wrong(word, &self.why(port));
        let n = || wide(word).filter(|&n| n <= most).ok_or_else(bad);
        let choice = |list: &[&str]| {
            let named = list.iter().position(|n| n.as_bytes() == word);
            let numbered = || number(word).map(|n| n as usize).filter(|&n| n < list.len());
            named.or_else(numbered).ok_or_else(bad)
        };
        Ok(match self.form {
            U8 | State(_) => vec![n()? as u8],
            U16 | Mask => (n()? as u16).to_ne_bytes().into(),
            U32 => (n()? as u32).to_ne_bytes().into(),
            U64 => n()?.to_ne_bytes().into(),
            I32 => signed(word).ok_or_else(bad)?.to_ne_bytes().into(),
            Bit(bit) => {
                let value = if n()? == 0 { 0 } else { bit };
                [value.to_ne_bytes(), bit.to_ne_bytes()].concat()
            }
            Choice(list) => vec![choice(list)? as u8],
            WideChoice(list) => (choice(list)? as u32).to_ne_bytes().into(),
            Mac => hardware(word)?,
            Tag => {
                let n = tag(word).or_else(|| short(word)).ok_or_else(bad)?;
                n.to_be_bytes().into()
            }
            Device => ip.index(word)?.to_ne_bytes().into(),
            // The others can only be shown.
            _ => return Err(invalid()),
        })
    }
    /// Its text and its value in JSON.
    fn show(&self, ip: &mut Ip, value: &[u8]) -> Result<Option<(String, Json)>> {
        let n = little(value);
        let same = |text: String| Some((text.clone(), text.into()));
        Ok(match self.form {
            U32 if self.word == "backup_nhid" && n == 0 => None,
            U8 | U16 | U32 | U64 | Table => Some((n.to_string(), n.into())),
            I32 => {
                let text = (n as u32 as i32).to_string();
                Some((text.clone(), Json::Raw(text)))
            }
            Choice(list) | WideChoice(list) | State(list) => {
                let name = match list.get(n as usize) {
                    Some(name) => name.to_string(),
                    None => n.to_string(),
                };
                let none = self.attr == ARP_VALIDATE && n == 0;
                let json = if none {
                    Json::Null
                } else {
                    name.as_str().into()
                };
                Some((name, json))
            }
            Switch => {
                let on = n != 0;
                Some((if on { "on" } else { "off" }.into(), Json::Bool(on)))
            }
            Bit(bit) => {
                let known = word(value, 4).unwrap_or(0) & bit != 0;
                let on = u32::from(word(value, 0).unwrap_or(0) & bit != 0);
                known.then(|| (on.to_string(), on.into()))
            }
            Mask if n == 0 => same("0".into()),
            Mask | Port => same(format!("{n:#x}")),
            Forwarded => {
                let name = |bit: u32| match bit {
                    0 => "stp".into(),
                    2 => "lacp".into(),
                    14 => "lldp".into(),
                    _ => format!("{:#x}", 1u32 << bit),
                };
                let list: Vec<_> = (0..16).filter(|&b| n >> b & 1 != 0).map(name).collect();
                same(if n == 0 { "0x0".into() } else { list.join(",") })
            }
            Timer => {
                let text = format!("{}.{:02}", n / 100, n % 100);
                Some((format!("{text:>7}"), Json::Raw(text)))
            }
            Bridge => {
                let id: [u8; 8] = value.try_into().map_err(|_| invalid())?;
                let address: Vec<_> = id[2..].iter().map(|b| format!("{b:x}")).collect();
                same(format!("{:02x}{:02x}.{}", id[0], id[1], address.join(":")))
            }
            Mac => same(lossy(&hexadecimal(value))),
            Tag => {
                let two = value.try_into().map_err(|_| invalid())?;
                same(tag_name(u16::from_be_bytes(two), ip.opt.numeric))
            }
            Device if n == 0 => None,
            Device => {
                let name = ip.link_name(n as u32)?;
                Some((lossy(&name), name.into()))
            }
            Hosts(_) => {
                let list = Attrs::parse(value)?.0;
                let list = list.iter().filter_map(|a| address(a.1));
                let list: Vec<_> = list.map(|a| bu_inet::presentation(a).to_string()).collect();
                (!list.is_empty()).then(|| (list.join(","), Json::words(list)))
            }
            // These have more than one word.
            Querier | Aggregator | Negotiated | Flush => None,
        })
    }
}
fn lossy(text: &[u8]) -> String {
    String::from_utf8_lossy(text).into_owned()
}
/// A number of up to 8 bytes, in this machine's order.
fn little(value: &[u8]) -> u64 {
    match *value {
        [a] => a.into(),
        [a, b] => u16::from_ne_bytes([a, b]).into(),
        [a, b, c, d] => u32::from_ne_bytes([a, b, c, d]).into(),
        _ => value.try_into().map_or(0, u64::from_ne_bytes),
    }
}
/// The addresses that a bond watches, joined by commas. None at all empties
/// the list.
fn hosts(words: &mut Words, family: u8) -> Result<Vec<u8>> {
    let list = words.next().unwrap_or_default();
    let mut found = vec![];
    for word in list.split(|&b| b == b',').filter(|w| !w.is_empty()) {
        let bytes = if family == INET {
            let ip = bu_inet::parse_ip(word).filter(IpAddr::is_ipv4);
            let bad = b"Error: an IP address";
            ip.map(octets)
                .ok_or_else(|| say(&[bad, EXPECTED, word, b"\""], 1))?
        } else {
            Prefix::address(word, family)?.bytes
        };
        found.push((found.len() as u16, bytes));
    }
    if found.len() > TARGETS {
        let text = b"ip: a bond takes at most 16 addresses in one list";
        return Err(say(&[text], 1));
    }
    Ok(pack(found))
}

/// Read the arguments of a kind. `new` is off for a link that exists.
pub fn read(ip: &mut Ip, kind: &[u8], words: &mut Words, new: bool) -> Result<Data> {
    match kind {
        b"vlan" => vlan(words),
        b"vxlan" => vxlan(ip, words, new),
        b"geneve" => geneve(ip, words, new),
        b"macvlan" | b"macvtap" => macvlan(kind, words),
        b"ipvlan" | b"ipvtap" => ipvlan(kind, words),
        b"xfrm" | b"hsr" => extra::read(ip, kind, words),
        b"gtp" => wrap::gtp(words),
        b"bareudp" => wrap::bareudp(words),
        b"amt" => wrap::amt(ip, words),
        b"macsec" => macsec::read(words),
        _ if wrap::known(kind) => wrap::read(ip, kind, words, None),
        _ => match table(kind) {
            Some(table) => settings(ip, kind, table, words),
            None => match words.next() {
                None => Ok(vec![]),
                Some(b"help") => Err(crate::help::of(crate::help::Object::Link)),
                Some(word) if OTHERS.iter().any(|k| k.as_bytes() == kind) => {
                    let text = b"ip: the arguments of a link of type \"";
                    let rest = b"\" are not supported: \"";
                    Err(say(&[text, kind, rest, word, b"\""], 1))
                }
                Some(word) => {
                    let text = b"Garbage instead of arguments \"";
                    let hint = b" ...\". Try \"ip link help\".";
                    Err(say(&[text, word, hint], 1))
                }
            },
        },
    }
}
fn settings(ip: &mut Ip, kind: &[u8], table: &[Setting], words: &mut Words) -> Result<Data> {
    let port = kind.ends_with(b"_slave");
    let mut data = vec![];
    // The options of a bridge that share an attribute, and which are given.
    let (mut on, mut given) = (0, 0);
    while let Some(key) = words.next() {
        let key = match (kind, key) {
            (b"bond", b"num_unsol_na") => b"num_grat_arp",
            (b"bond", b"clear_active_slave") => {
                data.push((2, vec![0; 4]));
                continue;
            }
            (b"bridge_slave", b"nobackup_port") => {
                data.push((34, vec![0; 4]));
                continue;
            }
            _ => key,
        };
        let found = table.iter().find(|s| s.set && s.word.as_bytes() == key);
        let Some(s) = found else {
            let option = port || kind == b"vrf";
            let what = if option { "option" } else { "command" };
            return Err(unknown_word(kind, what, key));
        };
        let value = s.read(ip, words, port)?;
        match s.form {
            Bit(bit) => {
                given |= bit;
                on = on & !bit | word(&value, 0).unwrap_or(0)
            }
            Hosts(_) => data.push((s.attr | NESTED, value)),
            _ => data.push((s.attr, value)),
        }
    }
    if given != 0 {
        let both = [on.to_ne_bytes(), given.to_ne_bytes()].concat();
        data.push((OPTIONS, both))
    }
    Ok(data)
}

fn vlan(words: &mut Words) -> Result<Data> {
    let mut data = vec![];
    let (mut flags, mut mask) = (0u32, 0u32);
    while let Some(key) = words.next() {
        if let Some((bit, _, name)) = VLAN_FLAGS.iter().find(|f| f.2.as_bytes() == key) {
            mask |= bit;
            flags = if words.on_off(name)? {
                flags | bit
            } else {
                flags & !bit
            };
            continue;
        }
        let whole = |name: &str| !key.is_empty() && name.as_bytes().starts_with(key);
        match key {
            b"id" => {
                let word = words.value()?;
                let id = short(word).ok_or_else(|| wrong(word, "id is invalid"))?;
                data.push((1, id.to_ne_bytes().into()))
            }
            // These names may be cut short.
            _ if whole("protocol") => {
                let word = words.value()?;
                let n = tag(word).ok_or_else(|| wrong(word, "protocol is invalid"))?;
                data.push((5, n.to_be_bytes().into()))
            }
            _ => {
                let Some((attr, name, _)) = VLAN_MAPS.iter().find(|m| whole(m.1)) else {
                    return Err(unknown_word(b"vlan", "command", key));
                };
                data.push((attr | NESTED, pack(map(words, name)?)))
            }
        }
    }
    if mask != 0 {
        data.push((2, [flags.to_ne_bytes(), mask.to_ne_bytes()].concat()))
    }
    Ok(data)
}
/// The FROM:TO pairs that follow, struct ifla_vlan_qos_mapping.
fn map(words: &mut Words, name: &str) -> Result<Data> {
    let mut pairs = vec![];
    words.peek().ok_or_else(incomplete)?;
    while let Some(word) = words.peek() {
        let Some(at) = word.iter().position(|&b| b == b':') else {
            break;
        };
        words.next();
        let (from, to) = (number(&word[..at]), number(&word[at + 1..]));
        let (Some(from), Some(to)) = (from, to) else {
            return Err(wrong(&word[..at], &format!("invalid {name}")));
        };
        pairs.push((1, [from.to_ne_bytes(), to.to_ne_bytes()].concat()))
    }
    Ok(pairs)
}

fn macvlan(kind: &[u8], words: &mut Words) -> Result<Data> {
    let mut data: Data = vec![];
    let (mut mode, mut flags) = (0, None);
    while let Some(key) = words.next() {
        match key {
            b"mode" => {
                let word = words.value()?;
                let found = MACVLAN_MODES.iter().find(|m| m.1.as_bytes() == word);
                let list = "\"private\", \"vepa\", \"bridge\", \"passthru\" or \"source\"";
                mode = found.ok_or_else(|| must("mode", list, word))?.0;
                data.push((1, mode.to_ne_bytes().into()))
            }
            b"flag" | b"nopromisc" => {
                let word = if key == b"flag" { words.value()? } else { key };
                let found = MACVLAN_FLAGS.iter().find(|m| m.1.as_bytes() == word);
                let list = "\"nopromisc\", \"nodst\" or \"null\"";
                flags = Some(match found {
                    Some(f) => f.0,
                    None if word == b"null" => 0,
                    None => return Err(must("flag", list, word)),
                })
            }
            b"macaddr" => macaddr(kind, words, &mut data)?,
            b"bcqueuelen" => {
                let word = words.value()?;
                let list = "a positive integer [0-4294967295]";
                let n = number(word).ok_or_else(|| must("bcqueuelen", list, word))?;
                data.push((7, n.to_ne_bytes().into()))
            }
            b"bclim" => {
                let word = words.value()?;
                let text = b"Error: illegal value for \"bclim\": \"";
                let n = signed(word).ok_or_else(|| say(&[text, word, b"\""], 1))?;
                data.push((9, n.to_ne_bytes().into()))
            }
            _ => return Err(unknown_word(kind, "option", key)),
        }
    }
    if let Some(flags) = flags {
        if flags == 1 && mode != PASSTHRU {
            let text = b": nopromisc flag only valid in passthru mode\n";
            return Err(misused(kind, &[kind, text]));
        }
        data.push((2, flags.to_ne_bytes().into()))
    }
    Ok(data)
}
/// The hardware addresses that the mode `source` takes packets from.
fn macaddr(kind: &[u8], words: &mut Words, data: &mut Data) -> Result<()> {
    const HOW: u16 = 3;
    let how = match words.value()? {
        b"add" => 0u32,
        b"del" => 1,
        b"flush" => 2,
        b"set" => 3,
        _ => return Err(misused(kind, &[])),
    };
    data.push((HOW, how.to_ne_bytes().into()));
    match how {
        0 | 1 => data.push((4, hardware(words.value()?)?)),
        3 => {
            let mut list = vec![];
            while let Some(Ok(address)) = words.peek().map(hardware) {
                words.next();
                list.push((4, address))
            }
            data.push((5 | NESTED, pack(list)))
        }
        _ => {}
    }
    Ok(())
}

fn ipvlan(kind: &[u8], words: &mut Words) -> Result<Data> {
    let mut data: Data = vec![];
    let mut flagged = false;
    while let Some(key) = words.next() {
        let mut flags = IPVLAN_FLAGS.iter().filter(|_| !flagged);
        if key == b"mode" {
            let word = words.value()?;
            let n = IPVLAN_MODES.iter().position(|m| m.as_bytes() == word);
            let text = b"Error: argument of \"mode\" must be either \"l2\", \"l3\" or \"l3s\"";
            let n = n.ok_or_else(|| say(&[text], 1))?;
            data.push((1, (n as u16).to_ne_bytes().into()))
        } else if let Some(flag) = flags.find(|f| f.1.as_bytes() == key) {
            flagged = true;
            data.push((2, flag.0.to_ne_bytes().into()))
        } else {
            return Err(unknown_word(kind, "option", key));
        }
    }
    Ok(data)
}

/// The settings of a tunnel that are given, each at most once.
#[derive(Default)]
pub struct Once(Vec<&'static str>);
impl Once {
    pub fn has(&self, name: &str) -> bool {
        self.0.contains(&name)
    }
    /// The value after an option.
    pub fn value<'a>(&mut self, words: &mut Words<'a>, name: &'static str) -> Result<&'a [u8]> {
        let word = words.value()?;
        self.add(name, name, word)?;
        Ok(word)
    }
    pub fn add(&mut self, name: &'static str, option: &str, word: &[u8]) -> Result<()> {
        if self.has(name) {
            return Err(garbage(option, word));
        }
        self.0.push(name);
        Ok(())
    }
    /// The number of a virtual network.
    fn id(&mut self, words: &mut Words) -> Result<Vec<u8>> {
        let word = self.value(words, "id")?;
        let id = number(word).filter(|n| *n < 1 << 24);
        let id = id.ok_or_else(|| wrong(word, "invalid id"))?;
        Ok(id.to_ne_bytes().into())
    }
    /// The hops that a packet may take, or None for those of the one inside.
    fn ttl(&mut self, words: &mut Words) -> Result<Option<u8>> {
        Ok(match self.value(words, "ttl")? {
            b"inherit" => None,
            b"auto" => Some(0),
            word => {
                let n = number(word).ok_or_else(|| wrong(word, "invalid TTL"))?;
                Some(u8::try_from(n).map_err(|_| wrong(word, "TTL must be <= 255"))?)
            }
        })
    }
    /// The type of service, where 1 stands for that of the packet inside.
    fn tos(&mut self, ip: &mut Ip, words: &mut Words) -> Result<u8> {
        match self.value(words, "tos")? {
            b"inherit" => Ok(1),
            word => ip.byte(Set::Field, word, "bad TOS value"),
        }
    }
    fn df(&mut self, words: &mut Words) -> Result<u8> {
        let word = self.value(words, "df")?;
        let n = DF.iter().position(|n| n.as_bytes() == word);
        let why = "DF must be 'unset', 'set' or 'inherit'";
        Ok(n.ok_or_else(|| wrong(word, why))? as u8)
    }
    fn label(&mut self, words: &mut Words) -> Result<[u8; 4]> {
        let word = self.value(words, "flowlabel")?;
        let n = number(word).filter(|n| *n < 1 << 20);
        let n = n.ok_or_else(|| wrong(word, "invalid flowlabel"))?;
        Ok(n.to_be_bytes())
    }
}
fn geneve(ip: &mut Ip, words: &mut Words, new: bool) -> Result<Data> {
    let mut data: Data = vec![];
    let mut seen = Once::default();
    let mut external = false;
    let (mut ttl, mut tos, mut label) = ([0], [0], [0; 4]);
    let bare = words.peek().is_none();
    while let Some(key) = words.next() {
        let (name, on) = match key.strip_prefix(b"no") {
            Some(name) if name != b"innerprotoinherit" => (name, false),
            _ => (key, true),
        };
        if let Some(s) = GENEVE.iter().find(|s| s.0.as_bytes() == name) {
            seen.add(s.0, &lossy(key), key)?;
            match s.0 {
                "external" if !on => (),
                "external" | "innerprotoinherit" => data.push((s.1, vec![])),
                _ => data.push((s.1, vec![on.into()])),
            }
            external |= s.0 == "external" && on;
            continue;
        }
        match key {
            b"id" | b"vni" => data.push((1, seen.id(words)?)),
            b"remote" => {
                let word = seen.value(words, "remote")?;
                let bad = || wrong(word, "invalid remote address");
                if matches!(word, b"any" | b"all" | b"default") {
                    return Err(bad());
                }
                let a = Prefix::address(word, 0)?;
                let to = address(&a.bytes).ok_or_else(invalid)?;
                if to.is_multicast() || to.is_unspecified() {
                    return Err(bad());
                }
                data.push((if a.family == INET { 2 } else { 7 }, a.bytes))
            }
            b"ttl" | b"hoplimit" => match seen.ttl(words)? {
                None => data.push((12, vec![1])),
                Some(n) => ttl = [n],
            },
            b"tos" | b"dsfield" => tos = [seen.tos(ip, words)?],
            b"df" => data.push((13, vec![seen.df(words)?])),
            b"label" | b"flowlabel" => label = seen.label(words)?,
            b"dstport" => {
                let word = seen.value(words, "dstport")?;
                let n = short(word).ok_or_else(|| wrong(word, "dstport"))?;
                // 0 leaves the choice to the kernel.
                if n != 0 {
                    data.push((5, n.to_be_bytes().into()))
                }
            }
            _ => return Err(unknown_word(b"geneve", "command", key)),
        }
    }
    // The kernel has its own message for a link with no arguments at all.
    if bare {
        return Ok(data);
    }
    let refused = |text: &str| Err(refuse(format!("geneve: {text}\n"), 1));
    if external && seen.has("id") {
        return refused("both 'external' and vni cannot be specified");
    }
    if !external && !seen.has("id") {
        return refused("missing virtual network identifier");
    }
    if new && !external && !seen.has("remote") {
        return refused("remote link partner not specified");
    }
    if external {
        data.push((1, vec![0; 4]))
    }
    for (name, attr, value) in [
        ("flowlabel", 11, &label[..]),
        ("ttl", 3, &ttl),
        ("tos", 4, &tos),
    ] {
        // The settings that are not named stay as they are.
        if new || seen.has(name) {
            data.push((attr, value.into()))
        }
    }
    Ok(data)
}
fn vxlan(ip: &mut Ip, words: &mut Words, new: bool) -> Result<Data> {
    let mut data: Data = vec![];
    let mut seen = Once::default();
    // The family of the first address holds for the second one.
    let mut family = 0;
    let (mut external, mut filter) = (false, false);
    let bare = words.peek().is_none();
    while let Some(key) = words.next() {
        let (name, on) = match key.strip_prefix(b"no") {
            Some(name) => (name, false),
            None => (key, true),
        };
        if let Some(s) = VXLAN.iter().find(|s| s.0.as_bytes() == name) {
            seen.add(s.0, &lossy(key), key)?;
            match s.0 {
                "external" => external = on,
                "vnifilter" => filter = on,
                _ => {}
            }
            data.push((s.1, vec![on.into()]));
            continue;
        }
        match key {
            b"id" | b"vni" => data.push((1, seen.id(words)?)),
            b"group" | b"remote" | b"local" => {
                let option = match key {
                    b"group" => "group",
                    b"remote" => "remote",
                    _ => "local",
                };
                let word = seen.value(words, option)?;
                if seen.has("group") && seen.has("remote") {
                    let text = b"vxlan: both group and remote cannot be specified";
                    return Err(say(&[text], 1));
                }
                let bad = || wrong(word, &format!("invalid {option} address"));
                if matches!(word, b"any" | b"all" | b"default") {
                    return Err(bad());
                }
                let a = Prefix::address(word, family)?;
                family = a.family;
                let to = address(&a.bytes).ok_or_else(invalid)?;
                if to.is_multicast() != (option == "group") || to.is_unspecified() {
                    return Err(bad());
                }
                let attr = match (option == "local", family == INET) {
                    (false, true) => 2,
                    (false, false) => 16,
                    (true, true) => 4,
                    (true, false) => 17,
                };
                data.push((attr, a.bytes))
            }
            b"dev" => {
                let word = seen.value(words, "dev")?;
                let text = b"Cannot find device \"";
                let m = ip.find(word)?;
                let m = m.ok_or_else(|| say(&[text, word, b"\""], 255))?;
                data.push((3, Link::parse(&m)?.index.to_ne_bytes().into()))
            }
            b"ttl" | b"hoplimit" => data.push(match seen.ttl(words)? {
                None => (28, vec![]),
                Some(n) => (5, vec![n]),
            }),
            b"tos" | b"dsfield" => data.push((6, vec![seen.tos(ip, words)?])),
            b"df" => data.push((29, vec![seen.df(words)?])),
            b"label" | b"flowlabel" => data.push((26, seen.label(words)?.into())),
            b"ageing" => {
                let word = seen.value(words, "ageing")?;
                let n = number(word).or((word == b"none").then_some(0));
                let n = n.ok_or_else(|| wrong(word, "ageing timer"))?;
                data.push((8, n.to_ne_bytes().into()))
            }
            b"maxaddress" => {
                let word = seen.value(words, "maxaddress")?;
                let n = number(word).or((word == b"unlimited").then_some(0));
                let n = n.ok_or_else(|| wrong(word, "max addresses"))?;
                data.push((9, n.to_ne_bytes().into()))
            }
            b"port" | b"srcport" => {
                let low = seen.value(words, "srcport")?;
                let low = short(low).ok_or_else(|| wrong(low, "min port"))?;
                let high = words.value()?;
                let high = short(high).ok_or_else(|| wrong(high, "max port"))?;
                data.push((10, [low.to_be_bytes(), high.to_be_bytes()].concat()))
            }
            b"dstport" => {
                let word = seen.value(words, "dstport")?;
                let n = short(word).ok_or_else(|| wrong(word, "dst port"))?;
                data.push((15, n.to_be_bytes().into()))
            }
            b"reserved_bits" => {
                let word = seen.value(words, "reserved_bits")?;
                let n = wide(word).ok_or_else(|| wrong(word, "reserved_bits"))?;
                data.push((33, n.to_be_bytes().into()))
            }
            b"gbp" => data.push((23, vec![])),
            b"gpe" => data.push((27, vec![])),
            _ => return Err(unknown_word(b"vxlan", "command", key)),
        }
    }
    let refused = |text: &str| Err(refuse(format!("vxlan: {text}\n"), 1));
    // The kernel has its own message for a link with no arguments at all.
    if bare {
        return Ok(data);
    }
    if external && seen.has("id") {
        return refused("both 'external' and vni cannot be specified");
    }
    if new && !external && !seen.has("id") {
        return refused("missing virtual network identifier");
    }
    if seen.has("group") && !seen.has("dev") {
        return refused("'group' requires 'dev' to be specified");
    }
    if filter && !external {
        return refused("vnifilter is valid only when 'external' is set");
    }
    if external && !seen.has("learning") {
        data.push((7, vec![0]))
    }
    if new && !seen.has("dstport") {
        // What the reference says too, whether or not anyone can read it.
        let _ = std::io::Write::write_all(
            &mut std::io::stderr(),
            b"vxlan: destination port not specified\n\
             Will use Linux kernel default (non-standard value)\n\
             Use 'dstport 4789' to get the IANA assigned value\n\
             Use 'dstport 0' to get default and quiet this message\n",
        );
    }
    Ok(data)
}

/// The line of a link's own kind, or with `port` of its master's.
pub fn details(
    ip: &mut Ip,
    row: &mut Row,
    kind: &[u8],
    port: bool,
    data: &[u8],
) -> Result<Option<Json>> {
    let a = Attrs::parse(data)?;
    let json = match (kind, port) {
        (b"bridge", false) => shown(ip, row, BRIDGE, &a)?,
        (b"bridge", true) => shown(ip, row, BRIDGE_PORT, &a)?,
        (b"bond", false) => shown(ip, row, BOND, &a)?,
        (b"bond", true) => shown(ip, row, BOND_PORT, &a)?,
        (b"vlan", false) => vlan_shown(row, &a, ip.opt.numeric)?,
        (b"vxlan", false) => vxlan_shown(ip, row, &a)?,
        (b"geneve", false) => geneve_shown(row, &a),
        (b"vrf", _) => shown(ip, row, VRF, &a)?,
        (b"macvlan" | b"macvtap", false) => macvlan_shown(row, &a)?,
        (b"ipvlan" | b"ipvtap", false) => ipvlan_shown(row, &a),
        (b"macsec", false) => macsec::shown(row, &a),
        (b"tun", false) => crate::tuntap::shown(row, &a),
        (_, false) => match crate::tunnel::shown(ip, row, kind, &a)? {
            Some(json) => json,
            None => match wrap::shown(ip, row, kind, &a)? {
                Some(json) => json,
                None => return extra::details(ip, row, kind, &a),
            },
        },
        _ => return Ok(None),
    };
    Ok(Some(Json::Object(json)))
}
/// Put a value in a row as text, and in JSON.
pub fn put(
    row: &mut Row,
    json: &mut Fields,
    key: &'static str,
    text: &str,
    value: impl Into<Json>,
) {
    row.text(text);
    row.text(" ");
    if !key.is_empty() {
        json.push((key, value.into()))
    }
}
fn shown(ip: &mut Ip, row: &mut Row, table: &[Setting], a: &Attrs) -> Result<Fields> {
    let mut json = vec![];
    for s in table {
        let Some(value) = a.get(s.attr) else {
            continue;
        };
        match s.form {
            Querier => querier(row, &mut json, &Attrs::parse(value)?),
            Aggregator => aggregator(row, &mut json, &Attrs::parse(value)?),
            Negotiated => {
                let n = little(value);
                put(row, &mut json, s.word, &format!("{} {n}", s.word), n);
                let names = NEGOTIATED.iter().enumerate();
                let names = names.filter(|(bit, _)| n >> bit & 1 != 0);
                let names: Vec<_> = names.map(|(_, name)| *name).collect();
                let text = format!("{} <{}>", s.key, names.join(","));
                put(row, &mut json, s.key, &text, Json::words(names))
            }
            _ => {
                if let Some((text, value)) = s.show(ip, value)? {
                    put(row, &mut json, s.key, &format!("{} {text}", s.word), value)
                }
            }
        }
    }
    Ok(json)
}
/// BRIDGE_QUERIER_* of if_bridge.h: an address, a port, and a timer for each
/// family.
fn querier(row: &mut Row, json: &mut Fields, a: &Attrs) {
    type Names = [&'static str; 4];
    let four: Names = [
        "mcast_querier_state_ipv4",
        "mcast_querier_ipv4_addr",
        "mcast_querier_ipv4_port",
        "mcast_querier_ipv4_other_timer",
    ];
    let six: Names = [
        "mcast_querier_state_ipv6",
        "mcast_querier_ipv6_addr",
        "mcast_querier_ipv6_port",
        "mcast_querier_ipv6_other_timer",
    ];
    for (at, [state, addr, port, timer]) in [(1, four), (5, six)] {
        let Some(ip) = a.get(at).and_then(address) else {
            continue;
        };
        let mut inside = vec![];
        let ip = bu_inet::presentation(ip).to_string();
        put(row, &mut inside, addr, &format!("{addr} {ip}"), ip);
        if let Some(n) = a.u32(at + 1).filter(|&n| n != 0) {
            put(row, &mut inside, port, &format!("{port} {n}"), n)
        }
        if let Some(n) = a.get(at + 2).map(little).filter(|&n| n != 0) {
            // The reference takes these hundredths of a second for
            // nanoseconds.
            let time = nanoseconds(n);
            put(row, &mut inside, timer, &format!("{timer} {time}"), time)
        }
        json.push((state, Json::Object(inside)))
    }
}
/// A time in the greatest unit it fills, with three digits.
fn nanoseconds(n: u64) -> String {
    for (size, unit) in [(1e9, "s"), (1e6, "ms"), (1e3, "us")] {
        let value = n as f64 / size;
        if value >= 1.0 {
            let digits = match value {
                v if v < 9.995 => 2,
                v if v < 99.95 => 1,
                _ => 0,
            };
            let text = format!("{value:.digits$}");
            let text = match text.contains('.') {
                true => text.trim_end_matches('0').trim_end_matches('.'),
                false => &text,
            };
            return format!("{text}{unit}");
        }
    }
    format!("{n}ns")
}
fn aggregator(row: &mut Row, json: &mut Fields, a: &Attrs) {
    let mut inside = vec![];
    for (attr, word, key) in [
        (1, "ad_aggregator", "aggregator"),
        (2, "ad_num_ports", "num_ports"),
        (3, "ad_actor_key", "actor_key"),
        (4, "ad_partner_key", "partner_key"),
    ] {
        if let Some(n) = a.u16(attr) {
            put(row, &mut inside, key, &format!("{word} {n}"), u32::from(n))
        }
    }
    if let Some(mac) = a.get(5) {
        let mac = lossy(&hexadecimal(mac));
        let text = format!("ad_partner_mac {mac}");
        put(row, &mut inside, "partner_mac", &text, mac)
    }
    json.push(("ad_info", Json::Object(inside)))
}

fn vlan_shown(row: &mut Row, a: &Attrs, numeric: bool) -> Result<Fields> {
    let mut json = vec![];
    if let Some(p) = a.get(5).and_then(|p| <[u8; 2]>::try_from(p).ok()) {
        let name = tag_name(u16::from_be_bytes(p), numeric);
        put(
            row,
            &mut json,
            "protocol",
            &format!("protocol {name}"),
            name,
        )
    }
    if let Some(id) = a.u16(1) {
        put(row, &mut json, "id", &format!("id {id}"), u32::from(id))
    }
    if let Some(flags) = a.u32(2).filter(|&f| f != 0) {
        let list = VLAN_FLAGS.iter().filter(|f| flags & f.0 != 0);
        let list: Vec<_> = list.map(|f| f.1).collect();
        let text = format!("<{}>", list.join(","));
        put(row, &mut json, "flags", &text, Json::words(list))
    }
    for (attr, name, key) in VLAN_MAPS {
        let map = a.nest(attr)?.0;
        if map.is_empty() {
            continue;
        }
        row.text(format!("\n      {name} {{ "));
        let mut pairs = vec![];
        for (_, value) in map {
            let (from, to) = (word(value, 0), word(value, 4));
            let (from, to) = (from.ok_or_else(invalid)?, to.ok_or_else(invalid)?);
            row.text(format!("{from}:{to} "));
            pairs.push(Json::Object(vec![("from", from.into()), ("to", to.into())]))
        }
        row.text("} ");
        json.push((key, Json::Array(pairs)))
    }
    Ok(json)
}

fn macvlan_shown(row: &mut Row, a: &Attrs) -> Result<Fields> {
    let mut json = vec![];
    if let Some(n) = a.u32(1) {
        let name = MACVLAN_MODES.iter().find(|m| m.0 == n);
        let name = name.map_or("unknown", |m| m.1);
        put(row, &mut json, "mode", &format!("mode {name}"), name)
    }
    for (bit, name) in MACVLAN_FLAGS {
        if a.u16(2).unwrap_or(0) & bit != 0 {
            put(row, &mut json, name, name, Json::Bool(true))
        }
    }
    for (attr, name) in [(7, "bcqueuelen"), (8, "usedbcqueuelen")] {
        if let Some(n) = a.u32(attr) {
            put(row, &mut json, name, &format!("{name} {n}"), n)
        }
    }
    if let Some(n) = a.u32(9) {
        let n = (n as i32).to_string();
        put(row, &mut json, "bclim", &format!("bclim {n}"), Json::Raw(n))
    }
    if let Some(n) = a.u32(6).filter(|_| a.u32(1) == Some(SOURCE)) {
        put(
            row,
            &mut json,
            "macaddr_count",
            &format!("remotes ({n})"),
            n,
        );
        let list = a.nest(5)?.0;
        let list: Vec<_> = list.iter().map(|m| hexadecimal(m.1)).collect();
        for mac in &list {
            row.text(mac);
            row.text(" ")
        }
        if !list.is_empty() {
            json.push(("macaddr_data", Json::words(list)))
        }
    }
    Ok(json)
}

fn ipvlan_shown(row: &mut Row, a: &Attrs) -> Fields {
    let mut json = vec![];
    if let Some(n) = a.u16(1) {
        let name = IPVLAN_MODES.get(n as usize).copied();
        let name = name.unwrap_or("unknown");
        put(row, &mut json, "mode", &format!(" mode {name}"), name)
    }
    if let Some(n) = a.u16(2) {
        let flag = IPVLAN_FLAGS.iter().skip(1).find(|f| f.0 & n != 0);
        let name = flag.map_or("bridge", |f| f.1);
        put(row, &mut json, name, name, Json::Bool(true))
    }
    json
}

pub fn port_number(b: &[u8]) -> u32 {
    b.try_into().map_or(0, u16::from_be_bytes).into()
}
pub fn tos_shown(row: &mut Row, json: &mut Fields, n: Option<u8>) {
    if let Some(n) = n.filter(|&n| n != 0) {
        let text = match n {
            1 => "tos inherit".into(),
            _ => format!("tos {n:#x}"),
        };
        put(row, json, "tos", &text, format!("{n:#x}"))
    }
}
fn ttl_shown(row: &mut Row, json: &mut Fields, inherited: Option<u8>, n: Option<u8>) {
    match (inherited, n) {
        (Some(1..), _) => row.text("ttl inherit "),
        (_, Some(0)) => put(row, json, "ttl", "ttl auto", 0u32),
        (_, Some(n)) => put(row, json, "ttl", &format!("ttl {n}"), u32::from(n)),
        _ => {}
    }
}
fn df_shown(row: &mut Row, json: &mut Fields, n: Option<u8>) {
    if let Some(n) = n {
        let name = DF.get(n as usize).copied().unwrap_or("unknown");
        if n != 0 {
            row.text(format!("df {name} "))
        }
        json.push(("df", name.into()))
    }
}
fn label_shown(row: &mut Row, json: &mut Fields, value: Option<&[u8]>) {
    let label = value.and_then(|b| b.try_into().ok());
    if let Some(n) = label.map(u32::from_be_bytes).filter(|&n| n != 0) {
        let n = format!("{n:#x}");
        put(row, json, "label", &format!("flowlabel {n}"), n)
    }
}
fn geneve_shown(row: &mut Row, a: &Attrs) -> Fields {
    let mut json = vec![];
    let bare = |(_, attr, key, text, _): Ability, row: &mut Row, json: &mut Fields| {
        if a.get(attr).is_some() {
            put(row, json, key, text, true)
        }
    };
    let [external, switches @ .., inherit] = GENEVE;
    bare(external, row, &mut json);
    if let Some(n) = a.u32(1) {
        put(row, &mut json, "id", &format!("id {n}"), n)
    }
    for (attr, key) in [(2, "remote"), (7, "remote6")] {
        if let Some(to) = a.get(attr).and_then(address) {
            let to = bu_inet::presentation(to).to_string();
            put(row, &mut json, key, &format!("remote {to}"), to)
        }
    }
    ttl_shown(row, &mut json, a.u8(12), a.u8(3));
    tos_shown(row, &mut json, a.u8(4));
    df_shown(row, &mut json, a.u8(13));
    label_shown(row, &mut json, a.get(11));
    if let Some(n) = a.get(5).map(port_number) {
        put(row, &mut json, "port", &format!("dstport {n}"), n)
    }
    for (_, attr, key, text, _) in switches {
        if let Some(on) = a.u8(attr).map(|n| n != 0) {
            let no = if on { "" } else { "no" };
            put(row, &mut json, key, &format!("{no}{text}"), Json::Bool(on))
        }
    }
    bare(inherit, row, &mut json);
    json
}
fn vxlan_shown(ip: &mut Ip, row: &mut Row, a: &Attrs) -> Result<Fields> {
    let mut json = vec![];
    if let Some(n) = a.u32(1) {
        put(row, &mut json, "id", &format!("id {n}"), n)
    }
    for (attr, keys) in [
        (2, ["group", "remote"]),
        (16, ["group6", "remote6"]),
        (4, ["local"; 2]),
        (17, ["local6"; 2]),
    ] {
        if let Some(to) = a.get(attr).and_then(address) {
            let key = keys[usize::from(!to.is_multicast())];
            let to = bu_inet::presentation(to).to_string();
            let text = format!("{} {to}", key.trim_end_matches('6'));
            put(row, &mut json, key, &text, to)
        }
    }
    if let Some(n) = a.u32(3).filter(|&n| n != 0) {
        let name = ip.link_name(n)?;
        put(
            row,
            &mut json,
            "link",
            &format!("dev {}", lossy(&name)),
            name,
        )
    }
    if let Some(b) = a.get(10).filter(|b| b.len() == 4) {
        let (low, high) = (port_number(&b[..2]), port_number(&b[2..]));
        let range = Json::Object(vec![("low", low.into()), ("high", high.into())]);
        let text = format!("srcport {low} {high}");
        put(row, &mut json, "port_range", &text, range)
    }
    if let Some(n) = a.get(15).map(port_number) {
        put(row, &mut json, "port", &format!("dstport {n}"), n)
    }
    tos_shown(row, &mut json, a.u8(6));
    ttl_shown(row, &mut json, a.u8(28), a.u8(5));
    df_shown(row, &mut json, a.u8(29));
    label_shown(row, &mut json, a.get(26));
    if let Some(n) = a.u32(8) {
        let text = match n {
            0 => "ageing none".into(),
            _ => format!("ageing {n}"),
        };
        put(row, &mut json, "ageing", &text, n)
    }
    if let Some(n) = a.u32(9).filter(|&n| n != 0) {
        put(row, &mut json, "limit", &format!("maxaddr {n}"), n)
    }
    let reserved = a.get(33).and_then(|b| b.try_into().ok());
    if let Some(n) = reserved.map(u64::from_be_bytes) {
        let n = format!("{n:#x}");
        let text = format!("reserved_bits {n}");
        put(row, &mut json, "reserved_bits", &text, n)
    }
    for (attr, name) in [(23, "gbp"), (27, "gpe")] {
        if a.get(attr).is_some() {
            put(row, &mut json, name, name, Json::Null)
        }
    }
    for (_, attr, key, text, when) in VXLAN {
        let Some(on) = a.u8(attr).map(|n| n != 0) else {
            continue;
        };
        if on == when {
            row.text(text);
            row.text(" ")
        }
        // A link that does not filter says nothing about it.
        if on || key != "vnifilter" {
            json.push((key, Json::Bool(on)))
        }
    }
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_have_three_digits() {
        for (n, text) in [
            (25_300, "25.3us"),
            (999, "999ns"),
            (1_000, "1us"),
            (123_456, "123us"),
            (2_500_000_000, "2.5s"),
        ] {
            assert_eq!(nanoseconds(n), text);
        }
    }

    #[test]
    fn numbers_keep_their_sign_and_their_size() {
        assert_eq!(signed(b"-2147483648"), Some(i32::MIN));
        assert_eq!((signed(b"2147483648"), signed(b"--1")), (None, None));
        assert_eq!(wide(b"0xffffffffffffffff"), Some(u64::MAX));
        assert_eq!((wide(b"-1"), wide(b"0x+1"), wide(b"")), (None, None, None));
    }

    #[test]
    fn a_bond_takes_sixteen_addresses() {
        let read = |n: usize| {
            let list = vec!["127.0.0.1"; n].join(",");
            hosts(&mut Words(&[list.as_bytes()]), INET).map(|v| v.len())
        };
        assert_eq!(read(16).unwrap(), 16 * 8);
        assert!(read(17).is_err());
        assert_eq!(hosts(&mut Words(&[]), INET).unwrap(), []);
    }
}
