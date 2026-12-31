//! The first ticket of a user, with a password (RFC 4120 section 3.1), for a server that checks
//! the password in this way.
use crate::{
    bits,
    cache::Cache,
    conf::Conf,
    crypt::{Key, Kind},
    failed,
    message::{self, code, Fault, Question},
    realm::{later, now, Client},
    Error, Host, Principal,
};

impl Client {
    /// Sign in as a user of the usual realm. A ticket for `host` follows, which its key has to
    /// open: anyone could have answered in the realm's place up to there.
    pub fn sign_in(conf: &Conf, user: &str, password: &[u8], host: &Host) -> Result<Self, Error> {
        let Some(realm) = conf.home() else {
            return failed("krb5.conf has no default_realm");
        };
        let user = Principal::new(1, realm.as_bytes(), &[user.as_bytes()]);
        let mut own = Self {
            conf: conf.clone(),
            caches: Vec::new(),
        };
        let kinds: Vec<Kind> = conf.kinds();
        let mut options = bits::RENEWABLE_OK;
        if conf.on("forwardable", false) {
            options |= bits::FORWARDABLE;
        }
        let until = later();
        let ask = |key: Option<&Key>| -> Result<_, Error> {
            let question = Question::first(&user, &kinds, options, key, now())?;
            let reply = own.exchange(realm, &question.message, until)?;
            Ok((question, reply))
        };
        let (mut question, mut reply) = ask(None)?;
        let fault = Fault::read(&reply).map(|fault| fault.code);
        if fault.is_none_or(|code| code == code::NEEDS_PROOF) {
            let Some((kind, salt, more)) = message::recipe(&reply, &kinds) else {
                return failed("the realm wants a proof that is not supported here");
            };
            let salt = salt.unwrap_or_else(|| [&user.realm[..], &user.names[0]].concat());
            let Some(key) = Key::stretched(kind, password, &salt, &more) else {
                return failed("the realm asks for a key that is too costly to make");
            };
            match fault {
                Some(_) => (question, reply) = ask(Some(&key))?,
                None => question.know(key),
            }
        }
        let ticket = question.answer(&reply)?;
        own.caches.push(Cache {
            owner: user,
            tickets: vec![ticket],
            ..Cache::default()
        });
        host.vouches(&mut own)?;
        Ok(own)
    }
    /// The first cache, which holds the tickets of someone who just signed in.
    pub fn cache(&self) -> Option<&Cache> {
        self.caches.first()
    }
}
