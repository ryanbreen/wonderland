//! The directives of ngx_http_image_filter_module.
use super::*;
use crate::pictures::number;

/// More lines of the same block come together, so that one can turn a picture and another one make
/// it smaller.
pub fn filter(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let wrong = |word: &[u8]| Err(format!("invalid parameter \"{}\"", text(word)).into());
    let does = match (&words[0][..], words.len()) {
        (b"off", 1) => PictureWork::Off,
        (b"test", 1) => PictureWork::Test,
        (b"size", 1) => PictureWork::Size,
        (b"rotate", 2) => PictureWork::Rotate,
        (b"resize", 3) => PictureWork::Resize,
        (b"crop", 3) => PictureWork::Crop,
        (word, _) => return wrong(word),
    };
    let mut values = Vec::new();
    for word in &words[1..] {
        let value = Value::parse(word, &mut reader.names)?;
        let is_right = |word: &[u8]| match does {
            PictureWork::Rotate => matches!(word, b"90" | b"180" | b"270"),
            _ => word == b"-" || number(word).is_some_and(|number| number > 0),
        };
        if value.plain().is_some_and(|word| !is_right(word)) {
            return wrong(word);
        }
        values.push(value);
    }
    let mut own = match &reader.said().image_filter {
        Some(Some(own)) => (**own).clone(),
        _ => Pictures::default(),
    };
    let mut values = values.into_iter();
    match does {
        PictureWork::Rotate => {
            own.angle = values.next();
            // The angle goes with what another line asks for.
            if !matches!(own.does, PictureWork::Resize | PictureWork::Crop) {
                own.does = does;
            }
        }
        _ => {
            own.does = does;
            own.width = values.next().unwrap_or_default();
            own.height = values.next().unwrap_or_default();
        }
    }
    reader.said().image_filter = Some(Some(Rc::new(own)));
    Ok(())
}
/// A quality, or how much to sharpen. The last one of a block counts.
pub fn value(
    reader: &mut Reader<'_>,
    words: Words<'_>,
    is_quality: bool,
    slot: Slot<Value>,
) -> Outcome {
    let value = Value::parse(&words[0], &mut reader.names)?;
    let is_right = |word: &[u8]| number(word).is_some_and(|number| number > 0);
    if is_quality && value.plain().is_some_and(|word| !is_right(word)) {
        return Err(format!("invalid value \"{}\"", text(&words[0])).into());
    }
    *slot(reader.said()) = Some(value);
    Ok(())
}
