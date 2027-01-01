//! The directives of ngx_http_xslt_module.
use super::*;
use crate::styles::{small_file, Beside, DEPTH};
use bu_xslt::{Entities, Limits, Sheet};

/// Style sheets of the same block come one after the other. They are read here, with what they
/// include, and not again for each request.
pub fn stylesheet(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let path = reader.path(&words[0], false);
    let shown = text(&path).into_owned();
    let wrong = |why: String| format!("the style sheet \"{shown}\" failed: {why}");
    let name = std::str::from_utf8(&path).map_err(|_| wrong("its name is no text".into()))?;
    let bytes = small_file(&path).map_err(wrong)?;
    let limits = Limits {
        memory: 1 << 28,
        depth: DEPTH,
        time: Duration::from_secs(60),
    };
    let beside = Beside::default();
    let sheet = Sheet::read(&bytes, name, &beside, &limits).map_err(|fault| wrong(fault.0))?;
    for doubt in beside.0.into_inner() {
        reader.warn(source, &doubt);
    }
    let mut params = Vec::new();
    for word in &words[1..] {
        params.push(Value::parse(word, &mut reader.names)?);
    }
    let mut own = match &reader.said().xslt_stylesheet {
        Some(own) => own.0.clone(),
        None => Vec::new(),
    };
    own.push(Style {
        sheet: Rc::new(sheet),
        shown,
        params,
    });
    reader.said().xslt_stylesheet = Some(Rc::new(Styles(own)));
    Ok(())
}
pub fn param(reader: &mut Reader<'_>, words: Words<'_>, is_text: bool) -> Outcome {
    let name = String::from_utf8(words[0].clone());
    let name = name.map_err(|_| format!("invalid parameter name \"{}\"", text(&words[0])))?;
    let value = Value::parse(&words[1], &mut reader.names)?;
    let mut own = match &reader.said().xslt_params {
        Some(own) => own.to_vec(),
        None => Vec::new(),
    };
    own.push(StyleParam {
        name,
        value,
        is_text,
    });
    reader.said().xslt_params = Some(Rc::new(own));
    Ok(())
}
pub fn entities(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let path = reader.path(&words[0], false);
    let wrong = |why: String| format!("the entities in \"{}\" failed: {why}", text(&path));
    let bytes = small_file(&path).map_err(wrong)?;
    let own = Entities::new(&bytes).map_err(|fault| wrong(fault.0))?;
    put(
        &mut reader.said().xml_entities,
        "xml_entities",
        Some(Rc::new(own)),
    )
}
/// The folder of the files that document() may read.
pub fn documents(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let folder = (words[0] != b"off").then(|| {
        let path = reader.path(&words[0], false);
        Rc::new(OsStr::from_bytes(&path).into())
    });
    put(&mut reader.said().xslt_documents, "xslt_documents", folder)
}
