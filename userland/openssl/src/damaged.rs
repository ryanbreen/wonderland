//! Files from a stranger that are damaged, or made to do harm: none ends the program, runs on, or
//! takes much memory. They are the files of the suite, as text and as DER.
use super::{args::Format, asn1parse, config::Config, ext, keys, text, text::Parts, trust};
use bu_case::Fixture;
use bu_cipher::{pem, private::Private};
use bu_damage::run;
use bu_sys::accounts::session::Secret;
use bu_tls::x509::{self, Listing, Lists, Question, Request, View};
use std::fs;

const MEMORY: usize = 1 << 20;

fn files(names: &[&str]) -> Vec<Vec<u8>> {
    let all = Fixture::parse(include_str!("../suite/fixtures/pki.json")).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "openssl-damaged-{}-{}",
        std::process::id(),
        names[0]
    ));
    fs::create_dir(&dir).unwrap();
    all.materialize(&dir).unwrap();
    let read = |name: &&str| fs::read(dir.join(name)).unwrap();
    let out = names.iter().map(read).collect();
    fs::remove_dir_all(&dir).unwrap();
    out
}
/// The files, and what is inside of their PEM. A change to that gets further than one to the text.
fn both(names: &[&str]) -> Vec<Vec<u8>> {
    let mut all = files(names);
    let inside = |raw: &Vec<u8>| {
        let blocks = pem::blocks(raw).into_iter();
        blocks.filter_map(|(_, own)| own).collect::<Vec<_>>()
    };
    let more: Vec<_> = all.iter().flat_map(inside).collect();
    all.extend(more);
    all
}
fn examine(raw: &[u8], trusted: &[Vec<u8>], others: &[Vec<u8>]) {
    let question = Question {
        trusted,
        others,
        revoked: None,
        lists: Lists::None,
        now: Some(1_700_000_000),
        partial: false,
        depth: None,
        level: 0,
        purpose: None,
        lenient: false,
        hosts: &[b"www.example.com".to_vec()],
        mail: Some(b"post@example.com"),
        address: None,
    };
    x509::examine(raw, &question);
}

#[test]
fn damaged_certificates() {
    let good = both(&[
        "server.pem",
        "root.pem",
        "ed.pem",
        "self.pem",
        "int.pem",
        "chain.pem",
    ]);
    let label: &[&[u8]] = &[b"CERTIFICATE"];
    run("certificates", 800, MEMORY, &good, |raw| {
        for own in keys::blocks(raw, None, label) {
            if let Some(view) = View::read(&own) {
                text::certificate(&view, Parts::default(), None);
                text::certificate(&view, Parts::default(), Some("subjectAltName"));
                trust::holder(&own, Parts::default().look);
                assert!(view.mails().len() <= raw.len());
                view.is_host(b"www.example.com");
                keys::modulus(view.info);
                keys::identifier(view.info);
            }
            examine(&own, &good[7..8], &good[10..11]);
        }
        asn1parse::listed(raw);
    });
}
#[test]
fn damaged_requests_and_lists() {
    let good = both(&["server.csr", "int.csr", "revoked.crl"]);
    let labels: &[&[u8]] = &[b"CERTIFICATE REQUEST", b"X509 CRL"];
    run("requests and lists", 3000, MEMORY, &good, |raw| {
        for own in keys::blocks(raw, None, labels) {
            if let Some(own) = Request::read(&own) {
                text::request(&own, Parts::default());
                own.signed.made_by(own.info);
            }
            if let Some(own) = Listing::read(&own) {
                text::listing(&own, Parts::default().look);
            }
        }
    });
}
#[test]
fn damaged_keys() {
    let good = both(&[
        "rsa.key",
        "rsa1.key",
        "rsa-old.key",
        "p256.key",
        "p256-sec1.key",
        "p384.key",
        "ed.key",
        "x25519.key",
        "locked.key",
        "rsa.pub",
        "p256.pub",
        "ed.pub",
        "box.p12",
        "old.p12",
    ]);
    let password = Secret(b"secret".to_vec());
    run("keys", 250, MEMORY, &good, |raw| {
        for form in [None, Some(Format::Der)] {
            if let Ok(own) = keys::from(raw, None, form, Some(&password), "key") {
                let _ = keys::text(&own, true);
                let info = own.public();
                keys::Public::read(&info).unwrap().text();
                own.older();
                if let Private::Rsa(own) = &own {
                    bu_cipher::fresh::Rsa::of(own).map(|own| own.is_sound());
                }
                let how = keys::algorithm(&own, None, false);
                let _ = how.and_then(|how| keys::sign(&own, how, b"text"));
            }
        }
        for own in keys::blocks(raw, None, &[b"PUBLIC KEY"]) {
            if let Some(own) = keys::Public::read(&own) {
                own.text();
            }
            keys::formed(&keys::formed(&own, true), false);
        }
        let _ = bu_tls::pkcs12::read(raw, b"secret");
    });
}
#[test]
fn damaged_configurations() {
    let good = files(&["ext.cnf", "req.cnf", "ask.cnf"]);
    run("configurations", 2000, MEMORY, &good, |raw| {
        let Ok(own) = Config::parse(&String::from_utf8_lossy(raw)) else {
            return;
        };
        for section in ["ca", "server", "v3", "dn", "req"] {
            let _ = ext::Context::trial(&own, true).section(section);
            for (name, _) in own.all(section).unwrap_or_default() {
                own.get(section, name);
            }
        }
    });
}
/// Lengths that lie, elements in elements, and numbers without an end.
#[test]
fn files_that_are_made_to_harm() {
    let deep = |open: &[u8], times| open.repeat(times);
    let mut huge = vec![2, 0x83, 0x0f, 0xff, 0xff, 1];
    huge.resize(6 + 0xf_ffff, 0xff);
    let mut key = bu_cipher::der::sequence(&[&huge, &[2, 1, 3]]);
    key.insert(0, 0);
    let rsa = [48, 13, 6, 9, 42, 134, 72, 134, 247, 13, 1, 1, 1, 5, 0];
    let info = bu_cipher::der::sequence(&[&rsa, &bu_cipher::der::value(3, &key)]);
    let bad = [
        deep(&[0x30, 0x80], 1 << 19),
        deep(&[0x30, 0x84, 0x7f, 0xff, 0xff, 0xff], 1 << 17),
        deep(&[0xa0, 0x80, 0x24, 0x80], 1 << 18),
        deep(&[0x1f, 0xff, 0xff, 0xff, 0xff], 1 << 17),
        deep(&[6, 0x82, 0xff, 0xff, 0xff], 1 << 17),
        pem::encode("CERTIFICATE", &deep(&[0x30, 0x80], 1 << 19)).into_bytes(),
        deep(b"-----BEGIN CERTIFICATE-----\n", 1 << 15),
        info.clone(),
        huge,
    ];
    let start = std::time::Instant::now();
    for raw in &bad {
        View::read(raw);
        Request::read(raw);
        Listing::read(raw);
        asn1parse::listed(raw);
        keys::blocks(raw, None, &[b"CERTIFICATE"]);
        let _ = keys::from(raw, None, None, Some(&Secret(b"x".to_vec())), "key");
        let _ = bu_tls::pkcs12::read(raw, b"x");
        keys::Public::read(raw);
    }
    let signed = bu_tls::x509::View::read(&info);
    assert!(signed.is_none());
    let text = format!("a = {}\n", "${a}".repeat(1000));
    let _ = Config::parse(&text).map(|own| own.get("default", "a"));
    let mut twice = String::from("a0 = xxxxxxxxxxxxxxxx\n");
    for at in 1..60 {
        twice += &format!("a{at} = ${{a{0}}}${{a{0}}}\n", at - 1);
    }
    assert!(Config::parse(&twice).is_err());
    let nested = format!("a = SEQWRAP,{}NULL", "SEQWRAP,".repeat(100_000));
    let config = Config::parse("").unwrap();
    super::generate::value_of(&nested, &config);
    let loops = Config::parse("[s]\na = SEQUENCE:s\nb = SEQUENCE:s\n").unwrap();
    assert!(super::generate::value_of("SEQUENCE:s", &loops).is_none());
    assert!(start.elapsed().as_secs() < 60);
}
