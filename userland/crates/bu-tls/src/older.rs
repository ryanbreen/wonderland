//! The TLS 1.2 handshake (RFC 5246 section 7.3) with the extended master secret
//! (RFC 7627), and that of TLS 1.1 and 1.0 (RFC 4346 and RFC 2246). The older two differ in
//! the hash, which `Suite::under` sets, and in what a signature covers and says of itself.
use super::client::{authorities, Jury};
use super::hello::{chosen, schemes, Reply};
use super::keylog::Diary;
use super::premaster::Theirs;
use super::*;
use std::time::{Duration, Instant};

pub(super) const DONE: usize = 12;
/// How long a session can be of use (RFC 5246 appendix F.1.4).
const LIFE: Duration = Duration::from_secs(86_400);

/// The keys of each direction, and what a later connection can take up again.
pub(super) struct Agreed {
    pub(super) tx: Traffic,
    pub(super) rx: Traffic,
    pub(super) met: Met,
    /// The bytes that the server took ahead of the handshake.
    pub(super) early: usize,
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
/// TLS 1.2 or an older version. `random` is the client's.
pub(super) async fn handshake(
    stream: &mut (impl Read + Write),
    hs: &mut Handshake,
    (reply, random): (&Reply<'_>, &[u8; 32]),
    groups: &[u16],
    host: &[u8],
    settings: &Settings<'_>,
    jury: &Jury<'_>,
) -> io::Result<Agreed> {
    hs.version = reply.version;
    let (old, minor) = (reply.version < Version::Tls12, reply.version.minor());
    let suite = reply.older_suite()?;
    let mut protocol = None;
    let mut extended = false;
    let mut guarded = false;
    let mut outside = false;
    let mut stapled = false;
    let mut promised = false;
    let offered = settings.tickets || settings.session.is_some_and(|own| !own.ticket.is_empty());
    for &(kind, value) in &reply.extensions {
        match kind {
            0 if value.is_empty() => {}
            1 if settings.fragment().is_some_and(|own| value == [own]) => {}
            5 if value.is_empty() && settings.status => stapled = true,
            11 => {
                let mut value = value;
                ensure(vector(&mut value, 1)?.contains(&0) && value.is_empty())?;
            }
            16 => protocol = Some(chosen(value, settings.protocols)?),
            // Section 3 of RFC 7366: it means nothing for an AEAD.
            22 if value.is_empty() && suite.mac > 0 => outside = true,
            23 if value.is_empty() => extended = true,
            35 if value.is_empty() && offered => promised = true,
            0xff01 if value == [0] => guarded = true,
            _ => return Err(invalid("unexpected ServerHello extension")),
        }
    }
    if !guarded {
        // RFC 5746 section 4.1: without it, this handshake could continue
        // one that someone else began.
        return Err(invalid("the server lacks secure renegotiation"));
    }
    if settings.outside && suite.mac > 0 && !outside {
        return Err(Fault::Outside.into());
    }
    if settings.extended && !extended {
        return Err(Fault::Extended.into());
    }

    let kept = settings.session.filter(|kept| {
        kept.version < Version::Tls13 && !kept.name.is_empty() && kept.name == reply.session
    });
    if let Some(kept) = kept {
        // RFC 7627 section 5.3: both connections or neither.
        ensure(kept.suite == suite && kept.extended == extended)?;
        Diary::new(settings, random).add("CLIENT_RANDOM", &kept.secret);
        let randoms = [reply.random, random].concat();
        let (mut tx, mut rx) = hs.keys(Traffic::older(suite, &kept.secret, &randoms, outside));
        let mut session = Session {
            protocol,
            ..kept.clone()
        };
        if promised {
            session.keeps(&renewed(stream, hs).await?[4..])?;
        }
        theirs(stream, hs, &mut rx, &kept.secret).await?;
        let mut out = Vec::new();
        hs.change(&mut out)?;
        ours(&mut out, hs, &mut tx, &kept.secret)?;
        stream.write_all(&out)?;
        stream.flush()?;
        return Ok(Agreed {
            tx,
            rx,
            met: Met {
                session,
                resumed: true,
                status: None,
                scheme: None,
                path: Vec::new(),
                asked: None,
                field: 0,
                short: settings.short,
                exporter: None,
            },
            early: 0,
        });
    }

    let mut chain = Vec::new();
    let mut path = Vec::new();
    if suite.by != By::Password {
        let certs = hs.next(stream, None, 11).await?;
        chain = Shown::read(&certs[4..], false, false)?.chain;
        let signs = suite.by != By::Rsa;
        path = jury.trusted(&chain, host, settings, signs)?;
        hs.log.extend(certs);
    }
    let mut status = None;
    // With the server's own key, it has nothing to add to its certificate.
    let after: &[u8] = match suite.by {
        By::Rsa => &[13, 14],
        _ => &[12],
    };
    let mut next = if stapled && suite.by != By::Password {
        hs.next_one_of(stream, None, &[after, &[22]].concat())
            .await?
    } else {
        hs.next_one_of(stream, None, after).await?
    };
    if next[0] == 22 {
        // A server can say that it has a status and then send none.
        status = Some(super::stapled(&next[4..])?);
        hs.log.extend(next);
        next = hs.next_one_of(stream, None, after).await?;
    }
    // RFC 8422 section 5.1: the groups are for the certificate as well.
    if cert::group(&chain).is_some_and(|own| !groups.contains(&own)) {
        return Err(Fault::Curve.into());
    }
    let mut scheme = None;
    let (mut group, mut field) = (0, 0);
    let half;
    let shared;
    if suite.by == By::Rsa {
        let version = match hs.link {
            Some(_) => DATAGRAMS,
            None => [3, settings.newest.minor()],
        };
        (half, shared) = premaster::chosen(&chain, version)?;
    } else {
        let mut body = &next[4..];
        let whole = body;
        let theirs = Theirs::read(suite.by, &mut body)?;
        let params = &whole[..whole.len() - body.len()];
        (group, field) = (theirs.group(), theirs.field());
        if group != 0 && !groups.contains(&group) {
            return Err(Fault::Curve.into());
        }
        let curved = suite.by == By::Ecdsa;
        let message = [random, reply.random, params].concat();
        if suite.by != By::Password && old {
            cert::proven_of_old(&chain, curved, &message, vector(&mut body, 2)?)?;
        } else if suite.by != By::Password {
            let own = number(&mut body, 2)? as u16;
            let signature = vector(&mut body, 2)?;
            ensure(schemes(settings).contains(&own) && curved == cert::curved(own))?;
            let proof = cert::Proof {
                modern: false,
                scheme: own,
                message: &message,
                signature,
            };
            cert::proven(&chain, &proof)?;
            scheme = Some(own);
        }
        ensure(body.is_empty())?;
        (half, shared) = theirs.answer(settings)?;
        hs.log.extend(&next);
        // RFC 5246 section 7.4.4: a server without a certificate asks for none.
        next = match suite.by {
            By::Password => hs.next(stream, None, 14).await?,
            _ => hs.next_one_of(stream, None, &[13, 14]).await?,
        };
    }
    let mut requested = None;
    if next[0] == 13 {
        let mut request = &next[4..];
        let kinds = vector(&mut request, 1)?.to_vec();
        let schemes = match old {
            true => Vec::new(),
            false => codes(&mut request)?.to_vec(),
        };
        let names = authorities(vector(&mut request, 2)?)?;
        ensure(request.is_empty())?;
        requested = Some(Asked {
            kinds,
            schemes,
            names,
        });
        hs.log.extend(next);
        next = hs.next(stream, None, 14).await?;
    }
    ensure(next.len() == 4 && hs.pending.is_empty())?;
    hs.log.extend(next);

    let mut out = Vec::new();
    let mut signer = None;
    if let Some(asked) = &requested {
        let scheme = |own: &Identity| match old {
            true => own.signs_of_old().then_some(0),
            false => own.scheme(&asked.schemes, false),
        };
        signer = settings.identity.and_then(|own| Some((own, scheme(own)?)));
        let list = signer.map(|(own, _)| &own.chain[..]).unwrap_or_default();
        let list: Vec<u8> = list.iter().flat_map(|der| sized(3, der)).collect();
        let own = message(11, &sized(3, &list));
        hs.say(&mut out, minor, &own)?;
        hs.log.extend(own);
    }
    let own = message(16, &half);
    hs.say(&mut out, minor, &own)?;
    hs.log.extend(own);
    let bits = suite.bits;
    let log = extended.then(|| hs.past());
    let master = master(bits, &shared, log.as_deref(), random, reply.random);
    Diary::new(settings, random).add("CLIENT_RANDOM", &master);
    if let Some((own, scheme)) = signer {
        let verify = match old {
            true => sized(2, &own.sign_of_old(&hs.log)?),
            false => extension(scheme, &own.sign(scheme, &hs.past())?),
        };
        let verify = message(15, &verify);
        hs.say(&mut out, minor, &verify)?;
        hs.log.extend(verify);
    }
    let randoms = [reply.random, random].concat();
    let (mut tx, mut rx) = hs.keys(Traffic::older(suite, &master, &randoms, outside));
    hs.change(&mut out)?;
    ours(&mut out, hs, &mut tx, &master)?;
    stream.write_all(&out)?;
    stream.flush()?;
    let ticket = match promised {
        true => Some(renewed(stream, hs).await?),
        false => None,
    };
    theirs(stream, hs, &mut rx, &master).await?;
    let mut session = Session {
        version: suite.version,
        suite,
        group,
        secret: master,
        name: reply.session.to_vec(),
        ticket: Vec::new(),
        mask: 0,
        life: LIFE,
        since: Instant::now(),
        past: Duration::ZERO,
        early: 0,
        extended,
        protocol,
        chain,
    };
    if let Some(ticket) = ticket {
        session.keeps(&ticket[4..])?;
    }
    Ok(Agreed {
        tx,
        rx,
        met: Met {
            session,
            resumed: false,
            status,
            scheme,
            path,
            asked: requested,
            field,
            short: settings.short,
            exporter: None,
        },
        early: 0,
    })
}
/// Seal this side's Finished message.
fn ours(out: &mut Vec<u8>, hs: &mut Handshake, tx: &mut Traffic, master: &[u8]) -> io::Result<()> {
    let own = message(20, &finished(tx.suite.bits, master, "client", &hs.past()));
    hs.log.extend(&own);
    tx.say(out, &own)
}
/// The NewSessionTicket that a server promised, which comes ahead of its new keys.
async fn renewed(stream: &mut impl Read, hs: &mut Handshake) -> io::Result<Vec<u8>> {
    let own = hs.next(stream, None, 4).await?;
    hs.log.extend(&own);
    Ok(own)
}
/// Read the server's change of keys and its Finished message.
async fn theirs(
    stream: &mut impl Read,
    hs: &mut Handshake,
    rx: &mut Traffic,
    master: &[u8],
) -> io::Result<()> {
    ensure(hs.pending.is_empty())?;
    let (header, data) = frame(stream, |own| hs.tell(false, Piece::Header, own)).await?;
    if header[0] == 21 {
        hs.tell(false, Piece::Alert, &data);
        return Err(alert(&data));
    }
    if header[0] != 20 {
        return Err(Fault::Unexpected.into());
    }
    ensure(data == [1])?;
    let want = finished(rx.suite.bits, master, "server", &hs.past());
    let theirs = hs.next(stream, Some(rx), 20).await?;
    ensure(hs.pending.is_empty() && ct_eq(&theirs[4..], &want))?;
    hs.log.extend(theirs);
    Ok(())
}
