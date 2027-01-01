//! Answers whose whole body has to be here before another one is made of it: pictures, and XML that
//! becomes something else by a style sheet.
use crate::{
    conf::*,
    relay::Pulled,
    room::{Place, Use},
    serve::{Body, Exchange, Outcome, Reply},
};
use bu_picture::Change;
use std::{rc::Rc, time::Instant};

/// An answer whose body is still on its way, or that waits for memory.
pub struct Whole {
    reply: Reply,
    body: Vec<u8>,
    most: usize,
    work: Work,
    /// The code of the answer where there is no other one.
    code: u16,
    /// The memory of the file, and that of the change.
    places: [Option<Place>; 2],
    /// What to do to the picture, and how much memory that takes, once that is known.
    how: Option<(Option<Change>, u64)>,
    /// Until when it waits for memory.
    pub until: Option<Instant>,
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
    /// What image_filter asks for, unless that is nothing.
    fn pictures(&self) -> Option<Rc<Pictures>> {
        let own = self.settings().image_filter.clone();
        own.filter(|own| !matches!(own.does, PictureWork::Off))
    }
    /// Whether another answer is made of the whole of one, so that a part of it is of no use.
    pub fn needs_whole(&self) -> bool {
        !self.settings().xslt_stylesheet.0.is_empty() || self.pictures().is_some()
    }
    /// Make another answer of one, where the configuration says so.
    pub fn remake(&mut self, reply: Reply) -> Result<Reply, Stop> {
        if let Some(made) = self.made.take() {
            return made.map(|()| reply).map_err(Stop::Code);
        }
        let settings = self.settings();
        let kind = self.kind.as_ref().or(reply.kind.as_ref());
        let styles = &settings.xslt_stylesheet;
        let is_styled =
            !styles.0.is_empty() && kind.is_some_and(|kind| settings.xslt_types.has(kind));
        let (work, most, code) = match self.pictures() {
            _ if is_styled => {
                let most = match settings.xslt_max_size {
                    0 => usize::MAX,
                    most => most,
                };
                (Work::Styles(styles.clone()), most, 500)
            }
            Some(own) => {
                let share = Use::Coming.share(settings.image_filter_max_memory);
                let most = (settings.image_filter_buffer as u64).min(share);
                (Work::Pictures(own), most as usize, 415)
            }
            None => return Ok(reply),
        };
        // Nobody sees the body of such a request, or it is a part of what is made whole later.
        let is_unseen = self.is_inner && !self.is_part || self.slice.is_some();
        let status = self.final_status(reply.status);
        if is_unseen || reply.is_silent || matches!(status, 101 | 304) {
            return Ok(reply);
        }
        if self.has_only_head() {
            return Ok(self.bare(&work, reply));
        }
        if reply.status == 206 && reply.theirs.is_some() {
            let text = "only a part of the response came, and nothing can be made of that";
            self.log(Level::Error, text);
            return Err(Stop::Code(code));
        }
        let whole = Whole {
            reply,
            body: Vec::new(),
            most,
            work,
            code,
            places: [None, None],
            how: None,
            until: None,
        };
        self.go_whole(Box::new(whole))
    }
    /// An answer to HEAD from another server, of which there is only the head. What a GET would
    /// bring is not known, so nothing is said of its size, its parts, and its ETag.
    fn bare(&mut self, work: &Work, mut reply: Reply) -> Reply {
        let keeps_time = match work {
            Work::Styles(_) => {
                (self.kind, reply.kind) = (None, None);
                self.settings().xslt_last_modified
            }
            Work::Pictures(own) if own.does == PictureWork::Size => {
                self.become_words(&mut reply);
                false
            }
            Work::Pictures(_) => true,
        };
        self.forget_file(&mut reply, keeps_time);
        reply
    }
    /// Wait for a part of the memory for pictures. False means that there is none yet.
    fn takes_place(&mut self, whole: &mut Whole, at: Use, size: u64) -> Result<bool, Stop> {
        let settings = self.settings();
        let share = at.share(settings.image_filter_max_memory);
        let (crews, token) = (&self.link.crews, self.link.token.get());
        let place = &mut whole.places[at as usize];
        let place = place.get_or_insert_with(|| Place::new(crews, token, at, size));
        if place.enter(share) {
            whole.until = None;
            return Ok(true);
        }
        let now = Instant::now();
        let until = *whole.until.get_or_insert(now + settings.send_timeout);
        if until > now {
            return Ok(false);
        }
        let text = "image filter: no memory within image_filter_max_memory got free in time";
        self.log(Level::Error, text);
        Err(Stop::Code(503))
    }
    /// Go as far with an answer as goes now.
    fn go_whole(&mut self, mut whole: Box<Whole>) -> Result<Reply, Stop> {
        let is_picture = matches!(whole.work, Work::Pictures(_));
        let too_large = |x: &Self, size: u64| {
            let what = if is_picture { "image filter" } else { "xslt" };
            x.log(Level::Error, &format!("{what}: too big response: {size}"));
        };
        if whole.how.is_none() {
            let most = whole.most as u64;
            let size = whole.reply.length;
            if let Some(size) = size.filter(|size| *size > most) {
                too_large(self, size);
                return Err(Stop::Code(whole.code));
            }
            if is_picture && !self.takes_place(&mut whole, Use::Coming, size.unwrap_or(most))? {
                // The server behind goes on as long as its buffers have room.
                self.absorb();
                self.whole = Some(whole);
                return Err(Stop::Wait);
            }
            if !self.gather(&mut whole)? {
                self.whole = Some(whole);
                return Err(Stop::Wait);
            }
            if whole.body.len() > whole.most {
                too_large(self, whole.body.len() as u64);
                return Err(Stop::Code(whole.code));
            }
        }
        let size = whole.body.len() as u64;
        let Work::Pictures(own) = &whole.work else {
            let Work::Styles(own) = whole.work else {
                return Err(Stop::Code(whole.code));
            };
            let made = self.restyle(&own, whole.reply, whole.body);
            return made.ok_or(Stop::Code(whole.code));
        };
        let own = Rc::clone(own);
        let (how, need) = match whole.how {
            Some(how) => how,
            None => {
                whole.body.shrink_to_fit();
                whole.places[Use::Coming as usize]
                    .iter_mut()
                    .for_each(|place| place.shrink(size));
                let how = self.change_of(&own, &whole.body);
                let how = how.ok_or(Stop::Code(whole.code))?;
                // What stays as it is goes out in the place of a change.
                let need = how.map_or(0, |how| bu_picture::need(&whole.body, &how));
                *whole.how.insert((how, need.max(size)))
            }
        };
        if need > Use::Going.share(self.settings().image_filter_max_memory) {
            let text = format!(
                "image filter: the change takes {need} bytes of memory, which is more than image_filter_max_memory has for it"
            );
            self.log(Level::Error, &text);
            return Err(Stop::Code(whole.code));
        }
        if !self.takes_place(&mut whole, Use::Going, need)? {
            self.whole = Some(whole);
            return Err(Stop::Wait);
        }
        let [_, place] = whole.places;
        let made = self.picture(&own, how, whole.reply, whole.body);
        let mut reply = made.ok_or(Stop::Code(whole.code))?;
        reply.body.place = place.map(|mut place| {
            place.shrink(reply.length.unwrap_or(0));
            place
        });
        Ok(reply)
    }
    /// Take what is here of a body, up to one byte more than it may have. False means that more of
    /// it is on its way.
    fn gather(&mut self, whole: &mut Whole) -> Result<bool, Stop> {
        let Whole {
            reply, body, most, ..
        } = whole;
        // The body never has more room than its place says, and a byte to see that it is too large.
        let end = reply.length.map_or(*most, |length| length as usize);
        let end = end.saturating_add(1);
        if let Some(slices) = &mut reply.body.slices {
            slices.settle(self);
        }
        while body.len() <= *most {
            let room = most.saturating_add(1) - body.len();
            let room = room.min(if reply.body.is_open { 1 << 16 } else { 1 << 20 });
            if body.capacity() - body.len() < room {
                let more = body.len().max(room).min(end.saturating_sub(body.len()));
                body.reserve_exact(more);
            }
            match reply.body.read(self, body, room) {
                Ok(Pulled::Some) => (),
                Ok(Pulled::Dry) => return Ok(false),
                Ok(Pulled::End) => break,
                Ok(Pulled::Broken) => return Err(Stop::Code(502)),
                Err(error) => {
                    self.log_broken(&error);
                    return Err(Stop::Code(500));
                }
            }
        }
        reply.body = Body::default();
        Ok(true)
    }
    /// Go on with an answer that waits. Nothing means that it still does.
    pub fn go_on_whole(&mut self, whole: Box<Whole>) -> Option<Outcome> {
        let (reply, made) = match self.go_whole(whole) {
            Ok(reply) => (reply, Ok(())),
            Err(Stop::Wait) => return None,
            Err(Stop::Code(code)) => (Reply::default(), Err(code)),
        };
        // This is what `remake` finds now.
        self.made = Some(made);
        Some(Outcome::Reply(reply))
    }
}
