//! How somebody proves who they are: PLAIN (RFC 4616), LOGIN, and SCRAM-SHA-256 (RFC 5802 and
//! RFC 7677), without channel binding.
use bu_dns::text::{base64, unbase64};
use bu_mac::{digest, hmac, same};
use bu_sys::accounts::session::Secret;

const HASH: &str = "sha256";
/// The size of a hash, and so of each key.
const SIZE: usize = 32;
/// How often a new password is hashed, and how often one may ask a client to do it.
pub const ROUNDS: u32 = 15_000;
const MOST: u32 = 10_000_000;
/// The longest name and password.
const LONGEST: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Plain,
    Login,
    Scram,
}
impl Way {
    pub const ALL: [Self; 3] = [Self::Plain, Self::Login, Self::Scram];
    pub fn name(self) -> &'static str {
        match self {
            Self::Plain => "PLAIN",
            Self::Login => "LOGIN",
            Self::Scram => "SCRAM-SHA-256",
        }
    }
    pub fn of(name: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|way| way.name().as_bytes().eq_ignore_ascii_case(name))
    }
}

/// What a server keeps in place of a password (RFC 5803). Whoever has it can check the password, and
/// can pass for this server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lock {
    rounds: u32,
    salt: Vec<u8>,
    stored: Vec<u8>,
    server: Vec<u8>,
}

/// The password after so many rounds: PBKDF2 with a key as long as the hash.
fn salted(password: &[u8], salt: &[u8], rounds: u32) -> Secret {
    let mut last = hmac(HASH, password, &[salt, &1u32.to_be_bytes()]);
    let mut all = last.clone();
    for _ in 1..rounds {
        last = hmac(HASH, password, &[&last]);
        all.iter_mut().zip(&last).for_each(|(a, b)| *a ^= b);
    }
    Secret(all)
}

impl Lock {
    pub fn new(password: &Secret, salt: Vec<u8>, rounds: u32) -> Self {
        let salted = salted(&password.0, &salt, rounds);
        Self {
            rounds,
            salt,
            stored: digest(HASH, &[&hmac(HASH, &salted.0, &[b"Client Key"])]),
            server: hmac(HASH, &salted.0, &[b"Server Key"]),
        }
    }
    /// One that no password opens. The same name always gets the same, like the name of somebody
    /// who is there.
    pub fn nobodys(name: &str, seed: &[u8], rounds: u32) -> Self {
        let part = |what: &[u8]| hmac(HASH, seed, &[what, name.as_bytes()]);
        Self {
            rounds,
            salt: part(b"salt ")[..16].to_vec(),
            stored: part(b"stored "),
            server: part(b"server "),
        }
    }
    pub fn opens(&self, password: &Secret) -> bool {
        let other = Self::new(password, self.salt.clone(), self.rounds);
        same(&other.stored, &self.stored)
    }
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('$');
        let (Some(way), Some(info), Some(value), None) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        let (rounds, salt) = info.split_once(':')?;
        let (stored, server) = value.split_once(':')?;
        let rounds = rounds.parse().ok().filter(|rounds| (1..=MOST).contains(rounds))?;
        let key = |text| unbase64(text).filter(|key| key.len() == SIZE);
        Some(Self {
            rounds,
            salt: unbase64(salt).filter(|salt| !salt.is_empty())?,
            stored: key(stored)?,
            server: key(server)?,
        })
        .filter(|_| way == Way::Scram.name())
    }
}
impl std::fmt::Display for Lock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [salt, stored, server] = [&self.salt, &self.stored, &self.server].map(|part| base64(part));
        write!(f, "{}${}:{salt}${stored}:{server}", Way::Scram.name(), self.rounds)
    }
}

/// Who knows the passwords. The error of each is the reason for the log.
pub trait Keys {
    /// Whether the password lets this name in.
    fn opens(&mut self, name: &str, password: &Secret) -> Result<(), String>;
    /// What the server keeps for a name, or something in its place for one that it does not have.
    fn lock(&mut self, name: &str) -> Lock;
    /// Whether somebody who proved the name with that may come in.
    fn admits(&mut self, name: &str) -> Result<(), String>;
    /// Whether this name has to wait before it can log in from where the client is.
    fn holds(&self, name: &str) -> bool;
}

/// What the server does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Turn {
    /// Ask this.
    Ask(Vec<u8>),
    /// This name is in.
    Done(String),
    /// The name that somebody gave, and why that is not enough.
    No(String, String),
    /// This name has to wait. Nobody has looked at its password.
    Held(String),
    /// It is no answer at all.
    Damaged,
}

/// The server's side of one login.
pub struct Exchange {
    way: Way,
    /// Random text for SCRAM, without a comma.
    nonce: String,
    state: State,
}
enum State {
    First,
    /// LOGIN has the name.
    Named(String),
    /// SCRAM waits for the proof.
    Asked { name: String, lock: Lock, header: String, before: String, nonce: String },
    /// SCRAM has shown that the server knows the password too.
    Shown(String),
}

/// A name or a password as somebody typed it. No account has another one.
fn text(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    (!text.is_empty() && text.len() <= LONGEST && !text.contains(char::is_control)).then_some(text)
}
/// The value of the next attribute, which has to have this letter.
fn take<'a>(parts: &mut impl Iterator<Item = &'a str>, letter: char) -> Option<&'a str> {
    parts.next()?.strip_prefix(letter)?.strip_prefix('=')
}
/// A name in which a comma and an equals sign are written in another way.
fn plain(name: &str) -> Option<String> {
    let mut parts = name.split('=');
    let mut out = parts.next()?.to_string();
    for part in parts {
        let (sign, rest) = part.split_at_checked(2)?;
        out.push(match sign {
            "2C" => ',',
            "3D" => '=',
            _ => return None,
        });
        out += rest;
    }
    text(out.as_bytes()).map(String::from)
}

impl Exchange {
    /// Begin a login. The answer is what the server asks first.
    pub fn new(way: Way, nonce: String) -> (Self, Vec<u8>) {
        let first = match way {
            Way::Login => b"Username:".to_vec(),
            Way::Plain | Way::Scram => Vec::new(),
        };
        (Self { way, nonce, state: State::First }, first)
    }

    /// Whose login waits for the next answer, if the client gave a name and has not proved it yet.
    pub fn waits(&self) -> Option<&str> {
        match &self.state {
            State::Named(name) | State::Asked { name, .. } => Some(name),
            State::First | State::Shown(_) => None,
        }
    }

    /// Hear an answer of the client.
    pub fn hear(&mut self, said: &[u8], keys: &mut dyn Keys) -> Turn {
        let state = std::mem::replace(&mut self.state, State::First);
        let turn = match (self.way, state) {
            (Way::Plain, _) => Self::all(said, keys),
            (Way::Login, State::Named(name)) => Self::check(&name, said, keys),
            (Way::Login, _) => text(said).map(|name| {
                if keys.holds(name) {
                    return Turn::Held(name.into());
                }
                self.state = State::Named(name.into());
                Turn::Ask(b"Password:".to_vec())
            }),
            (Way::Scram, State::First | State::Named(_)) => self.first(said, keys),
            (Way::Scram, State::Asked { name, lock, header, before, nonce }) => {
                self.proof(said, &name, &lock, &header, &before, &nonce)
            }
            // The client has nothing more to say.
            (Way::Scram, State::Shown(name)) => said.is_empty().then(|| match keys.admits(&name) {
                Ok(()) => Turn::Done(name),
                Err(why) => Turn::No(name, why),
            }),
        };
        turn.unwrap_or(Turn::Damaged)
    }

    fn check(name: &str, password: &[u8], keys: &mut dyn Keys) -> Option<Turn> {
        if password.is_empty() {
            return Some(Turn::No(name.into(), "no password".into()));
        }
        let password = Secret(text(password)?.into());
        Some(match keys.opens(name, &password) {
            Ok(()) => Turn::Done(name.into()),
            Err(why) => Turn::No(name.into(), why),
        })
    }
    /// The three parts of PLAIN. Nobody acts for somebody else here.
    fn all(said: &[u8], keys: &mut dyn Keys) -> Option<Turn> {
        let mut parts = said.split(|&b| b == 0);
        let (user, name, password) = (parts.next()?, text(parts.next()?)?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        if keys.holds(name) {
            return Some(Turn::Held(name.into()));
        }
        if !user.is_empty() && user != name.as_bytes() {
            return Some(Turn::No(name.into(), "another user to act as".into()));
        }
        Self::check(name, password, keys)
    }

    fn first(&mut self, said: &[u8], keys: &mut dyn Keys) -> Option<Turn> {
        let said = std::str::from_utf8(said).ok()?;
        let mut parts = said.splitn(3, ',');
        let (binding, user, bare) = (parts.next()?, parts.next()?, parts.next()?);
        // Y says that the client could have bound the login to TLS, and this server could not.
        if !matches!(binding, "n" | "y") {
            return None;
        }
        let mut words = bare.split(',');
        let name = plain(take(&mut words, 'n')?)?;
        let theirs = take(&mut words, 'r')?;
        if theirs.is_empty() || !theirs.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        if keys.holds(&name) {
            return Some(Turn::Held(name));
        }
        if !user.is_empty() && plain(user.strip_prefix("a=")?)? != name {
            return Some(Turn::No(name, "another user to act as".into()));
        }
        let lock = keys.lock(&name);
        let nonce = format!("{theirs}{}", self.nonce);
        let asked = format!("r={nonce},s={},i={}", base64(&lock.salt), lock.rounds);
        self.state = State::Asked {
            name,
            lock,
            header: format!("{binding},{user},"),
            before: format!("{bare},{asked}"),
            nonce,
        };
        Some(Turn::Ask(asked.into_bytes()))
    }

    fn proof(&mut self, said: &[u8], name: &str, lock: &Lock, header: &str, before: &str, nonce: &str) -> Option<Turn> {
        let said = std::str::from_utf8(said).ok()?;
        let (most, proof) = said.rsplit_once(",p=")?;
        let proof = unbase64(proof).filter(|proof| proof.len() == SIZE)?;
        let mut words = most.split(',');
        let bound = unbase64(take(&mut words, 'c')?)?;
        if bound != header.as_bytes() || take(&mut words, 'r')? != nonce {
            return None;
        }
        let all = format!("{before},{most}");
        let sign = hmac(HASH, &lock.stored, &[all.as_bytes()]);
        let key: Vec<u8> = proof.iter().zip(sign).map(|(a, b)| a ^ b).collect();
        if !same(&digest(HASH, &[&key]), &lock.stored) {
            return Some(Turn::No(name.into(), "password".into()));
        }
        self.state = State::Shown(name.into());
        let own = base64(&hmac(HASH, &lock.server, &[all.as_bytes()]));
        Some(Turn::Ask(format!("v={own}").into_bytes()))
    }
}

/// The client's side of SCRAM, which also makes sure that the server knows the password.
pub struct Client {
    bare: String,
    nonce: String,
    expects: String,
}
impl Client {
    /// The first message, for this name.
    pub fn new(name: &str, user: &str, nonce: String) -> (Self, String) {
        let quoted = |name: &str| name.replace('=', "=3D").replace(',', "=2C");
        let bare = format!("n={},r={nonce}", quoted(name));
        let user = match user {
            "" => String::new(),
            user => format!("a={}", quoted(user)),
        };
        let first = format!("n,{user},{bare}");
        (Self { bare, nonce, expects: String::new() }, first)
    }
    /// The proof for the server's question.
    pub fn prove(&mut self, first: &str, asked: &[u8], password: &Secret) -> Option<String> {
        let asked = std::str::from_utf8(asked).ok()?;
        let mut words = asked.split(',');
        let nonce = take(&mut words, 'r')?;
        let salt = unbase64(take(&mut words, 's')?)?;
        let rounds: u32 = take(&mut words, 'i')?.parse().ok()?;
        if !nonce.starts_with(&self.nonce) || nonce == self.nonce || !(1..=MOST).contains(&rounds) {
            return None;
        }
        let header = first.strip_suffix(&self.bare)?;
        let most = format!("c={},r={nonce}", base64(header.as_bytes()));
        let all = format!("{},{asked},{most}", self.bare);
        let salted = salted(&password.0, &salt, rounds);
        let key = hmac(HASH, &salted.0, &[b"Client Key"]);
        let sign = hmac(HASH, &digest(HASH, &[&key]), &[all.as_bytes()]);
        let proof: Vec<u8> = key.iter().zip(sign).map(|(a, b)| a ^ b).collect();
        let server = hmac(HASH, &salted.0, &[b"Server Key"]);
        self.expects = format!("v={}", base64(&hmac(HASH, &server, &[all.as_bytes()])));
        Some(format!("{most},p={}", base64(&proof)))
    }
    /// Whether the server's last word is that of one that knows the password.
    pub fn trusts(&self, last: &[u8]) -> bool {
        !self.expects.is_empty() && same(last, self.expects.as_bytes())
    }
}

/// Text that nobody can guess.
pub fn nonce() -> std::io::Result<String> {
    Ok(base64(&random::<18>()?))
}
pub fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0; N];
    match bu_sys::random_bytes(&mut bytes)? {
        size if size == N => Ok(bytes),
        _ => Err(std::io::Error::other("cannot obtain random bytes")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct One(Lock);
    impl One {
        fn new() -> Self {
            // The salt of RFC 7677, section 3.
            let salt = unbase64("W22ZaJ0SNY7soEsUEjb6gQ==").unwrap();
            Self(Lock::new(&Secret(b"pencil".to_vec()), salt, 4096))
        }
    }
    impl Keys for One {
        fn opens(&mut self, name: &str, password: &Secret) -> Result<(), String> {
            let good = name == "user" && password.0 == b"pencil";
            good.then_some(()).ok_or_else(|| "password".into())
        }
        fn lock(&mut self, name: &str) -> Lock {
            match name {
                "user" => self.0.clone(),
                _ => Lock::nobodys(name, b"seed", 4096),
            }
        }
        fn admits(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn holds(&self, name: &str) -> bool {
            name == "waiter"
        }
    }
    fn no(name: &str, why: &str) -> Turn {
        Turn::No(name.into(), why.into())
    }

    /// The example of RFC 7677, section 3, from both sides.
    #[test]
    fn the_published_example() {
        const FIRST: &str = "n,,n=user,r=rOprNGfwEbeRWgbNEkqO";
        const ASKED: &str = "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
            s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";
        const PROOF: &str = "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
            p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=";
        const LAST: &str = "v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=";
        let mut keys = One::new();
        let begin = || Exchange::new(Way::Scram, "%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0".into()).0;
        let mut server = begin();
        let ask = |text: &str| Turn::Ask(text.as_bytes().to_vec());
        assert_eq!(server.hear(FIRST.as_bytes(), &mut keys), ask(ASKED));
        assert_eq!(server.hear(PROOF.as_bytes(), &mut keys), ask(LAST));
        assert_eq!(server.hear(b"", &mut keys), Turn::Done("user".into()));

        let (mut client, first) = Client::new("user", "", "rOprNGfwEbeRWgbNEkqO".into());
        assert_eq!(first, FIRST);
        let secret = Secret(b"pencil".to_vec());
        assert_eq!(client.prove(&first, ASKED.as_bytes(), &secret).unwrap(), PROOF);
        assert!(client.trusts(LAST.as_bytes()) && !client.trusts(b"v=x"));
        // A server that sends the nonce back alone could have heard it before.
        let again = ASKED.replace("%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0", "");
        assert_eq!(client.prove(&first, again.as_bytes(), &secret), None);

        // A proof of another conversation proves nothing, and neither does another password.
        let mut other = Exchange::new(Way::Scram, "other".into()).0;
        other.hear(FIRST.as_bytes(), &mut keys);
        assert_eq!(other.hear(PROOF.as_bytes(), &mut keys), Turn::Damaged);
        for (name, password) in [("user", "pencil "), ("nobody", "pencil")] {
            let mut server = begin();
            let (mut client, first) = Client::new(name, "", "abc".into());
            let Turn::Ask(asked) = server.hear(first.as_bytes(), &mut keys) else {
                panic!("no question for {name}");
            };
            let proof = client.prove(&first, &asked, &Secret(password.into())).unwrap();
            assert_eq!(server.hear(proof.as_bytes(), &mut keys), no(name, "password"));
        }
    }

    #[test]
    fn names_and_passwords() {
        let mut keys = One::new();
        let mut plain = |said: &[u8]| Exchange::new(Way::Plain, String::new()).0.hear(said, &mut keys);
        assert_eq!(plain(b"\0user\0pencil"), Turn::Done("user".into()));
        assert_eq!(plain(b"user\0user\0pencil"), Turn::Done("user".into()));
        assert_eq!(plain(b"root\0user\0pencil"), no("user", "another user to act as"));
        assert_eq!(plain(b"\0user\0pen"), no("user", "password"));
        assert_eq!(plain(b"\0user\0"), no("user", "no password"));
        assert_eq!(plain(b"\0waiter\0pencil"), Turn::Held("waiter".into()));
        for wrong in [&b""[..], b"user", b"\0user", b"\0\0pencil", b"\0user\0pencil\0", b"\0\xff\0a"] {
            assert_eq!(plain(wrong), Turn::Damaged, "{wrong:?}");
        }
        let (mut login, first) = Exchange::new(Way::Login, String::new());
        assert_eq!(first, b"Username:");
        assert_eq!(login.hear(b"user", &mut keys), Turn::Ask(b"Password:".to_vec()));
        assert_eq!(login.hear(b"pencil", &mut keys), Turn::Done("user".into()));
        assert_eq!(login.hear(b"waiter", &mut keys), Turn::Held("waiter".into()));
        let mut scram = |said: &str| Exchange::new(Way::Scram, "x".into()).0.hear(said.as_bytes(), &mut keys);
        for wrong in [
            "", "n", "n,,", "p=tls-unique,,n=user,r=a", "n,,r=a,n=user", "n,,n=user", "n,,n=user,r=",
            "n,,n=,r=a", "n,,n=us=er,r=a", "n,,n=us=2cer,r=a", "n,,m=1,n=user,r=a", "x,,n=user,r=a",
        ] {
            assert_eq!(scram(wrong), Turn::Damaged, "{wrong}");
        }
        assert_eq!(scram("n,a=root,n=user,r=a"), no("user", "another user to act as"));
        assert_eq!(scram("n,,n=waiter,r=a"), Turn::Held("waiter".into()));
        assert!(matches!(scram("y,a=user,n=user,r=a"), Turn::Ask(_)));
        assert!(matches!(scram("n,,n=a=2Cb=3D,r=a,x=1"), Turn::Ask(_)));
    }

    #[test]
    fn what_the_file_keeps() {
        let lock = One::new().0;
        let text = lock.to_string();
        assert_eq!(Lock::parse(&text).as_ref(), Some(&lock));
        assert!(lock.opens(&Secret(b"pencil".to_vec())) && !lock.opens(&Secret(b"pencils".to_vec())));
        let nobodys = Lock::nobodys("ann", b"seed", 4096);
        assert_eq!(nobodys, Lock::nobodys("ann", b"seed", 4096));
        assert_ne!(nobodys, Lock::nobodys("bob", b"seed", 4096));
        for wrong in [
            text.replace("SCRAM-SHA-256", "SCRAM-SHA-1"),
            text.replace("$4096", "$0"),
            text.replace("$4096", "$99999999999"),
            text.replacen("=$", "$", 1),
            text[..text.len() - 4].into(),
            format!("{text}$"),
        ] {
            assert_eq!(Lock::parse(&wrong), None, "{wrong}");
        }
    }

    /// Whatever a client sends, the server asks, refuses, or lets in whoever knows the password.
    #[test]
    fn damage_opens_nothing() {
        let mut keys = One::new();
        // Few rounds, for many tries.
        keys.0 = Lock::new(&Secret(b"pencil".to_vec()), b"salt".to_vec(), 2);
        let mut seed = 0x9e37_79b9_u32;
        let mut next = |most: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % most
        };
        for _ in 0..3000 {
            let mut server = Exchange::new(Way::Scram, "own".into()).0;
            let (mut client, first) = Client::new("user", "", "abc".into());
            let mut damage = |text: &str| {
                let mut text = text.as_bytes().to_vec();
                for _ in 0..next(3) {
                    let at = next(text.len());
                    match next(3) {
                        0 => text[at] = next(256) as u8,
                        1 => drop(text.remove(at)),
                        _ => text.insert(at, b",=\0a"[next(4)]),
                    }
                }
                text
            };
            let said = damage(&first);
            let whole = said == first.as_bytes();
            let Turn::Ask(asked) = server.hear(&said, &mut keys) else {
                continue;
            };
            let Some(proof) = client.prove(&first, &asked, &Secret(b"pencil".to_vec())) else {
                continue;
            };
            let said = damage(&proof);
            if let Turn::Ask(_) = server.hear(&said, &mut keys) {
                assert!(whole && said == proof.as_bytes(), "{said:?}");
            }
        }
    }
}
