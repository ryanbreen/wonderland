use super::exchange::{Secrets, P256, P384, X25519};
use super::hello::*;
use super::wait::now;
use super::*;
use crate::x25519::x25519_basepoint;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}
#[test]
fn x25519_rfc7748() {
    let secrets = Secrets::new(&[X25519]).unwrap();
    assert!(secrets.shared(X25519, &[0; 32]).is_err());
    let scalar = hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    assert_eq!(
        x25519_basepoint(&scalar.try_into().unwrap()).as_slice(),
        hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a")
    );
}

fn hello_with_share(share: &[u8]) -> Vec<u8> {
    let mut hello = vec![3, 3];
    hello.extend([0; 32]);
    hello.extend([0, 19, 1, 0]);
    let mut extensions = extension(43, &[3, 4]);
    extensions.extend(extension(51, share));
    hello.extend(sized(2, &extensions));
    hello
}

/// The group and the shared secret after a ServerHello.
fn agree(hello: &[u8], secrets: &Secrets) -> io::Result<(u16, Vec<u8>)> {
    let (_, group, key, _) = server_hello(&Reply::parse(hello)?, &[], None)?;
    Ok((group, secrets.shared(group, key)?))
}

#[test]
fn p256_rfc5903() {
    // RFC 5903 section 8.1, encoded per RFC 8446 section 4.2.8.2.
    let mut peer = hex(concat!(
        "04D12DFB5289C8D4F81208B70270398C342296970A0BCCB74C736FC7554494BF63",
        "56FBF3CA366CC23E8157854C13C58D6AAC23F046ADA30F8353E74F33039872AB"
    ));
    let offer = |key: &[u8]| hello_with_share(&extension(23, key));
    let key = hex("C88F01F510D9AC3F70A292DAA2316DE544E9AAB8AFE84049C62A9C57862D1433");
    let secrets = Secrets::with_p256(ec::Name::P256.key(&key).unwrap());
    assert_eq!(
        secrets.public(P256).unwrap(),
        hex(concat!(
            "04DAD0B65394221CF9B051E1FECA5787D098DFE637FC90B9EF945D0C3772581180",
            "5271A0461CDB8252D61F1C456FA3E59AB1F45B33ACCF5F58389E0577B8990BB3"
        ))
    );
    assert_eq!(
        agree(&offer(&peer), &secrets).unwrap(),
        (
            P256,
            hex("D6840F6B42F6EDAFD13116E0E12565202FEF8E9ECE7DCE03812464D04B9442DE")
        )
    );
    let mut invalid = peer.clone();
    invalid[0] = 2;
    assert!(agree(&offer(&invalid), &secrets).is_err());
    invalid[0] = 4;
    invalid[1..33].fill(255);
    assert!(agree(&offer(&invalid), &secrets).is_err());
    peer[64] ^= 1;
    assert!(agree(&offer(&peer), &secrets).is_err());
    assert!(agree(&offer(&[0]), &secrets).is_err());
}

#[test]
fn retry_request_rules() {
    let request = |extensions: &[(u16, &[u8])]| {
        let mut hello = vec![3, 3];
        hello.extend(RETRY);
        hello.extend([0, 19, 1, 0]);
        let list: Vec<u8> = extensions
            .iter()
            .flat_map(|(kind, value)| extension(*kind, value))
            .collect();
        hello.extend(sized(2, &list));
        hello
    };
    let version = (43, [3, 4].as_slice());
    let cookie = (44, [0, 2, 7, 8].as_slice());
    let good = request(&[version, cookie, (51, &[0, 24])]);
    let good = Reply::parse(&good).unwrap();
    assert_eq!(
        retry_request(&good, &[]).unwrap(),
        Retry {
            suite: AES,
            cookie: Some(cookie.1),
            group: Some(P384)
        }
    );
    // The echo of the session is part of the compatibility mode.
    assert!(retry_request(&good, &[7; 32]).is_err());
    // A second request is refused where a ServerHello is required.
    assert!(server_hello(&good, &[], None).is_err());
    for bad in [
        // The next ClientHello would be the same.
        vec![version],
        vec![cookie],
        vec![version, cookie, cookie],
        vec![version, (44, &[0, 0])],
        vec![version, (44, &[0, 1, 7, 8])],
        vec![version, cookie, (0, &[])],
    ] {
        let raw = request(&bad);
        let result = Reply::parse(&raw).and_then(|r| retry_request(&r, &[]).map(drop));
        assert!(result.is_err(), "{bad:?}");
    }
}

#[test]
fn hkdf_rfc5869_and_8448() {
    let prk = hmac(256, &(0..=12).collect::<Vec<_>>(), &[11; 22]);
    assert_eq!(
        prk.as_slice(),
        hex("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5")
    );
    let early = hmac(256, &[0; 32], &[0; 32]);
    assert_eq!(
        derive(256, &early, b"derived", &[]).as_slice(),
        hex("6f2615a108c702c5678f54fc9dbab69716c076189c48250cebeac3576c3611ba")
    );
}
#[test]
fn gcm_sp800_38d() {
    for (kind, size, text, tag) in [
        (
            Kind::Aes128,
            16,
            "0388dace60b6a392f328c2b971b2fe78",
            "ab6e47d42cec13bdf53a67b21257bddf",
        ),
        (
            Kind::Aes256,
            32,
            "cea7403d4d606b6e074ec5d3baf39d18",
            "d0d1c8a799996bf0265b98b5d48ab919",
        ),
    ] {
        let mut v = [0; 16];
        let sealed = Cipher::new(kind, &vec![0; size]).seal(&[0; 12], &[], &mut v);
        assert_eq!((v.to_vec(), sealed.to_vec()), (hex(text), hex(tag)));
    }
}
#[test]
fn rfc8439_aead() {
    let mut v=b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.".to_vec();
    let cipher = Cipher::ChaCha(std::array::from_fn(|i| 128 + i as u8));
    let tag = cipher.seal(
        &[7, 0, 0, 0, 64, 65, 66, 67, 68, 69, 70, 71],
        &hex("50515253c0c1c2c3c4c5c6c7"),
        &mut v,
    );
    assert_eq!(tag.as_slice(), hex("1ae10b594f09e26a7e902ecbd0600691"));
}
#[test]
fn record_authentication() {
    let older = |suite| Traffic::older(suite, &[7; 48], &[9; 64], false).0;
    let modern = |suite: Suite| Traffic::new(suite, vec![7; suite.bits / 8]);
    let mut makers: Vec<Box<dyn Fn() -> Traffic>> = Vec::new();
    for suite in MODERN {
        makers.push(Box::new(move || modern(suite)));
        makers.push(Box::new(move || older(suite)));
    }
    makers
        .extend(OLDER.map(|suite| -> Box<dyn Fn() -> Traffic> { Box::new(move || older(suite)) }));
    for traffic in makers {
        let mut frame = Vec::new();
        traffic().send(&mut frame, 23, b"abc").unwrap();
        let mut rx = traffic();
        assert_eq!(
            now(rx.recv(&mut &frame[..], false)).unwrap(),
            (23, b"abc".to_vec())
        );
        assert!(now(rx.recv(&mut &frame[..], false)).is_err());
        *frame.last_mut().unwrap() ^= 1;
        assert!(now(traffic().recv(&mut &frame[..], false)).is_err());
    }
}

/// A server that stops after what it has, and stays connected.
struct Stalled(io::Cursor<Vec<u8>>);
impl Read for Stalled {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self.0.read(out)? {
            0 => Err(io::ErrorKind::WouldBlock.into()),
            n => Ok(n),
        }
    }
}
impl Write for Stalled {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn a_header_alone_refuses_a_record() {
    use io::ErrorKind::{InvalidData, WouldBlock};
    let older = |suite| Traffic::older(suite, &[7; 48], &[9; 64], false).0;
    let modern = |suite: Suite| Traffic::new(suite, vec![7; suite.bits / 8]);
    // The most that a server may seal in one record, with the nonce that a
    // record of TLS 1.2 shows for AES.
    for (version, size, kind) in [
        (Version::Tls13, 16401u16, WouldBlock),
        (Version::Tls13, 16402, InvalidData),
        (Version::Tls12, 16408, WouldBlock),
        (Version::Tls12, 16409, InvalidData),
    ] {
        let keys = || match version {
            Version::Tls13 => modern(AES),
            _ => older(AES),
        };
        let [high, low] = size.to_be_bytes();
        let stream = Stalled(io::Cursor::new(vec![23, 3, 3, high, low]));
        let met = Met {
            session: fixture::blank(version, AES),
            resumed: false,
            status: None,
            scheme: None,
            path: Vec::new(),
            asked: None,
            field: 0,
            short: false,
            exporter: None,
        };
        let mut client = Client::new(stream, keys(), keys(), met);
        let error = client.read(&mut [0]).unwrap_err();
        assert_eq!(error.kind(), kind, "{version:?} {size}");
    }
}

#[test]
fn only_the_named_authority_counts() {
    let connect = |roots: Option<&[u8]>| {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let _ = fixture::serve(listener.accept().unwrap().0);
        });
        let stream = std::net::TcpStream::connect(address).unwrap();
        let roots = roots.map(|text| Authorities::read(text).unwrap());
        let settings = Settings {
            trust: roots.as_ref().map_or(Trust::System, Trust::Only),
            ..Settings::default()
        };
        let result = Client::connect(stream, b"127.0.0.1", &settings).map(drop);
        server.join().unwrap();
        match result {
            Ok(()) => true,
            Err(error) => {
                // A small system can have no authorities at all.
                let none = roots.is_none() && error.kind() == std::io::ErrorKind::NotFound;
                assert!(none || matches!(Fault::of(&error), Some(Fault::Untrusted(_))));
                false
            }
        }
    };
    let own = fixture::identity();
    assert!(connect(Some(&own)));
    assert!(!connect(None));
    // The same name with another key: the point that mirrors the generator.
    let other = hex("b01cbd1c01e58065711814b583f061e9d431cca994cea1313449bf97c840ae0a");
    let mut stranger = own.clone();
    let at = own
        .windows(32)
        .position(|w| w[..4] == [0x4f, 0xe3, 0x42, 0xe2]);
    let at = at.unwrap();
    stranger[at..at + 32].copy_from_slice(&other);
    assert!(!connect(Some(&stranger)));
    assert!(Authorities::read(b"no certificate").is_none());
}
