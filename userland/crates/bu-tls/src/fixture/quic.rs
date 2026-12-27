//! The server's side of a handshake over QUIC, for the same tests.
use super::super::exchange::{Secrets, X25519};
use super::super::quic::{pair, Event, Flight, Level, Side};
use super::*;

enum Step {
    Hello,
    /// After a HelloRetryRequest.
    Again,
    Certificate,
    Verify(Vec<Vec<u8>>),
    Finished,
    Done,
}
pub struct Server {
    protocols: Vec<Vec<u8>>,
    asks: bool,
    group: Option<u16>,
    parameters: Vec<u8>,
    flight: Flight,
    step: Step,
    /// The keys for what the client sends next, and for what it sends then.
    keys: Option<(Traffic, Traffic, Traffic)>,
    pub known: bool,
}
impl Server {
    pub fn new(site: &Site, parameters: Vec<u8>) -> Self {
        Self {
            protocols: site.protocols.iter().map(|p| p.to_vec()).collect(),
            asks: site.asks,
            group: site.group,
            parameters,
            flight: Flight::default(),
            step: Step::Hello,
            keys: None,
            known: false,
        }
    }
    fn hello(&mut self, raw: &[u8]) -> io::Result<Vec<Event>> {
        let client = offer(&raw[4..])?;
        ensure(client.modern && client.session.is_empty() && !client.parameters.is_empty())?;
        let protocols: Vec<&[u8]> = self.protocols.iter().map(|p| &p[..]).collect();
        let site = Site {
            protocols: &protocols,
            ..Site::default()
        };
        let suite = client.suite(&site, [AES].into_iter().chain(MODERN))?;
        let share = |group: u16| client.shares.iter().find(|(g, _)| *g == group);
        let wanted = self.group.unwrap_or(X25519);
        let Some((group, peer)) = share(wanted) else {
            ensure(matches!(self.step, Step::Hello))?;
            let version = extension(43, &[3, 4]);
            let ext = [version, extension(51, &wanted.to_be_bytes())].concat();
            let retry = super::hello(&RETRY, &[], suite, &ext);
            self.flight.log = message(254, &hash(suite.bits, raw));
            self.flight.log.extend(&retry);
            self.step = Step::Again;
            return Ok(vec![Event::Send(Level::Initial, retry)]);
        };
        self.flight.log.extend(raw);
        let secrets = Secrets::new(&[*group])?;
        let mut ext = extension(43, &[3, 4]);
        ext.extend(extension(51, &extension(*group, &secrets.public(*group)?)));
        let shared = secrets.shared(*group, peer)?;
        let reply = super::hello(&random::<32>()?, &[], suite, &ext);
        let log = &mut self.flight.log;
        log.extend(&reply);
        let schedule = Schedule::new(suite, None, &shared, log);
        let start = log.len();
        let chosen = client.protocol(&site);
        let mut ext = alpn(&chosen);
        ext.extend(extension(PARAMETERS, &self.parameters));
        log.extend(message(8, &sized(2, &ext)));
        if self.asks {
            let schemes = extension(13, &sized(2, &schemes()));
            log.extend(message(13, &[vec![0], sized(2, &schemes)].concat()));
        }
        let own = Identity::read(&identity(), &key()).map_err(io::Error::other)?;
        let chain: Vec<u8> = own
            .chain
            .iter()
            .flat_map(|raw| [sized(3, raw), vec![0, 0]].concat())
            .collect();
        log.extend(message(11, &[vec![0], sized(3, &chain)].concat()));
        let scheme = own.scheme(&client.schemes, true);
        let scheme = scheme.ok_or_else(|| invalid("no signature scheme in common"))?;
        let signature = own.sign(scheme, &signed("server", suite.bits, log))?;
        log.extend(message(15, &extension(scheme, &signature)));
        log.extend(message(20, &schedule.server.finished(log)));
        let flight = log[start..].to_vec();
        let (theirs, own) = schedule.application(log);
        let keys = pair(Level::Handshake, &schedule.server, &schedule.client);
        self.step = if self.asks {
            Step::Certificate
        } else {
            Step::Finished
        };
        self.keys = Some((schedule.client, own, theirs));
        // A client finds out for itself that the server chose no protocol.
        Ok(vec![
            Event::Send(Level::Initial, reply),
            keys,
            Event::Parameters(client.parameters),
            Event::Send(Level::Handshake, flight),
        ])
    }
    fn message(&mut self, raw: Vec<u8>) -> io::Result<Vec<Event>> {
        match (raw[0], std::mem::replace(&mut self.step, Step::Done)) {
            (1, step @ (Step::Hello | Step::Again)) => {
                self.flight.over()?;
                self.step = step;
                return self.hello(&raw);
            }
            (11, Step::Certificate) => {
                let Shown { chain, .. } = Shown::modern(&raw[4..], false)?;
                self.step = if chain.is_empty() {
                    Step::Finished
                } else {
                    Step::Verify(chain)
                };
            }
            (15, Step::Verify(chain)) => {
                let bits = self.keys.as_ref().map_or(256, |k| k.0.suite.bits);
                let text = signed("client", bits, &self.flight.log);
                super::known(&chain, Version::Tls13, &raw[4..], &text)?;
                self.known = true;
                self.step = Step::Finished;
            }
            (20, Step::Finished) => {
                self.flight.over()?;
                let (now, own, theirs) = self.keys.take().ok_or_else(|| invalid("no keys"))?;
                ensure(ct_eq(&raw[4..], &now.finished(&self.flight.log)))?;
                let keys = pair(Level::Application, &own, &theirs);
                return Ok(vec![keys, Event::Done]);
            }
            _ => return Err(invalid("unexpected handshake message")),
        }
        self.flight.log.extend(raw);
        Ok(Vec::new())
    }
    /// A message after the handshake: a session ticket that no one needs.
    pub fn ticket() -> Vec<u8> {
        message(4, &[0; 13])
    }
}
impl Side for Server {
    fn read(&mut self, level: Level, data: &[u8]) -> io::Result<Vec<Event>> {
        let now = match self.step {
            Step::Hello | Step::Again => Level::Initial,
            _ => Level::Handshake,
        };
        self.flight.add(level, now, data)?;
        let mut events = Vec::new();
        while let Some(raw) = self.flight.next()? {
            events.extend(self.message(raw)?);
        }
        Ok(events)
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
        client.read(Level::Application, &Server::ticket()).unwrap();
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
            assert_eq!(server.known, asks);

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
