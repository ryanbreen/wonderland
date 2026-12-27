//! The options for how fast a copy goes: the size and the number of requests, and the limit.
use crate::{meter::Meter, say, shown, Result, Server};

/// What the user asks for. The server's own limits hold for the rest.
#[derive(Default)]
pub struct Tuning {
    piece: Option<usize>,
    ahead: Option<usize>,
    /// Kilobits a second.
    pub limit: Option<u64>,
}
/// The status of a command line that is wrong, which has been told.
pub const WRONG: u8 = 255;

fn number(value: &[u8], most: usize) -> Option<usize> {
    let text = std::str::from_utf8(value).ok()?;
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    let number = digits.then(|| text.parse().ok())??;
    (1..=most).contains(&number).then_some(number)
}
fn wrong(what: &str, value: &[u8]) -> u8 {
    say(&format!("Invalid {what} \"{}\"", shown(value)));
    WRONG
}
impl Tuning {
    /// The bytes of one request, which has to fit in a message.
    pub fn piece(&mut self, value: &[u8]) -> std::result::Result<(), u8> {
        self.piece = Some(number(value, 512 << 10).ok_or_else(|| wrong("buffer size", value))?);
        Ok(())
    }
    pub fn ahead(&mut self, value: &[u8]) -> std::result::Result<(), u8> {
        let ahead = number(value, 1024);
        self.ahead = Some(ahead.ok_or_else(|| wrong("number of requests", value))?);
        Ok(())
    }
    /// The value of -X.
    pub fn named(&mut self, value: &[u8]) -> std::result::Result<(), u8> {
        let at = value.iter().position(|b| *b == b'=');
        match at.map(|at| (value[..at].to_ascii_lowercase(), &value[at + 1..])) {
            Some((name, value)) if name == b"buffer" => self.piece(value),
            Some((name, value)) if name == b"nrequests" => self.ahead(value),
            _ => {
                say("Invalid -X option");
                Err(WRONG)
            }
        }
    }
    /// The value of -l. False says that it is wrong.
    pub fn limit(&mut self, value: &[u8]) -> bool {
        self.limit = number(value, 100 << 20).map(|limit| limit as u64);
        self.limit.is_some()
    }
    /// How large the requests to a server are, and how many.
    pub fn fit(&self, server: &mut Server, meter: &Meter) -> Result<()> {
        let mut pace = crate::pace(server)?;
        pace.piece = self.piece.unwrap_or(pace.piece);
        let ahead = self.ahead.or_else(|| meter.ahead(pace.piece));
        pace.ahead = ahead.unwrap_or(pace.ahead);
        server.pace = pace;
        Ok(())
    }
}
