//! What `ip OBJECT help` prints. ip(8) says what the words mean.
use bu_netcfg::refuse;
use std::io;

pub enum Object {
    Address,
    Link,
    Route,
    Neighbour,
    Rule,
}
const ADDRESS: &str = "Usage: ip address [show [[dev] NAME] [SELECTOR]...]
       ip address {add | change | replace} ADDRESS[/LENGTH] dev NAME [SETTING]...
       ip address del ADDRESS[/LENGTH] dev NAME
       ip address flush [[dev] NAME] [SELECTOR]...
       ip address save [[dev] NAME] [SELECTOR]... >FILE
       ip address {restore | showdump} <FILE

  SELECTOR  scope SCOPE | to PREFIX | label PATTERN | proto PROTO | up |
            master NAME | nomaster | vrf NAME | group GROUP | type KIND | FLAG
  SETTING   peer ADDRESS | broadcast ADDRESS | anycast ADDRESS | label NAME |
            scope SCOPE | metric NUMBER | proto PROTO | valid_lft SECONDS |
            preferred_lft SECONDS | home | mngtmpaddr | nodad | optimistic |
            noprefixroute | autojoin
";
const LINK: &str = "Usage: ip link [show [[dev] NAME] [SELECTOR]...]
       ip link set [dev] NAME [SETTING]... [type KIND [ARGUMENT]...]
       ip link add [link NAME] [name] NAME [SETTING]... type KIND [ARGUMENT]...
       ip link del {[dev] NAME | group GROUP} [type KIND]
       ip link property {add | del} dev NAME [altname NAME]...
       ip link xstats type {bridge | bridge_slave | bond | bond_slave} [SUITE]
          [dev NAME]
       ip link afstats [dev NAME]
       ip link help [KIND]

  SELECTOR  up | group GROUP | master NAME | nomaster | vrf NAME | type KIND
  SETTING   up | down | name NAME | alias TEXT | address LLADDR | mtu NUMBER |
            txqueuelen NUMBER | group GROUP | master NAME | nomaster |
            netns {NAME | PID} | vf NUMBER FUNCTION... | ... (ip(8) has them
            all)
";
const ROUTE: &str = "Usage: ip route [show [SELECTOR]...]
       ip route get ADDRESS [from ADDRESS] [iif NAME] [oif NAME | vrf NAME]
          [mark NUMBER] [tos TOS] [uid NUMBER] [ipproto PROTO] [sport PORT]
          [dport PORT] [flowlabel NUMBER] [fibmatch] [connected] [notify]
       ip route {add | del | change | append | replace | test} [TYPE] PREFIX HOP
          [table TABLE | vrf NAME] [metric NUMBER] [proto PROTO] [scope SCOPE]
          [tos TOS] [src ADDRESS] [from PREFIX] [pref {low | medium | high}]
          [expires SECONDS] [METRIC [lock] NUMBER]... [nexthop HOP]...
       ip route flush SELECTOR...
       ip route save [SELECTOR]... >FILE
       ip route {restore | showdump} <FILE

  SELECTOR  [to] [root | match | exact] PREFIX | dev NAME | via PREFIX |
            table TABLE | vrf NAME | proto PROTO | type TYPE | scope SCOPE |
            src PREFIX | from PREFIX | metric NUMBER | tos TOS | realms REALMS
  HOP       [encap ENCAP] [via ADDRESS] [dev NAME] [weight NUMBER] [onlink]
            [realms REALMS] | nhid NUMBER
  ENCAP     mpls LABEL[/LABEL]... [ttl NUMBER] | seg6 mode MODE segs ADDRESS,... |
            {ip | ip6 | seg6local | ila | xfrm} ... (ip(8) has them all)
";
const NEIGHBOUR: &str = "Usage: ip neigh [show [SELECTOR]...]
       ip neigh get [proxy] ADDRESS dev NAME
       ip neigh {add | del | change | replace} [proxy] ADDRESS dev NAME
          [lladdr LLADDR] [nud STATE] [router] [use] [managed] [extern_learn]
          [protocol PROTO]
       ip neigh flush SELECTOR...

  SELECTOR  [to] PREFIX | dev NAME | nud STATE | master NAME | vrf NAME |
            nomaster | proxy | unused | protocol PROTO
";
const RULE: &str = "Usage: ip rule [show [SELECTOR]... [table TABLE]]
       ip rule {add | del} [SELECTOR]... [priority NUMBER] [ACTION]
          [realms REALMS] [protocol PROTO] [suppress_prefixlength NUMBER]
          [suppress_ifgroup GROUP]
       ip rule flush [SELECTOR]... [protocol PROTO]
       ip rule save >FILE
       ip rule restore <FILE

  SELECTOR  not | from PREFIX | to PREFIX | iif NAME | oif NAME |
            fwmark NUMBER[/MASK] | tos TOS | dscp NUMBER[/MASK] |
            ipproto PROTO | sport PORTS | dport PORTS | uidrange FROM-TO |
            tun_id NUMBER | l3mdev
  ACTION    table TABLE | goto NUMBER | nop | blackhole | unreachable | prohibit
";

/// The usage of an object, on standard error with status 255.
pub fn of(object: Object) -> io::Error {
    let text = match object {
        Object::Address => ADDRESS,
        Object::Link => LINK,
        Object::Route => ROUTE,
        Object::Neighbour => NEIGHBOUR,
        Object::Rule => RULE,
    };
    refuse(text, 255)
}
