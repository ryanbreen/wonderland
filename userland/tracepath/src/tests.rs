//! The walk over scripted networks. The expected lines are what iputils
//! 20240905 of Debian 13 printed on networks that answered in the same way,
//! made of raw frames on a veth link, with the digits of each time as `#`, and
//! a space at the end of a line as `_`.
use crate::{
    network::meaning,
    trace::{Answer, Path, Trace, What},
    Names,
};
use std::{
    cell::Cell,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::Instant,
};

/// A path of three hops, over a link that takes 1500 bytes.
struct Script<F> {
    six: bool,
    answer: F,
    waiting: Vec<Answer>,
}

/// A router answers a hop limit of 1 or 2, and the destination any other. The
/// script turns that into what comes back: the meaning, and the time to live
/// that the answer began with.
impl<F: Fn(u8, u32, What) -> Option<(What, u8)>> Path for Script<F> {
    fn six(&self) -> bool {
        self.six
    }
    fn send(&mut self, hops: u8, size: u32, port: u16) -> io::Result<()> {
        if size > 1500 {
            self.waiting.push(Answer::Local(1500));
            return Err(io::Error::other("too large"));
        }
        let away = hops.min(3);
        let from = match (self.six, away) {
            (false, 3) => Ipv4Addr::new(9, 9, 9, 1).into(),
            (false, _) => IpAddr::from([10, 50, 1, away + 100]),
            (true, 3) => Ipv6Addr::from([0xfd99, 0, 0, 0, 0, 0, 0, 1]).into(),
            (true, _) => IpAddr::from([0xfd50, 0, 0, 0, 0, 0, 0, u16::from(away) + 100]),
        };
        let usual = if away == 3 {
            What::Reached
        } else {
            What::Passed
        };
        if let Some((what, first)) = (self.answer)(hops, size, usual) {
            self.waiting.push(Answer::Report {
                what,
                port,
                from,
                left: Some(first - away + 1),
            });
        }
        Ok(())
    }
    /// Nothing comes later than at once.
    fn answer(&mut self, _: Instant) -> io::Result<Option<Answer>> {
        Ok((!self.waiting.is_empty()).then(|| self.waiting.remove(0)))
    }
}

fn walk(
    six: bool,
    size: u32,
    most: u8,
    answer: impl Fn(u8, u32, What) -> Option<(What, u8)>,
) -> String {
    let path = Script {
        six,
        answer,
        waiting: Vec::new(),
    };
    lines(path, size, most)
}

fn lines(mut path: impl Path, size: u32, most: u8) -> String {
    let mut out = Vec::new();
    let name = |ip: IpAddr| ip.to_string().into_bytes();
    Trace::new(&mut path, name, &mut out)
        .run(size, 44444, most)
        .unwrap();
    let text = String::from_utf8(out).unwrap();
    // The digits of a time are those before `ms`.
    let masked = text.lines().map(|line| match line.split_once("ms") {
        Some((before, after)) => {
            let digits = before.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
            format!(
                "{digits}{}ms{after}\n",
                "#".repeat(before.len() - digits.len())
            )
        }
        None => format!("{line}\n"),
    });
    masked.collect::<String>().replace(" \n", "_\n")
}

#[test]
fn a_smaller_link_shows_where_it_is() {
    let answer = |hops, size, usual| match hops {
        2 if size > 1300 => Some((What::TooLarge(1300), 64)),
        _ => Some((usual, 64)),
    };
    let expected = " 1?: [LOCALHOST]                      pmtu 1500
 1:  10.50.1.101                                           #####ms_
 1:  10.50.1.101                                           #####ms_
 2:  10.50.1.102                                           #####ms pmtu 1300
 2:  10.50.1.102                                           #####ms_
 3:  9.9.9.1                                               #####ms reached
     Resume: pmtu 1300 hops 3 back 3_
";
    assert_eq!(walk(false, 65535, 30, answer), expected);
    let expected = " 1?: [LOCALHOST]                        #####ms pmtu 1500
 1:  fd50::65                                              #####ms_
 1:  fd50::65                                              #####ms_
 2:  fd50::66                                              #####ms pmtu 1300
 2:  fd50::66                                              #####ms_
 3:  fd99::1                                               #####ms reached
     Resume: pmtu 1300 hops 3 back 3_
";
    assert_eq!(walk(true, 128_000, 30, answer), expected);
}

#[test]
fn a_silent_hop_and_a_longer_way_back_are_shown() {
    let answer = |hops, _, usual| match hops {
        2 => None,
        1 => Some((usual, 59)),
        _ => Some((usual, 59)),
    };
    let expected = " 1:  10.50.1.101                                           #####ms asymm  6_
 2:  no reply
 3:  9.9.9.1                                               #####ms reached
     Resume: pmtu 1200 hops 3 back 8_
";
    assert_eq!(walk(false, 1200, 30, answer), expected);
}

/// The answer to the first datagram for hop 3 comes after the one for hop 4.
struct Late {
    port: Option<u16>,
    hops: u8,
}
impl Path for Late {
    fn six(&self) -> bool {
        false
    }
    fn send(&mut self, hops: u8, _: u32, port: u16) -> io::Result<()> {
        self.hops = hops;
        if hops == 3 {
            self.port.get_or_insert(port);
        }
        Ok(())
    }
    fn answer(&mut self, _: Instant) -> io::Result<Option<Answer>> {
        Ok(self
            .port
            .take_if(|_| self.hops == 4)
            .map(|port| Answer::Report {
                what: What::Reached,
                port,
                from: Ipv4Addr::new(9, 9, 9, 1).into(),
                left: Some(62),
            }))
    }
}

#[test]
fn the_summary_counts_the_hops_of_the_answer() {
    let expected = " 1:  no reply
 2:  no reply
 3:  no reply
 3:  9.9.9.1                                               #####ms reached
     Resume: pmtu 1000 hops 3 back 3_
";
    let late = Late {
        port: None,
        hops: 0,
    };
    assert_eq!(lines(late, 1000, 30), expected);
    // The host is the first hop, and answers only the datagram whose size this
    // system has just made smaller.
    let first = Cell::new(true);
    let once = |_, _, _| first.take().then_some((What::Reached, 64));
    let expected = " 1?: [LOCALHOST]                      pmtu 1500
 1:  10.50.1.101                                           #####ms reached
 1:  no reply
 2:  no reply
     Too many hops: pmtu 1500
     Resume: pmtu 1500 hops 1 back 1_
";
    assert_eq!(walk(false, 65535, 2, once), expected);
}

#[test]
fn the_end_of_the_path_ends_the_walk() {
    let expected = " 1:  10.50.1.101                                           #####ms_
 2:  10.50.1.102                                           #####ms !N
     Resume: pmtu 200_
";
    let refuse = |hops, _, usual| {
        Some((
            if hops == 2 {
                meaning(false, (3, 9), 0)
            } else {
                usual
            },
            64,
        ))
    };
    assert_eq!(walk(false, 200, 30, refuse), expected);
    // One hop is not enough.
    let expected = " 1:  10.50.1.101                                           #####ms_
     Too many hops: pmtu 200
     Resume: pmtu 200_
";
    assert_eq!(walk(false, 200, 1, refuse), expected);
    // The probe that finds the size of the link is sent again after a refusal,
    // as after an answer.
    let expected = " 1?: [LOCALHOST]                      pmtu 1500
 1:  10.50.1.101                                           #####ms !H
 1:  10.50.1.101                                           #####ms !H
     Resume: pmtu 1500_
";
    let refuse = |_, _, _| Some((meaning(false, (3, 1), 0), 64));
    assert_eq!(walk(false, 65535, 30, refuse), expected);
}

/// A router that claims a larger size than the way out takes is not believed,
/// and one that claims no room at all ends the walk.
#[test]
fn sizes_that_cannot_be_are_not_followed() {
    let raise = |hops, _, usual| {
        Some((
            if hops == 2 {
                What::TooLarge(1600)
            } else {
                usual
            },
            64,
        ))
    };
    let expected = " 1?: [LOCALHOST]                      pmtu 1500
 1:  10.50.1.101                                           #####ms_
 1:  10.50.1.101                                           #####ms_
 2:  10.50.1.102                                           #####ms pmtu 1600
 2?: [LOCALHOST]                      pmtu 1500
 2:  10.50.1.102                                           #####ms pmtu 1600
 3?: [LOCALHOST]                      pmtu 1500
 3:  9.9.9.1                                               #####ms reached
 3:  9.9.9.1                                               #####ms reached
     Resume: pmtu 1500 hops 3 back 3_
";
    assert_eq!(walk(false, 65535, 30, raise), expected);
    let none = |hops, _, usual| Some((if hops == 2 { What::TooLarge(0) } else { usual }, 64));
    let expected = " 1:  10.50.1.101                                           #####ms_
 2:  10.50.1.102                                           #####ms pmtu 0
 2:  send failed
     Resume: pmtu 0_
";
    assert_eq!(walk(false, 200, 30, none), expected);
}

#[test]
fn names_and_addresses_take_turns() {
    let ip = IpAddr::from([192, 0, 2, 1]);
    let show = |numeric, both, name: Option<&str>| {
        let shown = Names { numeric, both }.show(ip, |_| match name {
            Some("") => Ok(None),
            name => name
                .map(|name| Some(name.as_bytes().to_vec()))
                .ok_or_else(|| io::Error::other("no name server can tell")),
        });
        String::from_utf8(shown).unwrap()
    };
    assert_eq!(show(false, false, Some("r1")), "r1");
    assert_eq!(show(false, false, None), "???");
    assert_eq!(show(false, false, Some("")), "192.0.2.1");
    assert_eq!(show(false, true, Some("")), "192.0.2.1 (192.0.2.1)");
    assert_eq!(show(true, false, Some("r1")), "192.0.2.1");
    assert_eq!(show(false, true, Some("r1")), "r1 (192.0.2.1)");
    assert_eq!(show(true, true, None), "192.0.2.1 (???)");
}
