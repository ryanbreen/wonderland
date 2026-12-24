//! Logins with NTLM, which take three requests over one connection and log that
//! connection in, not a request.
use super::*;
use bu_http::{auth::Login, Response};
use bu_ntlm::Challenge;

/// How far a login is.
#[derive(Default)]
pub(super) enum Handshake {
    #[default]
    Fresh,
    /// The server offers NTLM, so the next request asks for a challenge.
    Offered,
    Challenged(Challenge),
    Answered,
}
impl Handshake {
    pub fn begun(&self) -> bool {
        !matches!(self, Self::Fresh)
    }
    /// Whether the server has to keep the connection after the next request,
    /// as another one of the login follows.
    pub fn goes_on(&self) -> bool {
        matches!(self, Self::Offered)
    }
    /// The value of the Authorization field for the next request.
    pub fn field(&mut self, login: &Login) -> Result<Option<Vec<u8>>> {
        let who = bu_ntlm::Login::new(&login.user, &login.password);
        let message = match self {
            Self::Fresh | Self::Answered => return Ok(None),
            Self::Offered => bu_ntlm::negotiate(&who),
            Self::Challenged(challenge) => {
                let mut own = [0; 8];
                if bu_sys::random_bytes(&mut own)? != own.len() {
                    return Err(io::Error::other("short random read"));
                }
                let time = bu_ntlm::time(now().try_into().unwrap_or(0));
                let proof = bu_ntlm::prove(challenge, &who, own, time);
                let message = bu_ntlm::authenticate(challenge, &who, &proof, b"");
                *self = Self::Answered;
                message
            }
        };
        Ok(Some([b"NTLM ", &auth::base64(&message)[..]].concat()))
    }
    /// Take up what a server that refused a request says of NTLM. The token is
    /// that of its reply, or None when it does not offer NTLM or when no other
    /// message can help.
    pub fn refused(&mut self, reply: &Response) -> Option<Vec<u8>> {
        let token = auth::offered(reply, b"WWW-Authenticate", b"NTLM")?;
        *self = match self {
            Self::Fresh if token.is_empty() => Self::Offered,
            Self::Offered => Self::Challenged(Challenge::read(&auth::unbase64(&token)?).ok()?),
            _ => return None,
        };
        Some(token)
    }
}
