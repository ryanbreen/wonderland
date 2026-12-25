//! The negotiation around the tokens of a mechanism, SPNEGO (RFC 4178). Kerberos is the
//! only mechanism that is offered, so one answer ends it.
use crate::{
    der::{field, next, octets, read_octets, sequence, value, APPLICATION, FIELD},
    failed,
    gss::{Context, MECHANISM},
    Error,
};
use bu_cipher::der::Der;

/// The object identifier of the negotiation, 1.3.6.1.5.5.2, with its tag.
const NEGOTIATION: [u8; 8] = [6, 6, 0x2b, 6, 1, 5, 5, 2];
const ENUMERATED: u8 = 10;
/// The mechanisms that the client offers, which a signature of the server covers.
fn mechanisms() -> Vec<u8> {
    sequence(&[&MECHANISM])
}
/// Offer Kerberos, with its first token at once.
pub fn offer(token: &[u8]) -> Vec<u8> {
    let offer = sequence(&[&field(0, &mechanisms()), &field(2, &octets(token))]);
    value(APPLICATION, &[&NEGOTIATION, &field(0, &offer)])
}
/// Check the answer of the server, which can also be a token of Kerberos alone.
pub fn finish(context: &mut Context, answer: &[u8]) -> Result<(), Error> {
    if answer.first() == Some(&APPLICATION) {
        return context.finish(answer);
    }
    let read = || {
        let mut der = Der(answer);
        let mut der = Der(der.read(FIELD | 1)?).seq()?;
        let state = next(&mut der, 0).and_then(|mut state| state.read(ENUMERATED));
        next(&mut der, 1);
        Some((state, read_octets(&mut der, 2), read_octets(&mut der, 3)))
    };
    let Some((state, token, signature)) = read() else {
        return failed("Invalid token was supplied");
    };
    // Accepted, incomplete, refused, and accepted with a signature.
    if state == Some(&[2]) {
        return failed(
            "An unsupported mechanism was requested. SPNEGO failed to negotiate a mechanism",
        );
    }
    context.finish(token.unwrap_or_default())?;
    let good = signature.is_none_or(|signature| context.signed(&mechanisms(), signature));
    match good {
        true => Ok(()),
        false => failed("the server's signature of the negotiation is wrong"),
    }
}

/// The server's side: the token in an offer, and the answer.
#[cfg(any(test, feature = "fixture"))]
pub(crate) fn offered(token: &[u8]) -> Option<&[u8]> {
    let mut der = Der(token);
    let inside = der.read(APPLICATION)?.strip_prefix(&NEGOTIATION)?;
    let mut offer = next(&mut Der(inside), 0)?.seq()?;
    next(&mut offer, 0)?;
    next(&mut offer, 1);
    read_octets(&mut offer, 2)
}
#[cfg(any(test, feature = "fixture"))]
pub(crate) fn answer(context: &Context, signed: bool) -> Result<Vec<u8>, Error> {
    let signature = context.sign(&mechanisms());
    let signature = field(3, &octets(&signature));
    let answer = sequence(&[
        &field(0, &value(ENUMERATED, &[&[0]])),
        &field(1, &MECHANISM),
        &field(2, &octets(&context.prove()?)),
        if signed { &signature } else { &[] },
    ]);
    Ok(value(FIELD | 1, &[&answer]))
}
