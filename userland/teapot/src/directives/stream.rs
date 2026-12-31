//! The directives of ngx_stream_core_module and of the modules that only a stream block has.
use super::*;
use crate::proxy::{has_variables, To, Url};

/// The protocols that a server speaks inside of TLS, the one that it likes best first.
pub fn protocols(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    if let Some(word) = words
        .iter()
        .find(|word| word.is_empty() || word.len() > 255)
    {
        return Err(format!("invalid ALPN protocol \"{}\"", text(word)).into());
    }
    let slot = &mut reader.said().stream.ssl_alpn;
    put(slot, "ssl_alpn", Rc::new(words.to_vec()))
}

/// The last one of all that say what a server does counts.
fn does(reader: &mut Reader<'_>, content: Content) -> Outcome {
    reader.nodes[reader.at].content = Some(content);
    Ok(())
}
pub fn proxy_pass(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    if matches!(reader.nodes[reader.at].content, Some(Content::Proxy(_))) {
        return Err(duplicate("proxy_pass").into());
    }
    let word = &words[0];
    let value = Value::parse(word, &mut reader.names)?;
    let to = match has_variables(&value) {
        true => To::Open(value),
        false => {
            let url = Url::of_program(word)?;
            proxy::want(reader, source, url, Protocol::Http)
        }
    };
    does(reader, Content::Proxy(to))
}
pub fn give_back(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    if matches!(reader.nodes[reader.at].content, Some(Content::Return(_))) {
        return Err(duplicate("return").into());
    }
    let value = Value::parse(&words[0], &mut reader.names)?;
    does(reader, Content::Return(value))
}
pub fn pass(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    if matches!(reader.nodes[reader.at].content, Some(Content::Pass(_))) {
        return Err(duplicate("pass").into());
    }
    let word = &words[0];
    let value = Value::parse(word, &mut reader.names)?;
    if !has_variables(&value) {
        let url = Url::of_program(word).ok();
        // A number alone is a port, and says nothing of an address.
        let url = url.filter(|url| !url.host.iter().all(u8::is_ascii_digit));
        let url = url.filter(|url| url.addresses(true).is_some());
        let url = url.ok_or("\"pass\" directive has no addresses")?;
        if url.port.is_none() && !url.is_local() {
            return Err("\"pass\" directive has no port".into());
        }
    }
    does(reader, Content::Pass(value))
}

/// The size of the buffers for what goes through. Memory here is as large as what there is to
/// pass on, so that it only has to be a size.
pub fn buffer(reader: &mut Reader<'_>, name: &str, words: Words<'_>) -> Outcome {
    let size = units::size(&words[0]).ok_or_else(|| invalid(name))?;
    put(&mut reader.said().proxy.buffer_size, name, size as usize)
}
pub fn old_buffer(
    reader: &mut Reader<'_>,
    source: &Source,
    name: &str,
    words: Words<'_>,
) -> Outcome {
    let text = format!(
        "the \"{name}\" directive is deprecated, use the \"proxy_buffer_size\" directive instead"
    );
    reader.warn(source, &text);
    buffer(reader, name, words)
}

impl Reader<'_> {
    /// Look at a server of a stream block once all of it is there.
    pub fn end_stream_server(&mut self, node: usize, number: usize) -> Outcome {
        let place = &self.servers[number].place;
        let fail = |what: &str| {
            let text = format!("no {what} for server{place}");
            Err(Fault::Placed(Level::Emerg, text))
        };
        if !self.listens(number) {
            return fail("\"listen\" is defined");
        }
        if self.nodes[node].content.is_none() {
            return fail("handler");
        }
        Ok(())
    }
}
