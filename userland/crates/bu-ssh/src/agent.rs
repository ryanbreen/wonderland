//! The agent that keeps the keys of a user (RFC 9987).
use super::{
    wire::{Fields, Put},
    Error, Result,
};
use std::io::{Read, Write};

const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
/// The flags that choose the hash of RSA (section 3.6.1).
const SHA_256: u32 = 2;
const SHA_512: u32 = 4;
const WRONG: Error = Error::Wrong("something that no agent sends");

/// A connection to an agent.
pub struct Agent<S>(pub S);
impl<S: Read + Write> Agent<S> {
    fn ask(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        out.string(message);
        self.0.write_all(&out)?;
        self.0.flush()?;
        let mut size = [0; 4];
        self.0.read_exact(&mut size)?;
        let size = u32::from_be_bytes(size) as usize;
        if !(1..=1 << 20).contains(&size) {
            return Err(WRONG);
        }
        let mut answer = vec![0; size];
        self.0.read_exact(&mut answer)?;
        Ok(answer)
    }
    /// The public keys, each with its comment.
    pub fn keys(&mut self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let answer = self.ask(&[REQUEST_IDENTITIES])?;
        if answer[0] != IDENTITIES_ANSWER {
            return Ok(Vec::new());
        }
        let mut fields = Fields(&answer[1..]);
        let mut keys = Vec::new();
        for _ in 0..fields.number()? {
            keys.push((fields.string()?.to_vec(), fields.string()?.to_vec()));
        }
        Ok(keys)
    }
    /// The signature of a message, or None if the agent makes none.
    pub(crate) fn sign(
        &mut self,
        key: &[u8],
        algorithm: &str,
        message: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        let mut request = vec![SIGN_REQUEST];
        request.string(key);
        request.string(message);
        request.number(match algorithm {
            "rsa-sha2-256" => SHA_256,
            "rsa-sha2-512" => SHA_512,
            _ => 0,
        });
        let answer = self.ask(&request)?;
        Ok(match answer[0] {
            SIGN_RESPONSE => Some(Fields(&answer[1..]).string()?.to_vec()),
            _ => None,
        })
    }
}
