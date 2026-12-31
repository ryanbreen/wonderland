//! Answers whose whole body has to be here before another one is made of it: pictures, and XML that
//! becomes something else by a style sheet.
use crate::{
    conf::*,
    relay::Pulled,
    serve::{Body, Exchange, Outcome, Reply},
};
use std::rc::Rc;

/// An answer whose body is still on its way.
pub struct Whole {
    reply: Reply,
    body: Vec<u8>,
    most: usize,
}
/// What makes another answer.
enum Work {
    Pictures(Rc<Pictures>),
    Styles(Rc<Styles>),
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
        let kind = self.kind.as_ref().or(reply.kind.as_ref());
        let pictures = settings.image_filter.as_ref();
        let pictures = pictures.filter(|own| !matches!(own.does, PictureWork::Off));
        let styles = &settings.xslt_stylesheet;
        let (work, most, code) = match pictures {
            _ if !styles.0.is_empty() && kind.is_some_and(|kind| settings.xslt_types.has(kind)) => {
                let most = match settings.xslt_max_size {
                    0 => usize::MAX,
                    most => most,
                };
                (Work::Styles(styles.clone()), most, 500)
            }
            Some(own) => {
                let own = Work::Pictures(own.clone());
                (own, settings.image_filter_buffer, 415)
            }
            None => return Ok(reply),
        };
        // Nobody sees the body of such a request, or it is a part of what is made whole later.
        let is_unseen = self.is_inner && !self.is_part || self.slice.is_some();
        let status = self.final_status(reply.status);
        if is_unseen || reply.is_silent || matches!(status, 101 | 304) {
            return Ok(reply);
        }
        let too_large = |x: &Self, size: u64| {
            let what = if code == 415 { "image filter" } else { "xslt" };
            x.log(Level::Error, &format!("{what}: too big response: {size}"));
            Stop::Code(code)
        };
        if let Some(size) = reply.length.filter(|size| *size > most as u64) {
            return Err(too_large(self, size));
        }
        let (reply, body) = self.gather(reply, Vec::new(), most)?;
        if body.len() > most {
            return Err(too_large(self, body.len() as u64));
        }
        let made = match &work {
            Work::Pictures(own) => self.picture(own, reply, body),
            Work::Styles(own) => self.restyle(own, reply, body),
        };
        made.ok_or(Stop::Code(code))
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
                    self.whole = Some(Box::new(Whole { reply, body, most }));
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
        match self.gather(whole.reply, whole.body, whole.most) {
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
