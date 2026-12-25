//! Damaged certificates, lists, and answers about them.
use super::*;
use bu_damage::run;

const NOW: i64 = 1_800_000_000;

#[test]
fn damaged_certificates() {
    let mut good = Vec::new();
    for text in [
        include_str!("../../tests/data/revoked.pem"),
        include_str!("../../tests/data/chain.pem"),
        include_str!("../../tests/data/site.pem"),
        include_str!("../../tests/data/keys.pem"),
    ] {
        store::import(text.as_bytes(), false, &mut good);
    }
    assert!(good.iter().all(|raw| Certificate::parse(raw).is_some()));
    let chain = good.clone();
    run("certificates", 8000, 1 << 18, &good, |bytes| {
        let own = [bytes.to_vec()];
        naming(&own, b"www.example.com");
        naming(&own, b"192.0.2.1");
        let _ = (group(&own), rsa_key(&own));
        // With Certificate::parse as the first test, only what it takes gets here.
        if let Some(own) = Certificate::parse(bytes) {
            assert!(own.raw.len() <= bytes.len());
            let _ = path::judge(
                &[bytes.to_vec()],
                &chain[1..3],
                None,
                NOW,
                false,
                true,
                true,
            );
        }
    });
    run("certificate texts", 4000, 1 << 18, &good, |bytes| {
        let _ = Sheet::read(bytes);
    });
}

#[test]
fn damaged_answers_about_certificates() {
    let text = include_str!("../../tests/data/revoked.pem");
    let mut chain = Vec::new();
    store::import(text.as_bytes(), false, &mut chain);
    let lists = text.split_inclusive("-----END X509 CRL-----\n");
    let lists: Vec<_> = lists.map(|list| list.as_bytes().to_vec()).collect();
    let root = [chain.pop().unwrap()];
    run("lists as text", 4000, 1 << 18, &lists, |bytes| {
        Revocations::read(bytes);
    });
    let good: Vec<_> = lists
        .iter()
        .flat_map(|list| bu_cipher::pem::texts(list))
        .filter(|(label, _)| *label == b"X509 CRL")
        .map(|(_, body)| bu_cipher::pem::decode(body).unwrap())
        .collect();
    run("lists", 800, 1 << 18, &good, |bytes| {
        if let Some(lists) = Revocations::of(bytes.to_vec()) {
            let _ = path::judge(&chain, &root, Some(&lists), NOW, false, false, true);
        }
    });
    let own = [crate::fixture::identity()];
    let mut own_chain = Vec::new();
    store::import(&own[0], false, &mut own_chain);
    use crate::fixture::Staple::{Good, Later, Revoked, Unknown};
    let good = [Good, Revoked, Unknown, Later].map(|kind| kind.answer());
    assert_eq!(status(&good[0], &own_chain, NOW), Status::Good);
    run("status answers", 800, 1 << 18, &good, |bytes| {
        status(bytes, &own_chain, NOW);
    });
}
