//! The pages of the server itself, and the words for its codes.
use crate::{
    conf::Tokens,
    serve::{Exchange, Reply},
};

/// The words behind a code in the first line of an answer. A code without any has none.
pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Moved Temporarily",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Time-out",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Request Entity Too Large",
        414 => "Request-URI Too Large",
        415 => "Unsupported Media Type",
        416 => "Requested Range Not Satisfiable",
        421 => "Misdirected Request",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Temporarily Unavailable",
        504 => "Gateway Time-out",
        505 => "HTTP Version Not Supported",
        507 => "Insufficient Storage",
        _ => "",
    }
}

/// The name of the server, as server_tokens has it.
pub fn server(tokens: Tokens) -> &'static str {
    match tokens {
        Tokens::Off => crate::NAME,
        Tokens::On | Tokens::Build => crate::SERVER,
    }
}

/// The page that goes on to an address by itself.
pub fn refresh(to: &[u8]) -> Reply {
    let mut page = b"<html><head><meta http-equiv=\"Refresh\" content=\"0; URL=".to_vec();
    for byte in to {
        match byte {
            b'"' => page.extend(b"%22"),
            b'<' => page.extend(b"%3C"),
            b'>' => page.extend(b"%3E"),
            byte => page.push(*byte),
        }
    }
    page.extend(b"\"></head><body></body></html>\r\n");
    Reply::text(200, Some(b"text/html".into()), page)
}

/// The page of a code, or an answer without one.
pub fn standard(x: &Exchange, code: u16) -> Reply {
    // A bad request for a reason of its own says so in its page.
    let (status, title, note) = match code {
        494 => (400, "Request Header Or Cookie Too Large", true),
        495 => (400, "The SSL certificate error", true),
        496 => (400, "No required SSL certificate was sent", true),
        497 => (400, "The plain HTTP request was sent to HTTPS port", true),
        302 => (302, "Found", false),
        401 => (401, "Authorization Required", false),
        code => (code, reason(code), false),
    };
    if title.is_empty() {
        return Reply {
            status,
            length: Some(0),
            ..Reply::default()
        };
    }
    let settings = x.settings();
    let head = match note {
        true => format!("<h1>400 Bad Request</h1></center>\r\n<center>{title}</center>"),
        false => format!("<h1>{status} {title}</h1></center>"),
    };
    let mut page = format!(
        "<html>\r\n<head><title>{status} {title}</title></head>\r\n<body>\r\n\
         <center>{head}\r\n<hr><center>{}</center>\r\n</body>\r\n</html>\r\n",
        server(settings.server_tokens)
    );
    if settings.msie_padding && status >= 400 {
        // These show a page of their own for a short one.
        let agent = x.request.field("user-agent").unwrap_or_default();
        let has = |name: &[u8]| agent.windows(name.len()).any(|part| part == name);
        if has(b"MSIE ") || has(b"Chrome/") {
            let line = "<!-- a padding to disable MSIE and Chrome friendly error page -->\r\n";
            page += &line.repeat(6);
        }
    }
    Reply::text(status, Some(b"text/html".into()), page.into())
}
