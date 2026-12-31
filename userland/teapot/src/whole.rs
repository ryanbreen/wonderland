//! Answers whose whole body has to be here before another one is made of it: pictures, and XML that
//! becomes something else by a style sheet.
use crate::{
    conf::*,
    relay::Pulled,
    serve::{Body, Exchange, Outcome, Reply},
};

/// An answer whose body is still on its way.
pub struct Whole {
    reply: Reply,
    body: Vec<u8>,
}
/// Why there is no other answer.
pub enum Stop {
    /// It becomes that of another code.
    Code(u16),
    Wait,
}

impl Exchange {
    /// Make another answer of one, where the configuration says so.
    pub fn remake(&mut self, reply: Reply) -> Result<Reply, Stop> {
        let settings = self.settings();
        let pictures = settings.image_filter.as_ref();
        let Some(pictures) = pictures.filter(|own| !matches!(own.does, PictureWork::Off)) else {
            return Ok(reply);
        };
        // Nobody sees the body of such a request, or it is a part of what is made whole later.
        let is_unseen = self.is_inner && !self.is_part || self.slice.is_some();
        let status = self.final_status(reply.status);
        if is_unseen || reply.is_silent || matches!(status, 101 | 304) {
            return Ok(reply);
        }
        let most = settings.image_filter_buffer;
        let too_large = |x: &Self, size: u64| {
            let text = format!("image filter: too big response: {size}");
            x.log(Level::Error, &text);
            Stop::Code(415)
        };
        if let Some(size) = reply.length.filter(|size| *size > most as u64) {
            return Err(too_large(self, size));
        }
        let (reply, body) = self.gather(reply, Vec::new(), most)?;
        if body.len() > most {
            return Err(too_large(self, body.len() as u64));
        }
        self.picture(pictures, reply, body).ok_or(Stop::Code(415))
    }
    /// Take what is here of a body, up to one byte more than MOST.
    fn gather(
        &mut self,
        mut reply: Reply,
        mut body: Vec<u8>,
        most: usize,
    ) -> Result<(Reply, Vec<u8>), Stop> {
        if let Some(slices) = &mut reply.body.slices {
            slices.settle(self);
        }
        while body.len() <= most {
            let room = most.saturating_add(1) - body.len();
            let room = if reply.body.is_open {
                room.min(1 << 16)
            } else {
                room
            };
            match reply.body.read(self, &mut body, room) {
                Ok(Pulled::Some) => (),
                Ok(Pulled::Dry) => {
                    self.whole = Some(Box::new(Whole { reply, body }));
                    return Err(Stop::Wait);
                }
                Ok(Pulled::End) => break,
                Ok(Pulled::Broken) => return Err(Stop::Code(502)),
                Err(error) => {
                    self.log_broken(&error);
                    return Err(Stop::Code(500));
                }
            }
        }
        reply.body = Body::default();
        Ok((reply, body))
    }
    /// Go on with an answer that waits for its body. Nothing means that it still does.
    pub fn go_on_whole(&mut self, whole: Whole) -> Option<Outcome> {
        let most = self.settings().image_filter_buffer;
        match self.gather(whole.reply, whole.body, most) {
            Ok((mut reply, body)) => {
                reply.length = Some(body.len() as u64);
                reply.body = Body::text(body);
                Some(Outcome::Reply(reply))
            }
            Err(Stop::Wait) => None,
            Err(Stop::Code(code)) => Some(Outcome::Status(code)),
        }
    }
}
