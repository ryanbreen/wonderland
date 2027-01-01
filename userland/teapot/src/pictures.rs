//! What image_filter makes of a picture.
use crate::{
    conf::*,
    serve::{Body, Exchange, Reply},
    value::Value,
};
use bu_picture::{change, size, Change, Fit, Kind};

/// A number without a sign. One that is too large is as good as the largest one.
pub fn number(text: &[u8]) -> Option<usize> {
    let is_number = !text.is_empty() && text.iter().all(u8::is_ascii_digit);
    let digit = |sum: usize, digit: &u8| {
        let sum = sum.saturating_mul(10);
        sum.saturating_add(usize::from(digit - b'0'))
    };
    is_number.then(|| text.iter().fold(0, digit))
}

impl Exchange {
    /// Make another answer of one with a picture. Nothing means that this goes wrong.
    pub fn picture(
        &mut self,
        own: &Pictures,
        how: Option<Change>,
        mut reply: Reply,
        body: Vec<u8>,
    ) -> Option<Reply> {
        // One of another server that stays as it is can go out in part: that server did not hear
        // of the part.
        let has_ranges = reply.has_ranges && reply.theirs.is_some();
        reply.has_ranges = false;
        match (own.does, how) {
            (PictureWork::Size, _) => {
                self.forget_file(&mut reply, false);
                self.become_words(&mut reply);
                let text = match size(&body) {
                    None => "{}\r\n".into(),
                    Some((kind, width, height)) => format!(
                        "{{ \"img\" : {{ \"width\": {width}, \"height\": {height}, \"type\": \"{}\" }} }}\r\n",
                        kind.name()
                    ),
                };
                reply.length = Some(text.len() as u64);
                reply.body = Body::text(text.into());
                return Some(reply);
            }
            (_, None) => (),
            (_, Some(how)) => {
                let kind = Kind::of(&body)?;
                let new = match change(&body, &how) {
                    Ok(new) => new,
                    Err(error) => {
                        self.log(Level::Error, &format!("image filter: {}", error.0));
                        return None;
                    }
                };
                self.kind = None;
                reply.kind = Some(kind.media_type().into());
                if let Some(mut new) = new {
                    new.shrink_to_fit();
                    self.become_another(&mut reply, &mut None);
                    if let Some(etag) = reply.etag.as_mut().filter(|etag| etag.starts_with('"')) {
                        etag.insert_str(0, "W/");
                    }
                    reply.length = Some(new.len() as u64);
                    reply.body = Body::text(new);
                    return Some(reply);
                }
            }
        }
        reply.has_ranges = has_ranges;
        reply.length = Some(body.len() as u64);
        reply.body = Body::text(body);
        Some(reply)
    }
    /// The answer says in words what a picture is.
    pub fn become_words(&mut self, reply: &mut Reply) {
        self.kind = None;
        self.leave_code();
        (reply.status, reply.kind) = (200, Some(b"application/json".to_vec()));
    }
    /// What to do to a picture, if anything. Nothing at all means that it is none, or that what is
    /// asked for makes no sense.
    pub fn change_of(&mut self, own: &Pictures, body: &[u8]) -> Option<Option<Change>> {
        let kind = Kind::of(body);
        match own.does {
            PictureWork::Off | PictureWork::Size => return Some(None),
            PictureWork::Test => return kind.map(|_| None),
            PictureWork::Rotate | PictureWork::Resize | PictureWork::Crop => (),
        }
        let kind = kind?;
        let settings = self.settings();
        let mut limit = |value: &Value| match &self.expand(value)[..] {
            b"-" => Some(None),
            text => number(text).filter(|number| *number > 0).map(Some),
        };
        let fit = match own.does {
            PictureWork::Resize => Fit::Resize(limit(&own.width)?, limit(&own.height)?),
            PictureWork::Crop => Fit::Crop(limit(&own.width)?, limit(&own.height)?),
            _ => Fit::Any,
        };
        let angle = match &own.angle {
            Some(value) => number(&self.expand(value)).unwrap_or(0),
            None => 0,
        };
        if fit == Fit::Any && !matches!(angle, 90 | 180 | 270) {
            return None;
        }
        let quality = match kind {
            Kind::Jpeg => number(&self.expand(&settings.image_filter_jpeg_quality)),
            Kind::Webp => number(&self.expand(&settings.image_filter_webp_quality)),
            _ => Some(1),
        };
        let quality = quality.filter(|quality| *quality > 0)?.min(100) as u8;
        let sharpen = number(&self.expand(&settings.image_filter_sharpen)).unwrap_or(0);
        Some(Some(Change {
            fit,
            angle: u32::try_from(angle).unwrap_or(1),
            sharpen: sharpen.min(100_000) as u32,
            keeps_holes: settings.image_filter_transparency,
            is_interlaced: settings.image_filter_interlace,
            quality,
            most: match settings.image_filter_max_pixels {
                0 => u64::MAX,
                most => most as u64,
            },
        }))
    }
    /// The answer is no longer about the file that it came from, except for its time.
    pub fn forget_file(&mut self, reply: &mut Reply, keeps_time: bool) {
        self.become_another(reply, &mut None);
        reply.etag = None;
        let mut names = vec!["etag", "content-range"];
        if !keeps_time {
            reply.modified = None;
            names.push("last-modified");
        }
        if let Some(theirs) = &mut reply.theirs {
            names.iter().for_each(|name| theirs.remove(name));
        }
    }
}
