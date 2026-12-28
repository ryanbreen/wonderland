//! The server's side of a handshake over QUIC, for tests: that of `server`, with a site of here.
use super::super::quic::{Event, Level, Side};
use super::super::server::{self, Callers, Failure, Keeps, Sites};
use super::*;
use std::rc::Rc;

struct One(Rc<server::Site>);
impl Sites for One {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<server::Site>> {
        Some(Rc::clone(&self.0))
    }
}
/// A key for tickets that no one takes back.
struct Lost;
impl server::Keys for Lost {
    fn keys(&self) -> Vec<server::TicketKey> {
        server::TicketKey::new(&[7; 48]).into_iter().collect()
    }
}
pub struct Server {
    server: server::Server,
    sites: One,
}
impl Server {
    /// Speak no protocol at all where the site has none, which a client has to refuse.
    pub fn new(site: &Site, parameters: Vec<u8>) -> Self {
        let own = Identity::read(&identity(), &key()).expect("the identity is good");
        let mut one = server::Site::new(vec![(Rc::new(own), None)]);
        one.protocols = site.protocols.iter().map(|name| name.to_vec()).collect();
        one.groups = site.group.map_or(one.groups, |group| vec![group]);
        one.tickets = Some(Rc::new(Lost));
        if site.asks {
            let callers = Callers::new(&[], &[], None, 1, Keeps::Unknown);
            one.ask(Rc::new(callers.expect("no list is no wrong list")));
        }
        let mut server = server::Server::over_quic(parameters, Vec::new());
        if site.protocols.is_empty() {
            server.go_on_without();
        }
        Self {
            server,
            sites: One(Rc::new(one)),
        }
    }
    /// Whether the client showed a certificate.
    pub fn known(&self) -> bool {
        self.server.agreed.caller.is_some()
    }
}
impl Side for Server {
    fn read(&mut self, level: Level, data: &[u8]) -> io::Result<Vec<Event>> {
        let result = self.server.read(level, data, &self.sites);
        result.map_err(|Failure(_, why)| invalid(why))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::quic::{code, Client};
    use super::*;

    /// Pass the messages back and forth, in pieces.
    fn meet(settings: Settings, server: &mut Server) -> io::Result<(Vec<u8>, Vec<u8>)> {
        let (mut client, mut out) = Client::start(b"localhost", settings, b"ours")?;
        let mut turn = true;
        let (mut done, mut parameters) = (0, Vec::new());
        while !out.is_empty() {
            let mut next = Vec::new();
            for event in out {
                match event {
                    Event::Send(level, data) => {
                        for part in data.chunks(100) {
                            let side: &mut dyn Side = if turn { server } else { &mut client };
                            next.extend(side.read(level, part)?);
                        }
                    }
                    Event::Parameters(given) if turn => parameters = given,
                    Event::Done => done += 1,
                    _ => {}
                }
            }
            (out, turn) = (next, !turn);
        }
        assert_eq!(done, 2);
        assert!(client.read(Level::Application, &message(24, &[0])).is_err());
        let protocol = client.met().and_then(|met| met.protocol());
        Ok((protocol.unwrap().to_vec(), parameters))
    }

    #[test]
    fn handshakes_over_quic() {
        let own = Identity::read(&identity(), &key()).unwrap();
        for (asks, group) in [(false, None), (true, None), (true, Some(exchange::P384))] {
            let site = Site {
                protocols: &[b"h3"],
                asks,
                group,
                ..Site::default()
            };
            let roots = Authorities::new(vec![identity()]);
            let settings = Settings {
                trust: Trust::Only(&roots),
                protocols: &[b"h3"],
                identity: Some(&own),
                ..Settings::default()
            };
            let mut server = Server::new(&site, b"theirs".to_vec());
            let met = meet(settings, &mut server).unwrap();
            assert_eq!(met, (b"h3".to_vec(), b"theirs".to_vec()));
            assert_eq!(server.known(), asks);

            let other = Settings {
                protocols: &[b"h4"],
                ..settings
            };
            let mut server = Server::new(&site, b"theirs".to_vec());
            assert!(meet(other, &mut server).is_err());
            let none = Authorities::new(Vec::new());
            let strict = Settings {
                trust: Trust::Only(&none),
                ..settings
            };
            let mut server = Server::new(&site, b"theirs".to_vec());
            let error = meet(strict, &mut server).unwrap_err();
            assert_eq!(code(&error), 0x100 + 48);
        }
    }
}
