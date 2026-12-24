//! The TLS 1.2 handshake (RFC 5246 section 7.3) with ephemeral keys on a
//! curve (RFC 8422) and the extended master secret (RFC 7627).
use super::cert::Judge;
use super::client::allows;
use super::hello::{chosen, Reply, Secrets, SCHEMES};
use super::*;

/// RFC 5246 section 7.1.
const CHANGE: [u8; 6] = [20, 3, 3, 0, 1, 1];
pub(super) const DONE: usize = 12;

/// The keys of each direction, the protocol that the server chose, and the
/// public key of its certificate.
pub(super) struct Agreed {
    pub(super) tx: Traffic,
    pub(super) rx: Traffic,
    pub(super) protocol: Option<Vec<u8>>,
    pub(super) key: Vec<u8>,
}

/// The master secret: from the transcript through ClientKeyExchange when both
/// sides know RFC 7627, or from the two random values (RFC 5246 section 8.1).
pub(super) fn master(
    bits: usize,
    shared: &[u8],
    log: Option<&[u8]>,
    client: &[u8],
    server: &[u8],
) -> Vec<u8> {
    match log {
        Some(log) => prf(
            bits,
            shared,
            b"extended master secret",
            &hash(bits, log),
            48,
        ),
        None => prf(
            bits,
            shared,
            b"master secret",
            &[client, server].concat(),
            48,
        ),
    }
}
/// The verify_data of a Finished message (RFC 5246 section 7.4.9).
pub(super) fn finished(bits: usize, master: &[u8], who: &str, log: &[u8]) -> Vec<u8> {
    let name = format!("{who} finished");
    prf(bits, master, name.as_bytes(), &hash(bits, log), DONE)
}

/// Finish a handshake whose ServerHello, the last message of the log, chose
/// TLS 1.2. `random` is the client's.
pub(super) fn handshake(
    stream: &mut (impl Read + Write),
    hs: &mut Handshake,
    (reply, random): (&Reply, &[u8; 32]),
    secrets: &Secrets,
    host: &[u8],
    settings: &Settings,
    judge: Judge,
) -> io::Result<Agreed> {
    hs.older = true;
    let (suite, curve) = reply.older_suite()?;
    let mut protocol = None;
    let mut extended = false;
    let mut guarded = false;
    for &(kind, value) in &reply.extensions {
        match kind {
            0 if value.is_empty() => {}
            11 => {
                let mut value = value;
                ensure(vector(&mut value, 1)?.contains(&0) && value.is_empty())?;
            }
            16 => protocol = Some(chosen(value, settings.protocols)?),
            23 if value.is_empty() => extended = true,
            0xff01 if value == [0] => guarded = true,
            _ => return Err(invalid("unexpected ServerHello extension")),
        }
    }
    if !guarded {
        // RFC 5746 section 4.1: without it, this handshake could continue
        // one that someone else began.
        return Err(invalid("the server lacks secure renegotiation"));
    }

    let certs = hs.next(stream, None, 11)?;
    let chain = chain(&certs[4..], false)?;
    hs.log.extend(certs);
    let exchange = hs.next(stream, None, 12)?;
    let mut body = &exchange[4..];
    let whole = body;
    ensure(number(&mut body, 1)? == 3)?;
    let group = number(&mut body, 2)? as u16;
    let key = vector(&mut body, 1)?;
    let params = &whole[..whole.len() - body.len()];
    let scheme = number(&mut body, 2)? as u16;
    let signature = vector(&mut body, 2)?;
    let offered = SCHEMES.chunks_exact(2).any(|s| s == scheme.to_be_bytes());
    let offered = offered && allows(settings.schemes, scheme) && allows(settings.groups, group);
    ensure(body.is_empty() && offered && curve == matches!(scheme, 0x403 | 0x503))?;
    let proof = cert::Proof {
        modern: false,
        scheme,
        message: &[random, reply.random, params].concat(),
        signature,
    };
    cert::verify(&chain, host, judge, &proof)?;
    let shared = secrets.shared(group, key)?;
    hs.log.extend(&exchange);

    let mut next = hs.next_one_of(stream, None, &[13, 14])?;
    let mut requested = None;
    if next[0] == 13 {
        let mut request = &next[4..];
        vector(&mut request, 1)?;
        let schemes = codes(&mut request)?.to_vec();
        vector(&mut request, 2)?;
        ensure(request.is_empty())?;
        requested = Some(schemes);
        hs.log.extend(next);
        next = hs.next(stream, None, 14)?;
    }
    ensure(next.len() == 4 && hs.pending.is_empty())?;
    hs.log.extend(next);

    let mut flight = Vec::new();
    let mut signer = None;
    if let Some(schemes) = requested {
        let scheme = |own: &Identity| own.scheme(&schemes, false);
        signer = settings.identity.and_then(|own| Some((own, scheme(own)?)));
        let list = signer.map(|(own, _)| &own.chain[..]).unwrap_or_default();
        let list: Vec<u8> = list.iter().flat_map(|der| sized(3, der)).collect();
        flight.extend(message(11, &sized(3, &list)));
    }
    flight.extend(message(16, &sized(1, &secrets.public(group))));
    hs.log.extend(&flight);
    let bits = suite.bits;
    let log = extended.then_some(&hs.log[..]);
    let master = master(bits, &shared, log, random, reply.random);
    if let Some((own, scheme)) = signer {
        let signature = own.sign(scheme, &hs.log)?;
        let verify = message(15, &extension(scheme, &signature));
        hs.log.extend(&verify);
        flight.extend(verify);
    }
    let (mut tx, mut rx) = Traffic::older(suite, &master, &[reply.random, random].concat());
    let own = message(20, &finished(bits, &master, "client", &hs.log));
    hs.log.extend(&own);
    let mut out = Vec::new();
    plain(&mut out, &flight)?;
    out.extend(CHANGE);
    tx.send(&mut out, 22, &own)?;
    stream.write_all(&out)?;
    stream.flush()?;

    let (header, data) = frame(stream)?;
    if header[0] == 21 {
        return Err(alert(&data));
    }
    ensure(header[0] == 20 && data == [1])?;
    let theirs = hs.next(stream, Some(&mut rx), 20)?;
    let want = finished(bits, &master, "server", &hs.log);
    ensure(hs.pending.is_empty() && ct_eq(&theirs[4..], &want))?;
    let key = cert::public_key_info(&chain);
    Ok(Agreed {
        tx,
        rx,
        protocol,
        key,
    })
}
