//! What the other side may still send: the windows of all channels (RFC 4254 section 5.2), by the
//! messages that open them, make them larger, and use them.
use super::{
    channel::{CLOSE, DATA, MORE_DATA, OPEN, OPENED, OPEN_NO, WINDOW},
    wire::Fields,
    Error, Result,
};
use std::collections::BTreeMap;

pub(crate) const TOO_MUCH: Error = Error::Wrong("more than its windows allow");

/// The channels that the other side has not closed, by their numbers here. Each has the number of the
/// other side, once that is known, and the bytes that may still come.
#[derive(Default)]
pub(crate) struct Windows(BTreeMap<u32, (Option<u32>, u64)>);
impl Windows {
    /// All that may still come.
    pub(crate) fn sum(&self) -> usize {
        self.0.values().map(|(_, left)| *left as usize).sum()
    }
    /// Take note of a message that goes out.
    pub(crate) fn say(&mut self, message: &[u8]) {
        let mut fields = Fields(&message[1..]);
        let _ = match message[0] {
            OPEN => fields.string().and_then(|_| self.open(None, fields)),
            OPENED => fields
                .number()
                .and_then(|theirs| self.open(Some(theirs), fields)),
            WINDOW => self.grow(fields),
            _ => Ok(()),
        };
    }
    fn open(&mut self, theirs: Option<u32>, mut fields: Fields) -> Result<()> {
        let (own, left) = (fields.number()?, fields.number()?);
        self.0.insert(own, (theirs, left.into()));
        Ok(())
    }
    fn grow(&mut self, mut fields: Fields) -> Result<()> {
        let theirs = Some(fields.number()?);
        let more = fields.number()?;
        let mut all = self.0.values_mut();
        if let Some((_, left)) = all.find(|(number, _)| *number == theirs) {
            *left += u64::from(more);
        }
        Ok(())
    }
    /// Take note of a message that came. More data than what was allowed is an error; whatever else
    /// is wrong with a message is for those who take it.
    pub(crate) fn hear(&mut self, message: &[u8]) -> Result<()> {
        let mut fields = Fields(&message[1..]);
        if !matches!(message[0], OPENED | OPEN_NO | DATA | MORE_DATA | CLOSE) {
            return Ok(());
        }
        let Ok(own) = fields.number() else {
            return Ok(());
        };
        if matches!(message[0], OPEN_NO | CLOSE) {
            self.0.remove(&own);
            return Ok(());
        }
        let Some((theirs, left)) = self.0.get_mut(&own) else {
            return Ok(());
        };
        if message[0] == OPENED {
            *theirs = fields.number().ok();
            return Ok(());
        }
        if message[0] == MORE_DATA {
            let _ = fields.number();
        }
        let size = fields.string().map_or(0, <[u8]>::len) as u64;
        *left = left.checked_sub(size).ok_or(TOO_MUCH)?;
        Ok(())
    }
}

#[test]
fn a_window_is_open_until_the_other_side_closes_its_channel() {
    use super::wire::Put;
    let message = |number: u8, numbers: &[u32]| {
        let mut message = vec![number];
        numbers.iter().for_each(|own| message.number(*own));
        message
    };
    let mut windows = Windows::default();
    let mut open = vec![OPEN];
    open.string(b"session");
    [7, 1000, 100].iter().for_each(|own| open.number(*own));
    windows.say(&open);
    windows.say(&message(OPENED, &[40, 8, 500, 100]));
    assert_eq!(windows.sum(), 1500);
    // The other side has not said its number for the first one yet.
    windows.say(&message(WINDOW, &[41, 30]));
    assert_eq!(windows.sum(), 1500);
    windows.hear(&message(OPENED, &[7, 41, 9, 9])).unwrap();
    windows.say(&message(WINDOW, &[41, 30]));
    windows.say(&message(WINDOW, &[40, 5]));
    assert_eq!(windows.sum(), 1535);
    let mut data = message(DATA, &[8]);
    data.string(&[0; 500]);
    windows.hear(&data).unwrap();
    assert_eq!(windows.sum(), 1035);
    let mut data = message(MORE_DATA, &[8, 1]);
    data.string(&[0; 6]);
    assert!(windows.hear(&data).is_err());
    windows.hear(&message(CLOSE, &[8])).unwrap();
    windows.hear(&message(OPEN_NO, &[7, 1])).unwrap();
    assert_eq!(windows.sum(), 0);
}
