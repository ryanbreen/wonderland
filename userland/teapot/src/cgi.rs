//! What applications hear and say, whatever protocol brings it to them: the parameters and the
//! head of an answer, as the Common Gateway Interface has them (RFC 3875). Two of the protocols
//! are here as well, since they only put the parameters into one block ahead of the body: uwsgi
//! (<https://uwsgi-docs.readthedocs.io/en/latest/Protocol.html>) and SCGI
//! (<https://python.ca/scgi/protocol.txt>). The answer ends where the connection does.
use crate::{
    caching::{is_of_part, is_ours, Caching},
    conf::{Onward, Settings},
    log::shown,
    proxy::{Head, Wrong},
    serve::Exchange,
    units,
    value::{Pattern, Value},
};
use std::collections::HashMap;

/// A line of fastcgi_param, of uwsgi_param, or of scgi_param.
pub struct Param {
    pub name: Vec<u8>,
    pub value: Value,
    /// Whether an empty value goes without the whole parameter.
    pub needs_value: bool,
}
/// What a name in fastcgi_split_path_info and fastcgi_index makes of a path.
pub struct Script<'a> {
    pub index: Option<&'a [u8]>,
    pub split: Option<&'a Pattern>,
}
impl Script<'_> {
    /// The values of $fastcgi_script_name and $fastcgi_path_info.
    pub fn of(&self, path: &[u8]) -> (Vec<u8>, Vec<u8>) {
        if let Some(groups) = self.split.and_then(|split| split.captures(path)) {
            let group = |number: usize| {
                let place = groups.get(number).cloned().flatten();
                place.map(|place| path[place].to_vec()).unwrap_or_default()
            };
            return (group(1), group(2));
        }
        let index = self.index.filter(|_| path.ends_with(b"/"));
        ([path, index.unwrap_or_default()].concat(), Vec::new())
    }
}

impl Head {
    /// Read the head of an answer as a program of CGI writes it (RFC 3875 section 6), if all of
    /// it is there, and say how many bytes it has. One for uwsgi or SCGI may have the status line
    /// of a server in place of a Status field.
    pub fn of_cgi(input: &[u8], may_have_line: bool) -> Result<Option<(Self, usize)>, Wrong> {
        let mut first = None;
        let mut head = Self {
            is_of_program: true,
            // Only the records of FastCGI let a connection go on.
            closes: true,
            ..Self::default()
        };
        let mut at = 0;
        loop {
            let Some(size) = input[at..].iter().position(|byte| *byte == b'\n') else {
                return Ok(None);
            };
            let line = &input[at..at + size];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            // Some programs begin as if they were servers.
            let is_status_line = at == 0 && line.starts_with(b"HTTP/");
            at += size + 1;
            if line.is_empty() {
                break;
            }
            match is_status_line {
                true if may_have_line => first = Self::of_line(line),
                true => (),
                false => head.line(line)?,
            }
        }
        // The body has a frame of its own, or ends with the connection.
        (head.is_chunked, head.closes) = (false, true);
        let status = head.field("status").map(<[u8]>::to_vec);
        (head.status, head.reason) = match status {
            _ if first.is_some() => first.unwrap_or_default(),
            None if head.field("location").is_some() => (302, Vec::new()),
            None => (200, Vec::new()),
            Some(text) => {
                let code = text.split_at_checked(3).and_then(|(code, reason)| {
                    let code = units::number(code)?;
                    let is_right = matches!(reason.first(), None | Some(b' '));
                    // An interim answer cannot come this way, since only one head does.
                    (is_right && code >= 200).then(|| (code as u16, reason.trim_ascii()))
                });
                let (code, reason) = code
                    .ok_or_else(|| format!("upstream sent invalid status \"{}\"", shown(&text)))?;
                (code, reason.into())
            }
        };
        if head.reason.is_empty() {
            head.reason = crate::pages::reason(head.status).into();
        }
        Ok(Some((head, at)))
    }
}

/// The name of the parameter for a field of a request: RFC 3875 section 4.1.18.
fn param_of(lower: &[u8]) -> Vec<u8> {
    let plain = |byte: &u8| match byte {
        b'-' => b'_',
        byte => byte.to_ascii_uppercase(),
    };
    b"HTTP_"
        .iter()
        .copied()
        .chain(lower.iter().map(plain))
        .collect()
}

type Params = Vec<(Vec<u8>, Vec<u8>)>;

impl Exchange {
    /// What an application hears of the request.
    pub fn params(&mut self, onward: &Onward, cache: Option<&Caching>) -> Params {
        let mut params = Params::new();
        for param in onward.param.iter() {
            let value = self.expand(&param.value);
            // An empty value takes a field of the client away.
            let needs_value = param.needs_value || param.name.starts_with(b"HTTP_");
            if !(needs_value && value.is_empty()) {
                params.push((param.name.clone(), value));
            }
        }
        let own: Vec<&[u8]> = onward.param.iter().map(|own| &own.name[..]).collect();
        // Fields of one name make one parameter. A request can have thousands of them.
        let mut places: HashMap<Vec<u8>, usize> = HashMap::new();
        for (name, value) in cache.map(|own| own.questions(self)).unwrap_or_default() {
            let name = param_of(name);
            if !own.contains(&&name[..]) {
                params.push((name, value.into()));
            }
        }
        let needs_whole = self.needs_whole();
        if onward.pass_request_headers {
            for (name, value) in self.request.fields() {
                // HTTP_PROXY is how many programs learn of a proxy for their own requests, and no
                // client has a say in that.
                if name == b"proxy"
                    || cache.is_some() && is_ours(name)
                    || needs_whole && is_of_part(name)
                {
                    continue;
                }
                let by: &[u8] = if name == b"cookie" { b"; " } else { b", " };
                let name = param_of(name);
                if own.contains(&&name[..]) {
                    continue;
                }
                match places.get(&name) {
                    Some(place) => params[*place].1.extend([by, value].concat()),
                    None => {
                        places.insert(name.clone(), params.len());
                        params.push((name, value.into()));
                    }
                }
            }
        }
        params
    }
    /// All that goes to an application of uwsgi before the body of the request, if there is one, of
    /// so many bytes. The error is the size of a block that is too large for the protocol.
    pub fn uwsgi_head(
        &mut self,
        settings: &Settings,
        cache: Option<&Caching>,
        size: Option<u64>,
    ) -> Result<Vec<u8>, usize> {
        let mut params = self.params(&settings.uwsgi, cache);
        // The application waits for as many bytes as this says, also where the body stays here.
        for (name, value) in &mut params {
            if name == b"CONTENT_LENGTH" && !value.is_empty() {
                *value = size.map_or_else(Vec::new, |size| size.to_string().into());
            }
        }
        uwsgi(
            (settings.uwsgi_modifier1, settings.uwsgi_modifier2),
            &params,
            &settings.uwsgi_string,
        )
    }
    /// The same for SCGI, with a body of so many bytes.
    pub fn scgi_head(&mut self, onward: &Onward, cache: Option<&Caching>, size: u64) -> Vec<u8> {
        scgi(&self.params(onward, cache), size)
    }
}

/// A block of parameters as uwsgi has it: a head of four bytes, and each name and each value
/// behind its size, and then the text of uwsgi_string as it is. All numbers have the lowest byte
/// first.
fn uwsgi(modifiers: (u8, u8), params: &Params, text: &[u8]) -> Result<Vec<u8>, usize> {
    let words = || params.iter().flat_map(|(name, value)| [name, value]);
    let size = words().map(|word| 2 + word.len()).sum::<usize>() + text.len();
    let count = u16::try_from(size).map_err(|_| size)?;
    let [low, high] = count.to_le_bytes();
    let mut out = Vec::with_capacity(4 + size);
    out.extend([modifiers.0, low, high, modifiers.1]);
    for word in words() {
        out.extend((word.len() as u16).to_le_bytes());
        out.extend(word);
    }
    out.extend(text);
    Ok(out)
}
/// A block of parameters as SCGI has it: a netstring of names and values, each with a zero byte
/// behind it. The size of the body comes first, and no name may come twice.
fn scgi(params: &Params, size: u64) -> Vec<u8> {
    const SIZE: &[u8] = b"CONTENT_LENGTH";
    let mut block = [SIZE, b"\0", size.to_string().as_bytes(), b"\0"].concat();
    // Of two lines for one name, the last one counts.
    let last: HashMap<_, _> = params.iter().map(|(name, value)| (name, value)).collect();
    let is_last = |(name, value): &&(Vec<u8>, Vec<u8>)| {
        name != SIZE && last.get(name).is_some_and(|own| std::ptr::eq(*own, value))
    };
    for (name, value) in params.iter().filter(is_last) {
        for word in [name, value] {
            // A zero byte in a value would end it, and begin a parameter of its own.
            block.extend(
                word.iter()
                    .map(|byte| if *byte == 0 { b' ' } else { *byte }),
            );
            block.push(0);
        }
    }
    [block.len().to_string().as_bytes(), b":", &block, b","].concat()
}

#[test]
fn blocks_of_parameters() {
    let pair = |name: &str, value: &str| (name.as_bytes().to_vec(), value.as_bytes().to_vec());
    let params = vec![pair("A", "bc"), pair("CONTENT_LENGTH", "9"), pair("D", "")];
    // The example of the description of SCGI has this form.
    assert_eq!(scgi(&params, 27), b"26:CONTENT_LENGTH\027\0A\0bc\0D\0\0,");
    let twice = vec![pair("A", "b"), pair("D", "e"), pair("A", "c")];
    assert_eq!(scgi(&twice, 0), b"25:CONTENT_LENGTH\00\0D\0e\0A\0c\0,");
    let out = uwsgi((5, 7), &vec![pair("A", "bc"), pair("D", "")], b"").unwrap();
    assert_eq!(out, b"\x05\x0c\0\x07\x01\0A\x02\0bc\x01\0D\0\0");
    let whole = |size: usize| uwsgi((0, 0), &vec![(vec![b'n'], vec![b'v'; size - 5])], b"");
    assert_eq!(whole(65535).unwrap()[..4], [0, 255, 255, 0]);
    assert_eq!(whole(65536), Err(65536));
}
#[test]
fn heads_of_programs() {
    let read = |text: &str| Head::of_cgi(text.as_bytes(), false);
    let status = |text: &str| {
        let (head, _) = read(text).unwrap().unwrap();
        (head.status, String::from_utf8(head.reason).unwrap())
    };
    assert_eq!(status("\r\n"), (200, "OK".into()));
    assert_eq!(
        status("Location: /a\n\n"),
        (302, "Moved Temporarily".into())
    );
    assert_eq!(
        status("Location: /a\nStatus: 201 New one\n\n"),
        (201, "New one".into())
    );
    assert_eq!(
        status("HTTP/1.1 500 X\nTransfer-Encoding: chunked\n\n"),
        (200, "OK".into())
    );
    assert_eq!(read("Status: 200\n"), Ok(None));
    for bad in [
        "Status: 99\n\n",
        "Status: 101 a\n\n",
        "Status: 2000\n\n",
        "Status:\n\n",
        "text\n\n",
    ] {
        assert!(read(bad).is_err(), "{bad:?}");
    }
    // Where a status line counts, it does so ahead of the field, unless it does not hold.
    let status = |text: &str| {
        let (head, _) = Head::of_cgi(text.as_bytes(), true).unwrap().unwrap();
        (head.status, String::from_utf8(head.reason).unwrap())
    };
    let line = "HTTP/1.1 201 Made\r\nStatus: 404\r\n\r\n";
    assert_eq!(status(line), (201, "Made".into()));
    assert_eq!(
        status("HTTP/1.1 99 x\nStatus: 404 No\n\n"),
        (404, "No".into())
    );
    assert_eq!(status("HTTP/1.1 abc\n\n"), (200, "OK".into()));
}
