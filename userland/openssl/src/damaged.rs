//! Files from a stranger that are damaged, or made to do harm: none ends the program, runs on, or
//! takes much memory. They are the files of the suite, as text and as DER.
use super::{
    args::Format, asn1parse, ca, config::Config, ext, keys, spkac, text, text::Parts, trust,
};
use bu_case::Fixture;
use bu_cipher::{pem, private::Private};
use bu_damage::run;
use bu_sys::accounts::session::Secret;
use bu_tls::x509::{self, Listing, Lists, Question, Request, View};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

const MEMORY: usize = 1 << 20;

fn files(names: &[&str]) -> Vec<Vec<u8>> {
    of(include_str!("../suite/fixtures/pki.json"), names)
}
/// Files of one of the suite's sets.
pub fn of(all: &str, names: &[&str]) -> Vec<Vec<u8>> {
    let all = Fixture::parse(all).unwrap();
    // Tests run at the same time, and two can begin with the same name.
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "openssl-damaged-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Relaxed)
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
    with_der(files(names))
}
fn with_der(mut all: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let inside = |raw: &Vec<u8>| {
        let blocks = pem::blocks(raw).into_iter();
        blocks.filter_map(|(_, own)| own).collect::<Vec<_>>()
    };
    let more: Vec<_> = all.iter().flat_map(inside).collect();
    all.extend(more);
    all
}
/// What was sealed for a key for SM2, and signatures with it.
#[test]
fn sealed_for_sm2() {
    use bu_cipher::{ec::Name, sm2};
    let key = Name::Sm2.secret(&[3; 80]);
    let own = sm2::seal(&key.public(), b"text", &sm2::sm3);
    run("sm2", 1000, MEMORY, &[own.unwrap().unwrap()], |raw| {
        if let Some(text) = sm2::open(&*key, raw, &sm2::sm3) {
            assert_eq!(text, b"text");
        }
    });
}
fn examine(raw: &[u8], trusted: &[Vec<u8>], others: &[Vec<u8>]) {
    let question = Question {
        trusted,
        others,
        revoked: None,
        lists: Lists::None,
        now: Some(1_700_000_000),
        partial: false,
        whole: true,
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
        asn1parse::listed(raw, true);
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
fn damaged_office() {
    let good = of(
        include_str!("../suite/fixtures/office.json"),
        &["index.txt", "user.spk"],
    );
    run("databases", 2000, MEMORY, &good[..1], |raw| {
        let raw = String::from_utf8_lossy(raw);
        for line in raw.lines() {
            ca::Revoked::read(line.split('\t').nth(2).unwrap_or_default());
        }
        if let Ok(own) = ca::Book::parse(&raw) {
            assert!(own.len() <= raw.lines().count());
        }
    });
    let text = String::from_utf8_lossy(&good[1]);
    let text = text.split_once("SPKAC=").unwrap().1;
    let good = [spkac::bytes(text).unwrap()];
    assert!(spkac::Own::read(&good[0]).is_some());
    run("keys of a form", 800, MEMORY, &good, |raw| {
        if let Some(own) = spkac::Own::read(raw) {
            own.signed.made_by(own.info);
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
                let how = keys::algorithm(&own, &super::make::How::default());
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
/// The files of several kinds that storeutl takes apart.
#[test]
fn damaged_things() {
    let own = include_str!("../suite/fixtures/folder.json");
    let mut good = of(own, &["all.pem", "p.p12"]);
    let [certificate, public, list, key] = [0, 1, 3, 4].map(|at| {
        let mut own = pem::blocks(&good[0]);
        own.swap_remove(at).1.unwrap()
    });
    good.extend([certificate, public, list, key]);
    let password = Secret(b"abc".to_vec());
    run("things", 250, MEMORY, &good, |raw| {
        let own = keys::things(raw, "file".as_ref(), Some(&password));
        for own in own.map_or(Vec::new(), |own| own.0) {
            if let keys::Thing::Parameters(own) = own {
                own.text();
            }
        }
    });
}
/// Keys against quantum computers, their signatures, and what ML-KEM and a curve sealed.
#[test]
fn damaged_quantum_keys() {
    use bu_cipher::{
        kem,
        quantum::{self, How, Own, Set},
    };
    let mut good = of(
        include_str!("../suite/fixtures/quantum.json"),
        &[
            "dsa-seed.pem",
            "dsa-long.pem",
            "slh.pem",
            "slh.pub",
            "dsa.crt",
            "dsa.sig",
            "slh.sig",
        ],
    );
    good.extend(of(
        include_str!("../suite/fixtures/kem.json"),
        &[
            "kem-both.pem",
            "kem.pub",
            "kem.enc",
            "x.enc",
            "e.enc",
            "x.pem",
            "e.pem",
        ],
    ));
    let good = with_der(good);
    let sets = ["ML-DSA-44", "SLH-DSA-SHA2-128s"].map(|name| Set::named(name).unwrap());
    let own = sets.map(|set| Own::seeded(set, &vec![7; set.seed()]).unwrap());
    let kem = Own::seeded(Set::Kem(2), &[7; 64]).unwrap();
    let doors = [&good[good.len() - 2], &good[good.len() - 1]];
    let doors = doors.map(|der| Private::der(der).unwrap());
    let how = How::default();
    run("quantum keys", 40, MEMORY, &good, |raw| {
        for form in [None, Some(Format::Der)] {
            if let Ok(own) = keys::from(raw, None, form, None, "key") {
                let _ = keys::text(&own, true);
                keys::Public::read(&own.public()).unwrap().text();
            }
        }
        for own in keys::blocks(raw, None, &[b"PUBLIC KEY"]) {
            if let Some(own) = keys::Public::read(&own) {
                own.text();
            }
        }
        for key in &own {
            assert!(!quantum::verify(
                key.set(),
                key.public(),
                b"text",
                raw,
                &how
            ));
            assert!(!quantum::verify(key.set(), raw, b"text", raw, &how));
        }
        if let Own::Kem(own) = &kem {
            let _ = own.open(raw);
        }
        for key in &doors {
            let _ = kem::decap(key, raw);
        }
    });
}
#[test]
fn damaged_groups() {
    use super::params::{text, Parameters};
    use bu_cipher::field::{Group, Kind};
    let read = |names: &[&str]| with_der(of(include_str!("../suite/fixtures/groups.json"), names));
    let names = [
        "p512.pem", "x9.pem", "dsa.pem", "seed.pem", "p512.der", "s23.der",
    ];
    let keys = ["dsa.key", "dsa-old.key", "from.key", "p512.key", "X448.key"];
    let shared = ["dsa.pub", "from.pub", "p512.pub", "X448.pub"];
    let good = [read(&names), read(&keys), read(&shared)].concat();
    let open = |raw: &Vec<u8>| keys::from(raw, None, None, None, "key").ok();
    let mine: Vec<Private> = read(&keys).iter().filter_map(open).collect();
    let theirs: Vec<_> = mine.iter().map(Private::public).collect();
    run("groups", 400, MEMORY, &good, |raw| {
        if let Some(own) = Parameters::pem(raw) {
            own.text();
        }
        for kind in [Kind::Dsa, Kind::Exchange, Kind::Ordered] {
            if let Some(own) = Group::read(kind, raw) {
                text(&own);
                assert_eq!(Group::read(kind, &own.der()), Some(own.clone()));
                if own.bits() < 600 {
                    own.flaw();
                }
            }
        }
        if let Ok(own) = keys::from(raw, None, None, None, "key") {
            let _ = keys::text(&own, true);
            let how = keys::algorithm(&own, &super::make::How::default());
            let _ = how.and_then(|how| keys::sign(&own, how, b"text"));
            for info in &theirs {
                keys::shared(&own, info);
            }
        }
        for info in keys::blocks(raw, None, &[b"PUBLIC KEY"]) {
            for own in &mine {
                keys::shared(own, &info);
            }
            if let Some(own) = bu_tls::x509::key(&info) {
                own.made(
                    bu_cipher::signature::Algorithm::Dsa(256),
                    b"text",
                    &[48, 6, 2, 1, 1, 2, 1, 1],
                );
            }
        }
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
/// A block that is damaged, or that the password does not open, is passed over, and the next one of
/// the kind counts. A whole key on a curve that is not built is the one that is meant, though.
#[test]
fn blocks_that_do_not_hold() {
    let all = files(&[
        "ed.key",
        "locked.key",
        "p256.key",
        "rsa-old.key",
        "ed.pub",
        "p256.pub",
    ]);
    let [good, locked, curve, older, shared, point] = &all[..] else {
        panic!("six files");
    };
    let block = |label: &str, text: &str| {
        format!("-----BEGIN {label}-----\n{text}\n-----END {label}-----\n").into_bytes()
    };
    // The last number of prime256v1, 1.2.840.10045.3.1.7, makes it another curve.
    let other = |label: &str, raw: &[u8]| {
        let mut own = pem::blocks(raw).remove(0).1.unwrap();
        let name = b"\x2a\x86\x48\xce\x3d\x03\x01\x07";
        let at = own.windows(8).position(|own| own == name).unwrap();
        own[at + 7] = 1;
        pem::encode(label, &own).into_bytes()
    };
    let path = std::env::temp_dir().join(format!("openssl-blocks-{}", std::process::id()));
    let put = |parts: [&[u8]; 2]| {
        fs::write(&path, parts.concat()).unwrap();
        Some(path.as_os_str())
    };
    let want = keys::from(good, None, None, None, "key").unwrap().public();
    let wrong = Secret(b"wrong".to_vec());
    for (bad, password) in [
        (&block("PRIVATE KEY", "!!!!"), None),
        (&block("EC PRIVATE KEY", "MAA="), None),
        (&block("ENCRYPTED PRIVATE KEY", "MAA="), None),
        (locked, Some(&wrong)),
        (older, Some(&wrong)),
    ] {
        let own = keys::private(put([bad, good]), None, password, "key");
        assert_eq!(own.unwrap().public(), want);
        let own = keys::private(put([bad, b""]), None, password, "key");
        assert!(own
            .err()
            .unwrap()
            .text
            .starts_with("Could not find key from"));
    }
    let text = String::from_utf8_lossy(older).into_owned();
    let cipher = text
        .split_once("DEK-Info: ")
        .unwrap()
        .1
        .split(',')
        .next()
        .unwrap();
    let missing = text.replace(cipher, "SEED-CBC").into_bytes();
    for bad in [other("PRIVATE KEY", curve), missing] {
        let own = keys::private(put([&bad, good]), None, Some(&wrong), "key");
        assert!(own.is_err());
    }
    let bad = block("PUBLIC KEY", "MAA=");
    assert_eq!(
        keys::public(put([&bad, shared]), None, None, "key").unwrap(),
        want
    );
    let own = keys::public(
        put([&other("PUBLIC KEY", point), shared]),
        None,
        None,
        "key",
    );
    assert!(own.is_err());
    fs::remove_file(&path).unwrap();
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
        asn1parse::listed(raw, true);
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
