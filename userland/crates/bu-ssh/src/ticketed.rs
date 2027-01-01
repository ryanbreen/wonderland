//! Both ends of exchanges and logins with tickets, without a realm: `bu_krb5::fixture` makes them.
use super::{
    fixture::{known_key, line},
    host::Kind,
    login::{FAILURE, SUCCESS},
    serve::{Server, Signer, Terms},
    ticket::{self, Begun, Shown},
    transport::{
        number::{SERVICE_ACCEPT, SERVICE_REQUEST},
        Transport,
    },
    wire::{Fields, Put},
    Error, Link, Login, Offer, Result, Stream, Unproven,
};
use bu_krb5::{crypt::Kind as Cipher, fixture};
use std::{
    os::unix::net::UnixStream,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

const REALM: &str = "KRB.TEST";
const HERE: &str = "host/here.krb.test";

fn begun(service: &str) -> Begun {
    Some(fixture::begin(REALM, "una", service, true).unwrap())
}
fn terms(exchange: &'static str, keys: bool) -> Terms {
    let key = known_key(Kind::Ed25519).unwrap();
    let shown = key.public().to_vec();
    Terms {
        keys: keys
            .then(|| (Signer::Own(Arc::new(key)), shown, vec!["ssh-ed25519"]))
            .into_iter()
            .collect(),
        exchanges: vec!["curve25519-sha256"],
        ticketed: vec![exchange],
        judge: Some((Arc::new(host()), None)),
        ciphers: vec!["aes256-gcm@openssh.com"],
        macs: vec!["hmac-sha2-256"],
        packed: false,
        limit: None,
        signatures: "ssh-ed25519".into(),
        addendum: Vec::new(),
        all: Vec::new(),
        moduli: None,
    }
}
fn host() -> ticket::Host {
    fixture::host(REALM, &[(HERE, Cipher::Aes256Sha1)])
}
fn offer(exchange: &'static str, service: &'static str) -> Offer {
    Offer {
        exchanges: vec!["curve25519-sha256"],
        ticketed: vec![exchange],
        begin: Some(Box::new(move || begun(service))),
        ..Offer::default()
    }
}

/// Let clients try until one is in, and say what became of each try.
fn judge<S: Stream>(line: &mut Server<S>, said: &Mutex<Vec<String>>) -> Result<()> {
    let mut next = None;
    loop {
        let request = match next.take() {
            Some(request) => request,
            None => line.recv()?,
        };
        if request[0] == SERVICE_REQUEST {
            let mut accept = vec![SERVICE_ACCEPT];
            accept.string(b"ssh-userauth");
            line.say(&accept)?;
            continue;
        }
        let mut fields = Fields(&request[1..]);
        (fields.string()?, fields.string()?);
        let shown = match fields.string()? {
            b"gssapi-keyex" => line.exchanged(&request)?,
            b"gssapi-with-mic" => line.ticket(&request, &host(), None)?,
            _ => Shown::Other,
        };
        let text = match shown {
            Shown::Guest(guest) => {
                said.lock().unwrap().push(format!(
                    "{} gives {}",
                    guest.client,
                    guest.gift.is_some()
                ));
                line.say(&[SUCCESS])?;
                line.enter();
                return line.flush();
            }
            Shown::Left(request) => {
                next = Some(request);
                continue;
            }
            Shown::Other => "nothing".into(),
            Shown::Bad(why) => why,
        };
        said.lock().unwrap().push(text);
        let mut failure = vec![FAILURE];
        failure.string(b"gssapi-keyex,gssapi-with-mic");
        failure.push(0);
        line.say(&failure)?;
    }
}
type Said = Arc<Mutex<Vec<String>>>;
/// A server for one client, which takes new keys after the login, too.
fn server(terms: Terms) -> (UnixStream, Said, JoinHandle<Result<Option<String>>>) {
    let (own, theirs) = UnixStream::pair().unwrap();
    let said = Said::default();
    let tells = said.clone();
    let server = thread::spawn(move || {
        let mut line = Server::open(line(theirs), terms)?;
        judge(&mut line, &tells)?;
        // This one comes after the new keys.
        line.recv()?;
        Ok(line.renewed().map(|guest| guest.client.to_string()))
    });
    (own, said, server)
}

#[test]
fn each_exchange_with_a_ticket() {
    for name in ticket::known() {
        let [name] = ticket::exchanges(name.as_bytes()).unwrap()[..] else {
            panic!("{name}")
        };
        for keys in [true, false] {
            let (own, said, server) = server(terms(name, keys));
            let way = Unproven::open(line(own), offer(name, HERE)).unwrap();
            // The ticket has the name of the server, whatever key it has.
            assert!(way.vouched(), "{name}");
            let mut login = way.accept();
            login.begin(b"una").unwrap();
            login.exchanged().unwrap();
            assert!(login.inside(), "{name}");
            let mut link = login.link().unwrap();
            link.renew().unwrap();
            link.say(&[200]).unwrap();
            link.flush().unwrap();
            let last = server.join().unwrap().unwrap();
            assert_eq!(last.as_deref(), Some("una@KRB.TEST"));
            assert_eq!(
                *said.lock().unwrap(),
                ["nothing", "una@KRB.TEST gives true"]
            );
        }
    }
}

#[test]
fn a_ticket_for_another_server() {
    let name = "gss-curve25519-sha256-toWM5Slw5Ew8Mqkay+al2g==";
    let (own, _, one) = server(terms(name, true));
    let ended = Unproven::open(line(own), offer(name, "host/there.krb.test"));
    // The client can read why.
    let Err(Error::Ticket(why)) = ended.map(|_| ()) else {
        panic!("a ticket for another server")
    };
    assert_eq!(why, "The ticket isn't for us");
    assert!(matches!(one.join().unwrap(), Err(Error::Ticket(_))));

    // As a login it is only a try that failed, and none of them spoils the next one.
    let plain = || Offer {
        exchanges: vec!["curve25519-sha256"],
        ..Offer::default()
    };
    let (own, said, server) = server(terms(name, true));
    let mut login = Unproven::open(line(own), plain()).unwrap().accept();
    login.begin(b"una").unwrap();
    login.exchanged().unwrap();
    login.ticket(&mut || None).unwrap();
    login.ticket(&mut || begun("host/there.krb.test")).unwrap();
    assert!(!login.inside());
    // The proof of the server is for another context.
    login
        .ticket(&mut || Some((begun(HERE)?.0, begun(HERE)?.1)))
        .unwrap();
    assert!(!login.inside());
    login.ticket(&mut || begun(HERE)).unwrap();
    assert!(login.inside());
    let mut link = login.link().unwrap();
    link.say(&[200]).unwrap();
    link.flush().unwrap();
    assert_eq!(server.join().unwrap().unwrap(), None);
    let said = said.lock().unwrap();
    assert_eq!(
        *said,
        [
            "nothing",
            "The ticket isn't for us",
            "una@KRB.TEST gives true"
        ]
    );
}

#[test]
fn damaged_tickets() {
    use super::damaged::{packets, parts, Kept, Script};
    // Logins in the clear, as each side hears the other.
    let (own, theirs) = UnixStream::pair().unwrap();
    let mut asked = Vec::new();
    let client = thread::spawn(move || {
        let mut heard = Vec::new();
        let mut login = Login::new(Transport::new(
            Kept(line(own), &mut heard),
            Offer::default(),
        ));
        login.begin(b"una").unwrap();
        login.ticket(&mut || begun("host/there.krb.test")).unwrap();
        login.ticket(&mut || begun(HERE)).unwrap();
        assert!(login.inside());
        drop(login);
        heard
    });
    judge(
        &mut Link(Transport::new(
            Kept(line(theirs), &mut asked),
            Offer::default(),
        )),
        &Mutex::default(),
    )
    .unwrap();
    let heard = client.join().unwrap();
    bu_damage::run(
        "logins with tickets, at the server",
        2000,
        2 << 20,
        &[parts(&asked)],
        |bytes| {
            let _ = judge(
                &mut Link(Transport::new(Script(&packets(bytes)), Offer::default())),
                &Mutex::default(),
            );
        },
    );
    bu_damage::run(
        "logins with tickets, at the client",
        2000,
        2 << 20,
        &[parts(&heard)],
        |bytes| {
            let heard = packets(bytes);
            let mut login = Login::new(Transport::new(Script(&heard), Offer::default()));
            let _ = login
                .begin(b"una")
                .and_then(|()| login.ticket(&mut || begun(HERE)));
        },
    );
    // Exchanges.
    for name in [
        "gss-curve25519-sha256-toWM5Slw5Ew8Mqkay+al2g==",
        "gss-gex-sha1-toWM5Slw5Ew8Mqkay+al2g==",
    ] {
        let (own, theirs) = UnixStream::pair().unwrap();
        let client = thread::spawn(move || {
            let mut heard = Vec::new();
            let _ = Unproven::open(Kept(line(own), &mut heard), offer(name, HERE)).unwrap();
            heard
        });
        let mut asked = Vec::new();
        // The client goes away once it knows the server.
        let _ = Server::open(Kept(line(theirs), &mut asked), terms(name, true));
        let heard = client.join().unwrap();
        bu_damage::run(
            "exchanges with tickets, at the server",
            400,
            2 << 20,
            &[asked],
            |bytes| {
                let _ = Server::open(Script(bytes), terms(name, true));
            },
        );
        bu_damage::run(
            "exchanges with tickets, at the client",
            400,
            2 << 20,
            &[heard],
            |bytes| {
                let _ = Unproven::open(Script(bytes), offer(name, HERE));
            },
        );
    }
}
