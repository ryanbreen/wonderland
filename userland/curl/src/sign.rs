//! Requests signed for --aws-sigv4, by version 4 of the signatures that Amazon
//! publishes for its services. The signature covers the method, the path, the
//! query, the fields of -H, and a digest of the body.
use super::{door::Pass, options::Options, request::host, split, trace, Error, Payload, Result};
use bu_http::{
    h2,
    url::{decode, Url},
};
use bu_mac::{digest, hex, hmac};
use bu_time::{Timestamp, Zone};

/// Who signs, for what, and where.
struct Scope {
    /// The two names of the option. One is in the kind of the signature, and
    /// the other in the names of the fields.
    maker: String,
    field: String,
    region: String,
    service: String,
}
impl Scope {
    /// The option is NAME[:NAME[:REGION[:SERVICE]]]. The host has the parts
    /// that are missing, as in SERVICE.REGION.example.com.
    fn new(option: &[u8], host: &[u8]) -> Result<Self> {
        /// The reference takes no longer names.
        const MOST: usize = 64;
        let text = |word: &[u8]| String::from_utf8_lossy(word).into_owned();
        let option = if option.is_empty() {
            b"aws:amz"
        } else {
            option
        };
        // The first bad part ends the list.
        let good = |word: &&[u8]| (1..=MOST).contains(&word.len());
        let mut parts = option.split(|b| *b == b':').take_while(good);
        let Some(maker) = parts.next() else {
            return Err((43, "first aws-sigv4 provider cannot be empty"));
        };
        let field = parts.next().unwrap_or(maker);
        let (region, service) = (parts.next(), parts.next());
        let mut names = host.split(|b| *b == b'.');
        // The last word of a host has no dot after it, and is no name here.
        let last = host.iter().filter(|b| **b == b'.').count();
        let mut names = names.by_ref().take(last);
        let first = names.next().filter(good);
        let service = match service {
            Some(service) => text(service),
            None => {
                let service =
                    first.ok_or((3, "aws-sigv4: service missing in parameters and hostname"))?;
                let service = text(service);
                trace::info(&format!("aws_sigv4: picked service {service} from host"));
                service
            }
        };
        let region = match region {
            Some(region) => text(region),
            None => {
                let region = names
                    .next()
                    .filter(good)
                    .ok_or((3, "aws-sigv4: region missing in parameters and hostname"))?;
                let region = text(region);
                trace::info(&format!("aws_sigv4: picked region {region} from host"));
                region
            }
        };
        Ok(Self {
            maker: text(maker),
            field: text(field).to_ascii_lowercase(),
            region,
            service,
        })
    }
}

/// Text with %XX for all but the characters that need none, and those of
/// `stays`.
fn escape(text: &[u8], stays: &[u8]) -> String {
    let mut out = String::new();
    for &byte in text {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) || stays.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out += &format!("%{byte:02X}");
        }
    }
    out
}

/// The query with its pairs in order, in one spelling.
fn query(text: &[u8]) -> Result<String> {
    /// The reference takes fewer pairs than this.
    const MOST: usize = 128;
    let same = |text: &[u8]| {
        let spaces = text.iter().map(|b| if *b == b'+' { b' ' } else { *b });
        let spaces: Vec<_> = spaces.collect();
        escape(&decode(&spaces), b"")
    };
    let pairs = text.split(|b| *b == b'&').filter(|pair| !pair.is_empty());
    let mut pairs: Vec<_> = pairs
        .map(|pair| {
            let (name, value) = split(pair, b'=');
            // A pair without a name counts as a name.
            (same(if name.is_empty() { pair } else { name }), same(value))
        })
        .collect();
    if pairs.len() >= MOST {
        return Err((100, "HTTP request too large"));
    }
    pairs.sort();
    let pairs: Vec<_> = pairs.iter().map(|(n, v)| format!("{n}={v}")).collect();
    Ok(pairs.join("&"))
}

/// The name of a field in small letters, and its value, without blanks around
/// it. A name with a semicolon after it stands for an empty value.
fn field(row: &[u8]) -> Option<(Vec<u8>, &[u8], bool)> {
    let given = row.contains(&b':');
    let (name, value) = if given {
        split(row, b':')
    } else {
        (row.strip_suffix(b";")?, &b""[..])
    };
    Some((name.to_ascii_lowercase(), value.trim_ascii(), given))
}
/// A value with one space for each run of blanks.
fn short(value: &[u8]) -> Vec<u8> {
    let words = value.split(u8::is_ascii_whitespace);
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    words.join(&b' ')
}

/// Which fields of -H the request has in the end.
type Goes<'a> = &'a dyn Fn(&[u8], &[u8]) -> bool;
/// What a request needs to carry the signature of `user` and `secret`. `tag` is
/// the one of --etag-compare.
pub(crate) fn pass(
    opts: &Options,
    (url, goes): (&Url, Goes),
    (user, secret): (&[u8], &[u8]),
    verb: &[u8],
    body: Option<&Payload>,
    tag: Option<&[u8]>,
    now: i64,
) -> Result<Pass> {
    let mut given: Vec<_> = opts.headers.iter().filter_map(|row| field(row)).collect();
    given.retain(|(name, value, _)| goes(name, value));
    // The reference takes these for fields of the user.
    if opts.has("json") {
        for name in [&b"content-type"[..], b"accept"] {
            if !given.iter().any(|(own, ..)| own == name) {
                given.push((name.to_vec(), b"application/json", true));
            }
        }
    }
    given.extend(tag.map(|tag| (b"if-none-match".to_vec(), tag, true)));
    let find = |name: &str| given.iter().find(|(own, ..)| own == name.as_bytes());
    if find("authorization").is_some() {
        return Ok(Pass::default());
    }
    if opts.has("path-as-is") {
        return Err((43, "Cannot use sigv4 authentication with path-as-is flag"));
    }
    let option = opts.get("aws-sigv4").unwrap_or_default();
    let scope = Scope::new(option, &url.host)?;
    let mut fields: Vec<(Vec<u8>, Vec<u8>)> = given
        .iter()
        .filter(|(_, value, given)| !value.is_empty() || !given)
        .map(|(name, value, _)| (name.clone(), short(value)))
        .collect();
    if find("host").is_none() {
        fields.push((b"host".to_vec(), host(url).to_vec()));
    }
    let mut more = Vec::new();

    let date = format!("x-{}-date", scope.field);
    let time = match find(&date).or_else(|| find("date")) {
        Some((.., false)) => return Err((27, "Out of memory")),
        // The reference signs without a date when it cannot read one.
        Some((_, value, _)) if value.len() != 16 => String::new(),
        Some((_, value, _)) => String::from_utf8_lossy(value).into_owned(),
        None => {
            let wrong = |_| -> Error { (43, "A libcurl function was given a bad argument") };
            let now = Timestamp::new(now, 0).map_err(wrong)?;
            let time = Zone::utc().format(now, "%Y%m%dT%H%M%SZ").map_err(wrong)?;
            let mut name = scope.field.clone();
            if let Some(first) = name.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            fields.push((date.into_bytes(), time.clone().into_bytes()));
            more.push((
                format!("X-{name}-Date").into_bytes(),
                time.clone().into_bytes(),
            ));
            time
        }
    };

    // A file or a form goes out unread, and S3 lets the signature say so.
    let store = scope.maker.eq_ignore_ascii_case("aws") && scope.service.eq_ignore_ascii_case("s3");
    let plain = |kind: &[u8]| !kind.starts_with(b"multipart/");
    let known = body.is_none_or(|body| match &body.kind {
        Some(kind) => plain(kind),
        None => body.sized && body.bytes.is_empty(),
    });
    let hash = format!("x-{}-content-sha256", scope.field);
    let sum = match find(&hash) {
        Some((_, value, true)) => value.to_vec(),
        _ if store && !known => b"UNSIGNED-PAYLOAD".to_vec(),
        _ => {
            let bytes = body.filter(|_| known).map(|body| &body.bytes[..]);
            hex(&digest("sha256", &[bytes.unwrap_or_default()])).into_bytes()
        }
    };
    if store && find(&hash).is_none() {
        fields.push((hash.clone().into_bytes(), sum.clone()));
        more.push((hash.into_bytes(), sum.clone()));
    }

    // Fields of one name become one, in the order that the user gave.
    fields.sort_by(|(one, _), (two, _)| one.cmp(two));
    let mut names: Vec<&[u8]> = Vec::new();
    let mut lines = Vec::new();
    for (name, value) in &fields {
        if names.last() == Some(&&name[..]) {
            lines.extend(b",");
        } else {
            if !names.is_empty() {
                lines.extend(b"\n");
            }
            lines.extend([&name[..], b":"].concat());
            names.push(name);
        }
        lines.extend(value);
    }
    let names = names.join(&b';');
    // The server sees the target of --request-target, though the reference
    // signs the one of the URL.
    let target = opts.get("request-target").unwrap_or(&url.target);
    let target = h2::parts(target).1;
    let (path, own) = split(&target, b'?');
    let path = if ["s3", "s3-express", "s3-outposts"].contains(&&scope.service[..]) {
        String::from_utf8_lossy(path).into_owned()
    } else {
        escape(path, b"/")
    };
    let query = query(own)?;
    let request = [
        verb,
        path.as_bytes(),
        query.as_bytes(),
        &lines,
        b"",
        &names,
        &sum,
    ];
    let request = request.join(&b'\n');
    let show = |what: &str, text: &[u8]| {
        let text = String::from_utf8_lossy(text);
        trace::info(&format!("aws_sigv4: {what} (enclosed in []) - [{text}]"));
    };
    show("Canonical request", &request);

    let kind = format!("{}4", scope.maker.to_ascii_uppercase());
    let last = format!("{}4_request", scope.maker.to_ascii_lowercase());
    let day = time.get(..8).unwrap_or_default();
    let place = [day, &scope.region, &scope.service, &last];
    let text = [
        format!("{kind}-HMAC-SHA256"),
        time.clone(),
        place.join("/"),
        hex(&digest("sha256", &[&request])),
    ];
    let text = text.join("\n");
    show("String to sign", text.as_bytes());
    let key = [kind.as_bytes(), secret].concat();
    let key = place
        .iter()
        .fold(key, |key, part| hmac("sha256", &key, &[part.as_bytes()]));
    let sum = hex(&hmac("sha256", &key, &[text.as_bytes()]));
    trace::info(&format!("aws_sigv4: Signature - {sum}"));
    trace::info(&format!(
        "Server auth using AWS_SIGV4 with user '{}'",
        String::from_utf8_lossy(user)
    ));
    let mut value = format!("{kind}-HMAC-SHA256 Credential=").into_bytes();
    value.extend(user);
    value.extend(format!("/{}, SignedHeaders=", place.join("/")).bytes());
    value.extend(names);
    value.extend(format!(", Signature={sum}").bytes());
    Ok(Pass {
        field: Some(value),
        more,
        ..Pass::default()
    })
}

/// What the reference makes of a host and of a query.
#[test]
fn parts_come_from_the_host() {
    let scope = |option: &str, host: &str| {
        Scope::new(option.as_bytes(), host.as_bytes())
            .map(|s| [s.maker, s.field, s.region, s.service].join(" "))
            .map_err(|error| error.0)
    };
    let long = "p".repeat(65);
    for (option, host, want) in [
        ("", "svc.reg.example.com", Ok("aws amz reg svc")),
        ("Aws", "svc.reg.example.com", Ok("Aws aws reg svc")),
        ("a:b:c:d:e", "h", Ok("a b c d")),
        ("a:b:c", "svc.x", Ok("a b c svc")),
        ("a:b::d", "s.r.c", Ok("a b r s")),
        ("a:b", "s.r", Err(3)),
        ("a:b", "s..r", Err(3)),
        ("a:b", ".r.c", Err(3)),
        (&format!("a:{long}:c:d"), "s.r.c", Ok("a a r s")),
        (&long, "s.r.c", Err(43)),
        (":b:c:d", "s.r.c", Err(43)),
    ] {
        let want = want.map(str::to_owned);
        assert_eq!(scope(option, host), want, "{option} {host}");
    }
}
#[test]
fn queries_have_one_form() {
    for (text, want) in [
        ("b=2&a=1&&a", "a=&a=1&b=2"),
        ("a=%2f+%zz&A=b=c", "A=b%3Dc&a=%2F%20%25zz"),
        ("a-b=1&a=2&a.b=3", "a=2&a-b=1&a.b=3"),
        ("a=1&=&=b=c", "%3D=&%3Db%3Dc=b%3Dc&a=1"),
    ] {
        assert_eq!(query(text.as_bytes()).as_deref(), Ok(want), "{text}");
    }
    assert!(query("a&".repeat(127).as_bytes()).is_ok());
    assert!(query("a&".repeat(128).as_bytes()).is_err());
}
