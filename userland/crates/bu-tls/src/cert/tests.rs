use super::*;
use crate::Authorities;

/// The rules for the chain of a server.
pub(super) fn usual(now: i64) -> Rules {
    Rules {
        now,
        signs: true,
        ..Rules::default()
    }
}
fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn tlv(tag: u8, contents: &[&[u8]]) -> Vec<u8> {
    let body = contents.concat();
    let mut out = vec![tag];
    match body.len() {
        n @ 0..=127 => out.push(n as u8),
        n @ 128..=255 => out.extend([129, n as u8]),
        n => {
            out.push(130);
            out.extend((n as u16).to_be_bytes());
        }
    }
    out.extend(body);
    out
}

fn certificate(key: &[u8], ca: bool, signature: &[u8]) -> Vec<u8> {
    let extension = if ca {
        bytes("300f0603551d130101ff040530030101ff")
    } else {
        bytes("300c0603551d1104053003820142")
    };
    made(key, &extension, b"301201000000Z", signature)
}
fn made(key: &[u8], extension: &[u8], end: &[u8], signature: &[u8]) -> Vec<u8> {
    let algorithm = bytes("300a06082a8648ce3d040302");
    let name = bytes("300c310a300806035504030c0141");
    let validity = tlv(48, &[b"\x17\r201201000000Z", &tlv(23, &[end])]);
    let spki = tlv(
        48,
        &[
            &bytes(match key.len() {
                97 => "301006072a8648ce3d020106052b81040022",
                65 => "301306072a8648ce3d020106082a8648ce3d030107",
                _ => "300d06092a864886f70d0101010500",
            }),
            &tlv(3, &[&[0], key]),
        ],
    );
    let extensions = tlv(0xa3, &[&tlv(48, &[extension])]);
    let tbs = tlv(
        48,
        &[
            &bytes("a003020102020101"),
            &algorithm,
            &name,
            &validity,
            &name,
            &spki,
            &extensions,
        ],
    );
    tlv(48, &[&tbs, &algorithm, &tlv(3, &[&[0], signature])])
}

fn check(chain: &[Vec<u8>], scheme: u16, message: &[u8], signature: &[u8]) -> io::Result<()> {
    let proof = Proof {
        modern: true,
        scheme,
        message,
        signature,
    };
    proven(chain, &proof)
}

/// The signature that an elliptic curve key makes, checked against the
/// certificate (RFC 5915 and RFC 6979).
fn sign(cert: &[u8], curve: &str, scalar: &str, scheme: u16) -> Vec<u8> {
    let key = tlv(
        48,
        &[
            &[2, 1, 1],
            &tlv(4, &[&bytes(scalar)]),
            &tlv(0xa0, &[&bytes(curve)]),
        ],
    );
    let identity = crate::Identity::read(cert, &key).unwrap();
    identity.sign(scheme, b"sample").unwrap()
}

// RFC 6979 A.2.5. Even with trust and identity checks disabled, the
// server must prove possession of its private key over the transcript.
#[test]
fn transcript_signature_is_mandatory() {
    let key=bytes("0460FED4BA255A9D31C961EB74C6356D68C049B8923B61FA6CE669622E60F29FB67903FE1008B8BC99A41AE9E95628BC64F2F1B20C2D7E9F5177A3C294D4462299");
    let sig=bytes("3046022100EFD48B2AACB6A8FD1140DD9CD45E81D69D2C877B56AAF991C34D0EA84EAF3716022100F7CB1C942D657C41D436C7A1B6E29F65F3E900DBB9AFF4064DC4AB2F843ACDA8");
    let chain = [certificate(&key, false, &sig)];
    check(&chain, 0x403, b"sample", &sig).unwrap();
    assert!(check(&chain, 0x403, b"other", &sig).is_err());
    assert!(check(&chain, 0x804, b"sample", &sig).is_err());
    // The same key's SHA-384 signature is good for X.509, but scheme 0x0503
    // is only for P-384 keys (RFC 8446 section 4.2.3).
    let long = bytes("304402200EAFEA039B20E9B42309FB1D89E213057CBF973DC0CFC8F129EDDDC800EF771902204861F0491E6998B9455193E34E7B0D284DDD7149A74B95B9261F13ABDE940954");
    let leaf = Certificate::parse(&chain[0]).unwrap();
    assert!(leaf.key.verifies(Algorithm::Ec(384), b"sample", &long));
    assert!(check(&chain, 0x503, b"sample", &long).is_err());
    let (curve, scalar) = (
        "06082a8648ce3d030107",
        "C9AFA9D845BA75166B5C215767B1D6934E50C3DB36E89B127B8A622B120F6721",
    );
    assert_eq!(sign(&chain[0], curve, scalar, 0x403), sig);
    assert_eq!(sign(&chain[0], curve, scalar, 0x503), long);
}

// RFC 6979 A.2.6. X.509 can use either digest with this issuer key,
// but TLS 1.3 binds CertificateVerify's digest to the named curve.
#[test]
fn p384_rfc6979() {
    let key = bytes(concat!(
        "04EC3A4E415B4E19A4568618029F427FA5DA9A8BC4AE92E02E06AAE5286B300C64DEF8F0EA9055866064A254515480BC13",
        "8015D9B72D7D57244EA8EF9AC0C621896708A59367F9DFB9F54CA84B3F1C9DB1288B231C3AE0D4FE7344FD2533264720"
    ));
    let sig = bytes(concat!(
        "306602310094EDBB92A5ECB8AAD4736E56C691916B3F88140666CE9FA73D64C4EA95AD133C81A648152E44ACF96E36DD1E80FABE46",
        "02310099EF4AEB15F178CEA1FE40DB2603138F130E740A19624526203B6351D0A3A94FA329C145786E679E7B82C71A38628AC8"
    ));
    let short = bytes(concat!(
        "3065023021B13D1E013C7FA1392D03C5F99AF8B30C570C6F98D4EA8E354B63A21D3DAA33BDE1E888E63355D92FA2B3C36D8FB2CD",
        "023100F3AA443FB107745BF4BD77CB3891674632068A10CA67E3D45DB2266FA7D1FEEBEFDC63ECCD1AC42EC0CB8668A4FA0AB0"
    ));
    let chain = [certificate(&key, false, &sig)];
    check(&chain, 0x503, b"sample", &sig).unwrap();
    assert!(check(&chain, 0x503, b"other", &sig).is_err());
    let leaf = Certificate::parse(&chain[0]).unwrap();
    assert!(leaf.key.verifies(Algorithm::Ec(256), b"sample", &short));
    assert!(check(&chain, 0x403, b"sample", &short).is_err());
    let (curve, scalar) = (
        "06052b81040022",
        concat!(
            "6B9D3DAD2E1B8C1C05B19875B6659F4DE23C3B667BF297BA",
            "9AA47740787137D896D5724E4C70A825F872C9EA60D2EDF5"
        ),
    );
    assert_eq!(sign(&chain[0], curve, scalar, 0x503), sig);
    assert_eq!(sign(&chain[0], curve, scalar, 0x403), short);
}

#[test]
fn issuer_key_and_name_and_validity_are_required() {
    let key=bytes("0460FED4BA255A9D31C961EB74C6356D68C049B8923B61FA6CE669622E60F29FB67903FE1008B8BC99A41AE9E95628BC64F2F1B20C2D7E9F5177A3C294D4462299");
    // Synthetic CA with public point G, d = k = 1 for this test only.
    // r = G.x, s = (SHA256(TBSCertificate) + r) mod n.
    let ca=bytes("046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5");
    let sig=bytes("304402206b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296022070e9703f4dd810cdebf8cb7f81623b92167846afc8cbce906e81c0fd0a4747e4");
    let raw = certificate(&key, false, &sig);
    let leaf = Certificate::parse(&raw).unwrap();
    assert!(leaf.matches(b"B"));
    assert!(!leaf.matches(b"A"));
    let chain = [raw.clone()];
    let roots = [certificate(&ca, true, &sig)];
    let now = 1_700_000_000;
    let judge = |chain: &[Vec<u8>], roots: &[Vec<u8>], now| {
        path::judge(chain, roots, None, &usual(now)).map(|path| path.len())
    };
    assert_eq!(judge(&chain, &roots, now), Ok(2));
    assert_eq!(judge(&chain, &roots, leaf.end + 1), Err(10));
    assert_eq!(judge(&chain, &roots, leaf.start - 1), Err(9));
    // Issuer and subject have the same name here.
    assert_eq!(judge(&chain, &[], now), Err(18));
    let sent = [raw.clone(), roots[0].clone()];
    assert!(judge(&sent, &[], now).is_err());
    assert_eq!(judge(&sent, &chain, now), Ok(1));
    let other = certificate(&key, true, &sig);
    assert_eq!(judge(&chain, &[other], now), Err(7));
    let server = certificate(&ca, false, &sig);
    assert_eq!(judge(&chain, &[server], now), Err(79));
}

/// The names in subjectAltName for a caller that leaves them to this crate.
#[test]
fn names_have_to_be_whole() {
    let key = bytes("046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5");
    let with = |names: &[u8]| {
        let list = tlv(4, &[&tlv(48, &[names])]);
        let extension = tlv(48, &[&bytes("0603551d11"), &list]);
        made(&key, &extension, b"301201000000Z", &[0])
    };
    let fine = with(b"\x82\x05*.A.B");
    // Something that ends too early follows the name.
    let cut = with(b"\x82\x05*.A.B\x82\x09C");
    for (raw, host, want) in [
        (&fine, &b"x.a.b"[..], true),
        (&fine, b"x.a.b.", true),
        (&fine, b"x_y.a.b", false),
        (&cut, b"x.a.b", false),
    ] {
        let leaf = Certificate::parse(raw).unwrap();
        assert!(leaf.naming(host).fits());
        assert_eq!(leaf.matches(host), want);
    }
}

/// The first fault ends a connection, and `Judge::Noted` tells all of them.
#[test]
fn all_doubts() {
    use crate::{Doubts, Fault::Untrusted};
    use Reason::{Name, Path};
    let key = bytes("0460FED4BA255A9D31C961EB74C6356D68C049B8923B61FA6CE669622E60F29FB67903FE1008B8BC99A41AE9E95628BC64F2F1B20C2D7E9F5177A3C294D4462299");
    // As in the test above, the authority made the signature of `leaf` alone.
    let ca=bytes("046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5");
    let sig=bytes("304402206b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296022070e9703f4dd810cdebf8cb7f81623b92167846afc8cbce906e81c0fd0a4747e4");
    let (years, over) = (b"301201000000Z", b"211201000000Z");
    let san = bytes("300c0603551d1104053003820142");
    let leaf = [certificate(&key, false, &sig)];
    let old = [made(&key, &san, over, &sig)];
    // Its key only takes secrets, and signs nothing.
    let usage = bytes("300b0603551d0f040403020520");
    let sealer = [made(&key, &[san.clone(), usage].concat(), years, &sig)];
    let root = [certificate(&ca, true, &sig)];
    let ended = bytes("300f0603551d130101ff040530030101ff");
    let ended = [made(&ca, &ended, over, &sig)];
    let none = [];
    let all = |path, date, name| Doubts { path, date, name };
    for (chain, roots, host, first, doubts) in [
        (&leaf, &root[..], b"B", None, Doubts::default()),
        (
            &leaf,
            &none,
            b"C",
            Some(Path(18)),
            all(Some(18), None, true),
        ),
        (&leaf, &root, b"C", Some(Name), all(None, None, true)),
        (
            &old,
            &none,
            b"B",
            Some(Path(18)),
            all(Some(18), Some(10), false),
        ),
        (
            &old,
            &none,
            b"C",
            Some(Path(18)),
            all(Some(18), Some(10), true),
        ),
        // The certificate of a server vouches for itself, or is no authority.
        (&leaf, &leaf, b"B", None, all(Some(79), None, false)),
        (&sealer, &sealer, b"B", None, all(Some(26), None, false)),
        // The dates of an authority are not those of the certificate.
        (
            &leaf,
            &ended,
            b"B",
            Some(Path(10)),
            all(Some(20), None, false),
        ),
    ] {
        let roots = Authorities::new(roots.to_vec());
        let judge = Judge::Roots(&roots, None);
        let settings = crate::Settings::default();
        let found = trusted(chain, host, &settings, true, judge);
        let found = found.map_err(|e| crate::Fault::of(&e));
        let found = found.map_or_else(|fault| fault, |_| None);
        assert_eq!(found, first.map(Untrusted));
        for signs in [true, false] {
            // The secret of the last one is enough where the server signs nothing.
            let path = doubts.path.map(|code| match code {
                26 if !signs => 79,
                code => code,
            });
            let noted = Cell::default();
            trusted(chain, host, &settings, signs, Judge::Noted(&judge, &noted)).unwrap();
            assert_eq!(noted.get(), Doubts { path, ..doubts });
        }
    }
    // The certificate ends in December 2030. The clock is asked first, and then what is known of
    // the time, which ends no certificate. A name that is wrong is told once the date is right.
    let roots = Authorities::new(root.to_vec());
    let (lost, good, late) = (1000, 1_900_000_000, 4_000_000_000);
    for (clock, since, host, fault) in [
        (good, late, b"B", None),
        (lost, good, b"B", None),
        (lost, good, b"C", Some(Untrusted(Name))),
        (lost, late, b"B", Some(Untrusted(Path(9)))),
        (lost, i64::MIN, b"B", Some(Untrusted(Path(9)))),
        (late, good, b"B", Some(Untrusted(Path(10)))),
    ] {
        let settings = crate::Settings { since, ..Default::default() };
        let judge = Judge::Roots(&roots, None);
        let found = trusted_by(clock, &leaf, host, &settings, true, judge);
        assert_eq!(found.err().and_then(|e| crate::Fault::of(&e)), fault, "{clock} {since}");
    }
}

/// A caller that looks at the name itself takes a common name too, so the system
/// has to see a certificate that has nothing else.
#[cfg(target_os = "macos")]
#[test]
fn the_system_sees_a_common_name() {
    let key = bytes("046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5");
    // The one is for A by its common name alone, and the other for B.
    let chains = [true, false].map(|ca| [certificate(&key, ca, &[0])]);
    let settings = crate::Settings {
        unnamed: true,
        ..Default::default()
    };
    for (chain, host) in chains.iter().zip([b"A", b"B"]) {
        assert!(naming(chain, host).fits());
        let error = trusted(chain, host, &settings, true, Judge::System(None)).unwrap_err();
        let fault = crate::Fault::of(&error);
        assert!(matches!(
            fault,
            Some(crate::Fault::Untrusted(Reason::Path(_)))
        ));
    }
}

// The RSA key of RFC 7520 section 3.4.
const MODULUS: &str = concat!(
    "9f810fb4038273d02591e4073f31d2b6001b82cedb4d92f050165d47cfcab8a3",
    "c41cb778ac7553793f8ef975768d1a2374d8712564c3bcd77b9ea43454489940",
    "7cff0099920a931a24c4414852ab29bdb0a95c0653f36c60e60bf90b6258dda5",
    "6f37047ba5c2d1d029af9c9d40bac7aa41c78a0dd1068add699e808fea011ea1",
    "441d8a4f7bb4e97be39f55f1ddd44e9c4ba335159703d4d34b603e65147a4f23",
    "d6d3c0996c75edee846a82d190ae10783c961cf0387aed2106d2d0555b6fd937",
    "fad5535387e0ff72ffbe78941402b0b822ea2a74b6058c1dabf9b34a76cb63b8",
    "7faa2c6847b8e2837fff91186e6b1c14911cf989a89092a81ce601ddacd3f9cf",
);
const EXPONENT: &str = concat!(
    "6d6502f41f84151228f24a467e1d19bb218fbcc34abd858db41fe29221fd936d",
    "1e4fe3b5abf23bf1e8999295f15d0d144c4b362ec3514bef2e25bbd0f80d62ae",
    "4c0c48c90ad49dd74c681dae10a4bbd81195d63bb0d03f00a64687e43aeb5ff8",
    "dab20d2d109ef16fa7677e2e8bfa8e7e42e72bd4160c3aa9688b00f9b3305964",
    "8316ed8c5016309074cc1332d81aa39ed389e8a9eab5844c414c704e05d90c5e",
    "2b85854ab5054ea5f83a84896c6a83cdac5edda1f8b3274f7d38e80398268462",
    "a33ef9b525107c60ac8564c19cfe6e0e3775f242a1cafd3b9617d225dacf74ce",
    "4f972976d61b057f82ff9870aea056aeee076c3df1cfc718d539c3a906b433c1",
);
/// What follows from them: the primes, the exponents for each, and the inverse of the second prime.
const REST: [&str; 5] = [
    concat!(
        "dd297183f0f04d725c6fad3de51a17ca0402019e519c0bd9967a35ca11ed9d47",
        "b1fdfa7b019ffd9d168eec75fff9215f1907aeb5aa364c38c301653856ea64f2",
        "bc3d251d00cd9d0dd9fbee2009abfd60ac986a5e36a4277afd53ec8c84b2787c",
        "50cb7e9f909a7e1922933844b2b9a7747e8bc4eaef44996c3e9e99bfc6d4ab49",
    ),
    concat!(
        "b8a136761f9c4dfe84445e24e1efe3cbbf067cf61421a532a12489b81ce9dc2b",
        "9b937382aacea0ad3f1b47f72ed039b5319c169ad76a0f223de47ad47aadcc3f",
        "5e6f30c38df251d3799bb69662afc2a5bb6a757953384cd6267bcf8c8c92e530",
        "156a01bf263cf7c117bd10fe85da91c47952a80675f76cc1de9545274b3ba457",
    ),
    concat!(
        "07c3d5bd792f26b8f62fe19843bbf7cbdafa2b0e60f526a15c1c2c594ce9d7d4",
        "d596023e615f39ab53486f5af142d0fe22c5d7477f936a77afb913d1b7938139",
        "d88c190a7ca5bb76ea096361f294fc4f719fe4542c7cf4f9e77d13d8172ca0f8",
        "5469e0a73f8f7d0feadbda64e71587a09a74d3d41fd47bc2862c515f9f5e8629",
    ),
    concat!(
        "08b0e60c676e87295cf68eebf38ac45159fba7343a3c5f3763e881671e4d4fe4",
        "e99ce64a175a44ac031578acc5125e350e51c7aaa04b48cd16d6c3856f04f161",
        "66439bab08ea88398936f0406202de09c929b8bfee4fef260187c07c603da5f6",
        "3e7bcffb3c84903111b9ffabcb873f675d42abd02a0b6c9e2fa91d293d5c605f",
    ),
    concat!(
        "dcf8aabd740dd33c0c784fac06f6608b6f3d5cff57090177556a8fccc2a72204",
        "29eff4ee828ebe35904a090b0c7f71da1060634d526cfe370af3e4d15ef68a7b",
        "eed931a423f157c175892cb1bbb434a0c386327e1ad8ac79a0d55adedd707d1c",
        "7f0c601541e9421ec5a02ae3149ea1e99129305eb19ae8ece2a3293f3f1a688e",
    ),
];
/// Its certificate and key, for the fixture.
pub(crate) fn rsa_identity() -> crate::Identity {
    let modulus = [vec![0], bytes(MODULUS)].concat();
    let modulus = tlv(2, &[&modulus]);
    let public = tlv(48, &[&modulus, b"\x02\x03\x01\x00\x01"]);
    let cert = certificate(&public, false, &[0]);
    let private = tlv(2, &[&bytes(EXPONENT)]);
    let rest = REST.map(|own| bu_cipher::der::integer(&bytes(own)));
    let mut parts = vec![&[2, 1, 0], &modulus[..], b"\x02\x03\x01\x00\x01", &private];
    parts.extend(rest.iter().map(Vec::as_slice));
    let key = tlv(48, &parts);
    crate::Identity::read(&cert, &key).unwrap()
}

// Published verification vectors from RFC 7520, figures 3, 11, 12, 18,
// and 19. The JWS signing inputs are ASCII bytes, including the dot.
#[test]
fn rsa_signatures_rfc7520() {
    let modulus = bytes(MODULUS);
    let key = Key::Rsa(&modulus, &[1, 0, 1]);
    let v15 = bytes(concat!(
        "3118dd925cbbffea133d34b70173f8d6240818a6bcd00d19993b95e4c11a1e8c",
        "675b67b9099e4d94ab5a8a7a0598a668a5d1ccd4ed94e26c3325d431f7dea2be",
        "9f37c6e825208ecf3438bce309c1f810e4a01c00efcd7ce615fe12ce09230983",
        "2c92b795f5916be5ed2f446796db98bfbe3a8984e1fea1d10faf0136dd6e48d0",
        "ab5024c90ede5a004eb1f305b52adf5e468e103e871269d9c75c5c67b7c22cf5",
        "4ce911157478f3d074bb96dc84bf75edf1c88ac368b19d8e5b8fc540216fa2f6",
        "69789cd54d76a6874653428b510484fe823e66798a277178b8e6439dde906562",
        "6eb21678d40c5ffdf7087bcbbd8a91fce28828ade7bbbe36d4e72d7c903aae0e",
    ));
    let pss = bytes(concat!(
        "72edb6781aa46032a02254e9cc35c6bda15fcfa586a33edf50371f4f49243b2e",
        "369a2021daac81ce4d7112c9e4d88a4debeb4f89de95ae494792ab06a83a8709",
        "d3fa3bc4d30797430c8b65955a3aff538b3e971b52b8625123316db5d4bddbd6",
        "5f383e503f1b8a245e40595fcf6f3319656c76234051ff199f23c4815167e38d",
        "9974daa254946606aad84577bc3ff8a343ba7c55dcf44d3af151e4f7966f1df6",
        "c867af695f253f089948ef000d977b3d8c969f1c044e5ac03cd3d2a2349faba2",
        "3f568237fdbf8cb01e41396a447b5f6bae1041252614002354a3db0728bbc61a",
        "34b9339c6c7e75d1ae8662625401f9968f067aa03e227caa3c0d833e5fbd846b",
    ));
    let payload = concat!(
        "SXTigJlzIGEgZGFuZ2Vyb3VzIGJ1c2luZXNzLCBGcm9kbywgZ29pbmcgb3V0IHlv",
        "dXIgZG9vci4gWW91IHN0ZXAgb250byB0aGUgcm9hZCwgYW5kIGlmIHlvdSBkb24n",
        "dCBrZWVwIHlvdXIgZmVldCwgdGhlcmXigJlzIG5vIGtub3dpbmcgd2hlcmUgeW91",
        "IG1pZ2h0IGJlIHN3ZXB0IG9mZiB0by4",
    );
    for (prefix, algorithm, signature) in [
        (
            "eyJhbGciOiJSUzI1NiIsImtpZCI6ImJpbGJvLmJhZ2dpbnNAaG9iYml0b24uZXhhbXBsZSJ9.",
            Algorithm::Pkcs1(256),
            v15,
        ),
        (
            "eyJhbGciOiJQUzM4NCIsImtpZCI6ImJpbGJvLmJhZ2dpbnNAaG9iYml0b24uZXhhbXBsZSJ9.",
            Algorithm::Pss(Terms::usual(384)),
            pss,
        ),
    ] {
        let mut message = [prefix, payload].concat().into_bytes();
        assert!(key.verifies(algorithm, &message, &signature));
        let scheme = match algorithm {
            Algorithm::Pss(_) => 0x805,
            _ => 0x401,
        };
        let own = rsa_identity().sign(scheme, &message).unwrap();
        assert!(key.verifies(algorithm, &message, &own));
        // The older signature has no random salt.
        assert_eq!(own == signature, scheme == 0x401);
        message[0] ^= 1;
        assert!(!key.verifies(algorithm, &message, &signature));
    }
}
/// With 1 the secret would go out as it is, and no real key has an even one.
#[test]
fn exponents_that_hide_nothing() {
    let modulus = tlv(2, &[&[0], &bytes(MODULUS)]);
    for (exponent, want) in [
        (&[1][..], false),
        (&[2], false),
        (&[3], true),
        (&[1, 0, 0], false),
        (&[1, 0, 0, 0, 0, 0, 1], true),
        (&[1, 0, 0, 0, 0, 0, 0, 0, 1], true),
        (&[127; 257], false),
    ] {
        let public = tlv(48, &[&modulus, &tlv(2, &[exponent])]);
        let chain = [certificate(&public, false, &[0])];
        assert_eq!(rsa_key(&chain).is_some(), want, "{exponent:?}");
    }
}

/// tests/data/generate.sh made the chain and the lists, and tells what each
/// has.
#[test]
fn lists_that_revoke() {
    let text = include_str!("../../tests/data/revoked.pem");
    let mut chain = Vec::new();
    import(text.as_bytes(), false, &mut chain);
    let root = [chain.pop().unwrap()];
    let lists: Vec<&str> = text.split_inclusive("-----END X509 CRL-----\n").collect();
    let judge = |names: &[usize], root: &[Vec<u8>]| {
        let text: String = names.iter().map(|at| lists[*at]).collect();
        let lists = Revocations::read(text.as_bytes()).unwrap();
        let now = 1_800_000_000;
        path::judge(&chain, root, Some(&lists), &usual(now)).map(|_| ())
    };
    for (names, verdict) in [
        (&[0, 1][..], Ok(())),
        (&[1, 0], Ok(())),
        // Each certificate below the root needs a list.
        (&[0], Err(3)),
        (&[1], Err(3)),
        (&[0, 2], Err(23)),
        (&[3, 1], Err(23)),
        (&[0, 4], Err(12)),
        (&[0, 5], Err(44)),
    ] {
        assert_eq!(judge(names, &root), verdict, "{names:?}");
    }
    // Trust in the authority below alone does not reach the root. With the root,
    // it does, and so does trust in the server.
    let ([server, middle], [root]) = (&chain[..], &root) else {
        panic!("not two certificates");
    };
    let judge =
        |names, own: &[&Vec<u8>]| judge(names, &own.iter().copied().cloned().collect::<Vec<_>>());
    assert_eq!(judge(&[0, 1], &[middle]), Err(2));
    assert_eq!(judge(&[0, 1], &[server]), Err(20));
    for own in [
        &[middle, root][..],
        &[root, middle],
        &[server, middle, root],
        &[server, root],
    ] {
        assert_eq!(judge(&[0, 1], own), Ok(()));
        assert_eq!(judge(&[0], own), Err(3));
        assert_eq!(judge(&[3, 1], own), Err(23));
    }
    // Issuers follow the certificate that they signed, and a stranger comes last.
    let other = certificate(&[4; 65], true, &[0]);
    for mut mixed in [
        [server, root, middle, &other],
        [server, &other, middle, root],
        [server, middle, &other, root],
    ]
    .map(|own| own.map(Vec::clone))
    {
        line_up(&mut mixed);
        assert!(mixed.iter().eq([server, middle, root, &other]));
    }
    assert!(Revocations::read(text.split("-----BEGIN X509").next().unwrap().as_bytes()).is_none());
    // In the other way, what matters is only whether a list has a certificate.
    for (names, verdict) in [
        (&[1][..], Ok(())),
        (&[0, 4], Ok(())),
        (&[2], Err(23)),
        (&[1, 3], Err(23)),
    ] {
        let text: String = names.iter().map(|at| lists[*at]).collect();
        let lists = Revocations::read(text.as_bytes()).unwrap();
        let root = std::slice::from_ref(root);
        let rules = Rules {
            strict: true,
            ..usual(1_800_000_000)
        };
        let found = path::judge(&chain, root, Some(&lists), &rules);
        assert_eq!(found.map(|_| ()), verdict, "{names:?}");
    }
}

/// Two authorities signed the one below them. As in OpenSSL, the first of the
/// trusted that fits decides, even if its list is out of date.
#[test]
fn crossed_authorities() {
    let text = include_str!("../../tests/data/chain.pem").to_owned();
    let text = text + include_str!("../../tests/data/crossed.pem");
    let mut all = Vec::new();
    import(text.as_bytes(), false, &mut all);
    let [server, middle, root, crossed, other] = &all[..] else {
        panic!("not five certificates");
    };
    let lists = Revocations::read(text.as_bytes()).unwrap();
    for (trusted, lists, verdict) in [
        ([middle, crossed, root, other], Some(&lists), Ok(())),
        ([crossed, middle, root, other], Some(&lists), Err(12)),
        ([crossed, middle, root, other], None, Ok(())),
    ] {
        let chain = [server, middle].map(Vec::clone);
        let trusted = trusted.map(Vec::clone);
        let now = 1_800_000_000;
        let found = path::judge(&chain, &trusted, lists, &usual(now));
        assert_eq!(found.map(|_| ()), verdict);
    }
}

/// Of two authorities with one name, the one whose key made the signature counts, for a
/// connection and for the verify command. An authority that asks for a policy, as a critical
/// extension, is refused by both, since nothing follows policies.
#[test]
fn one_name_for_two() {
    let text = include_str!("../../tests/data/names.pem");
    let mut all = Vec::new();
    import(text.as_bytes(), false, &mut all);
    let [below, twin, other, asked, asks] = &all[..] else {
        panic!("not five certificates");
    };
    let now = 1_800_000_000;
    let alone: &[&Vec<u8>] = &[below];
    for (chain, trusted, verdict) in [
        (alone, vec![twin, other], None),
        (alone, vec![other, twin], None),
        (alone, vec![other], Some(7)),
        (&[asked, asks], vec![other, twin], Some(34)),
    ] {
        let chain: Vec<_> = chain.iter().map(|own| own.to_vec()).collect();
        let trusted: Vec<_> = trusted.into_iter().cloned().collect();
        let found = path::judge(&chain, &trusted, None, &usual(now));
        assert_eq!(found.is_ok(), verdict.is_none());
        let question = super::examine::Question {
            trusted: &trusted,
            others: &chain[1..],
            revoked: None,
            lists: super::examine::Lists::None,
            now: Some(now),
            partial: false,
            whole: true,
            depth: None,
            level: 0,
            purpose: None,
            lenient: false,
            hosts: &[],
            mail: None,
            address: None,
        };
        let answer = super::examine::examine(&chain[0], &question).unwrap();
        let first = answer.events.iter().map(|own| own.0).find(|code| *code != 0);
        assert_eq!(first, verdict);
    }
}

/// tests/data/generate.sh made these with openssl(1ssl), which signed each
/// certificate with its own key.
#[test]
fn keys_of_every_kind() {
    let text = include_str!("../../tests/data/keys.pem");
    let every: Vec<&str> = text
        .split_inclusive("-----END PRIVATE KEY-----\n")
        .collect();
    let schemes: [(&[u16], &[u16]); 8] = [
        (&[0x807], &[0x807]),
        (&[0x808], &[0x808]),
        (&[0x603], &[0x303, 0x403, 0x503, 0x603]),
        (&[0x81a], &[0x303, 0x403, 0x503, 0x603]),
        (
            &[0x804, 0x805, 0x806],
            &[0x301, 0x401, 0x501, 0x601, 0x804, 0x805, 0x806],
        ),
        (&[0x809, 0x80a, 0x80b], &[0x809, 0x80a, 0x80b]),
        (&[0x80a], &[0x80a]),
        (&[0x904], &[]),
    ];
    assert_eq!(every.len(), schemes.len());
    for (at, (text, schemes)) in every.iter().zip(schemes).enumerate() {
        let own = crate::Identity::read(text.as_bytes(), text.as_bytes()).unwrap();
        let cert = Certificate::parse(&own.chain[0]).unwrap();
        assert!(cert.signed_by(&cert), "{at}");
        // The fifth signed itself with SHA-224.
        let strict = Certificate {
            strict: true,
            ..Certificate::parse(&own.chain[0]).unwrap()
        };
        assert_eq!(strict.signed_by(&cert), at != 4, "{at}");
        for (modern, want) in [(true, schemes.0), (false, schemes.1)] {
            let mut found = Vec::new();
            for scheme in crate::hello::SCHEMES {
                if own.scheme(&scheme.to_be_bytes(), modern).is_none() {
                    continue;
                }
                found.push(scheme);
                let signature = own.sign(scheme, b"text").unwrap();
                for (message, fine) in [(b"text", true), (b"next", false)] {
                    let proof = Proof {
                        modern,
                        scheme,
                        message,
                        signature: &signature,
                    };
                    let proven = proven(&own.chain, &proof).is_ok();
                    assert_eq!(proven, fine, "{at} {scheme:x}");
                }
            }
            found.sort();
            assert_eq!(found, want, "{at}");
            assert_eq!(own.schemes(modern), want, "{at}");
        }
    }
}

/// openssl made the question and the answers, as tests/data/generate.sh tells.
#[test]
fn questions_to_a_responder() {
    let text = include_bytes!("../../tests/data/asked.pem");
    let mut chain = Vec::new();
    import(text, false, &mut chain);
    let texts = |kind: &[u8]| -> Vec<Vec<u8>> {
        bu_cipher::pem::texts(text)
            .into_iter()
            .filter(|(label, _)| *label == kind)
            .map(|(_, body)| bu_cipher::pem::decode(body).unwrap())
            .collect()
    };
    let [certificate, issuer] = &chain[..] else {
        panic!("not two certificates");
    };
    // Whoever did not sign it is no issuer.
    assert_eq!(Inquiry::new(certificate, &[certificate.clone()]), None);
    let inquiry = Inquiry::new(certificate, &[certificate.clone(), issuer.clone()]).unwrap();
    assert_eq!(inquiry, Inquiry::along(&chain)[0]);
    assert_eq!(inquiry.responder(), Some(&b"http://127.0.0.1/ask"[..]));
    assert_eq!(vec![inquiry.request()], texts(b"OCSP REQUEST"));
    let answers = texts(b"OCSP RESPONSE");
    let now = 1_800_000_000;
    let read = |raw: &[u8], is_checked| {
        let answer = status::answer(raw, &chain, now, is_checked);
        (answer.status, answer.until.map(|until| until > now))
    };
    assert_eq!(read(&answers[0], true), (Status::Good, Some(true)));
    assert_eq!(read(&answers[1], true), (Status::Good, None));
    let (status, until) = read(&answers[2], true);
    assert!(matches!(status, Status::Revoked(_)) && until == Some(true));
    // One with a signature that is wrong counts only for those who do not look at it.
    let mut forged = answers[0].clone();
    let own = Certificate::parse(issuer).unwrap().raw.len();
    let last = forged.len() - own - 12;
    forged[last] ^= 1;
    assert_eq!(read(&forged, true).0, Status::Unsigned);
    assert_eq!(read(&forged, false), (Status::Good, Some(true)));
}

/// A scheme for keys for RSASSA-PSS alone fixes the digest, that of the mask, and the salt, so a key
/// with other limits has none (RFC 8446 section 4.2.3).
#[test]
fn schemes_of_limited_keys() {
    let schemes = |only: Option<Terms>| -> Vec<u16> {
        let key = Key::Pss(&[1; 256], &[1, 0, 1], only);
        let all = [true, false].map(|modern| {
            let fits = |scheme: &u16| fitting(*scheme, &key, modern).is_some();
            (0..=u16::MAX).filter(fits).collect::<Vec<_>>()
        });
        assert_eq!(all[0], all[1]);
        all[0].clone()
    };
    let usual = Terms::usual(256);
    assert_eq!(schemes(None), [0x809, 0x80a, 0x80b]);
    assert_eq!(schemes(Some(usual)), [0x809]);
    assert_eq!(schemes(Some(Terms { salt: 20, ..usual })), [0x809]);
    assert_eq!(schemes(Some(Terms { salt: 33, ..usual })), []);
    assert_eq!(schemes(Some(Terms { mask: 160, ..usual })), []);
    assert_eq!(schemes(Some(Terms { mask: 384, ..usual })), []);
    assert_eq!(schemes(Some(Terms::LEFT_OUT)), []);
}
