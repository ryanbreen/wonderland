//! relay SERVER LOST TWICE LATE [MOVE]: a bad network ahead of a server for QUIC. The numbers are
//! those of a thousand datagrams, and clients move every so many milliseconds.
#![forbid(unsafe_code)]
use bu_fixture::relay::{Relay, Weather};
use std::{thread::sleep, time::Duration};

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let number = |at: usize| {
        words
            .get(at)
            .map_or(0, |word| word.parse().expect("a number"))
    };
    let weather = Weather {
        lost: number(1),
        twice: number(2),
        late: number(3),
    };
    let server = words[0].parse().expect("an address");
    let relay = Relay::new(server, weather, 1).expect("a relay");
    println!("{}", relay.address);
    loop {
        sleep(Duration::from_millis(number(4).max(1)));
        if number(4) != 0 {
            relay.move_clients();
        }
    }
}
