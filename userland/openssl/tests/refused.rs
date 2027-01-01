//! Files that are damaged in one place: the commands say so, and do not take them for good ones.
use bu_case::Fixture;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Folder {
    fn new(name: &str) -> Self {
        let own = std::env::temp_dir().join(format!("openssl-{name}-{}", std::process::id()));
        fs::create_dir(&own).unwrap();
        let files = Fixture::parse(include_str!("../suite/fixtures/pki.json"));
        files.unwrap().materialize(&own).unwrap();
        Self(own)
    }
    /// The status of a command.
    fn run(&self, line: &str) -> i32 {
        let mut own = Command::new(env!("CARGO_BIN_EXE_openssl"));
        own.args(line.split_whitespace()).current_dir(&self.0);
        own.stdin(Stdio::null()).stdout(Stdio::null());
        own.stderr(Stdio::null()).status().unwrap().code().unwrap()
    }
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }
    fn put(&self, name: &str, raw: &[u8]) {
        fs::write(self.0.join(name), raw).unwrap();
    }
    /// A copy of a file, with the last byte of the first of these parts one higher.
    fn with(&self, name: &str, part: &[u8]) {
        let mut raw = self.read(name);
        let at = raw.windows(part.len()).position(|own| own == part);
        raw[at.unwrap() + part.len() - 1] += 1;
        self.put("bad", &raw);
    }
}

/// A file of authorities counts as a whole: none of it does if one block has no end, or is no
/// certificate.
#[test]
fn authorities_with_a_damaged_one() {
    let folder = Folder::new("authorities");
    let root = folder.read("root.pem");
    let verify = |more: &[u8]| {
        folder.put("bad", &[&root[..], more].concat());
        folder.run("verify -CAfile bad root.pem")
    };
    assert_eq!(verify(b"and some text\n"), 0);
    let empty = b"-----BEGIN CERTIFICATE-----\nMAA=\n-----END CERTIFICATE-----\n";
    for more in [&root[..root.len() / 2], empty, b"-----BEGIN X-----\n"] {
        assert_ne!(verify(more), 0);
    }
}
/// What is signed names an algorithm that the issuer's key can have made.
#[test]
fn certificates_that_disagree() {
    let folder = Folder::new("disagree");
    assert_eq!(folder.run("x509 -in root.pem -outform DER -out own"), 0);
    assert_eq!(folder.run("verify -CAfile own own"), 0);
    // ECDSA with another hash, and with one that has no name. The signature of a root is not read.
    for (last, status) in [(2, 0), (9, 2)] {
        let mut raw = folder.read("own");
        let name = b"\x2a\x86\x48\xce\x3d\x04\x03";
        let at = raw.windows(name.len()).position(|own| own == name).unwrap();
        raw[at + name.len()] = last;
        folder.put("bad", &raw);
        assert_eq!(folder.run("verify -CAfile bad bad"), status, "{last}");
    }
    let raw = folder.read("own");
    folder.put("bad", &raw[..raw.len() - 1]);
    assert_ne!(folder.run("x509 -in bad -noout"), 0);
    folder.put("bad", &[&raw[..], b"\0"].concat());
    assert_ne!(folder.run("verify -CAfile bad bad"), 0);
}
/// A signature is a number of whole bytes.
#[test]
fn signatures_that_end_within_a_byte() {
    let folder = Folder::new("bits");
    assert_eq!(folder.run("x509 -in server.pem -outform DER -out own"), 0);
    let verify = "verify -CAfile root.pem -untrusted int.pem";
    assert_eq!(folder.run(&format!("{verify} own")), 0);
    let mut raw = folder.read("own");
    let last = raw.len() - 1;
    // The signature is the last part, and its first byte says how many bits do not count.
    let at = (0..last).rev().find(|at| raw[*at..].starts_with(&[3, (last - at - 1) as u8, 0]));
    raw[at.unwrap() + 2] = 1;
    assert_eq!(raw[last] & 1, 0);
    folder.put("bad", &raw);
    assert_eq!(folder.run("x509 -in bad -noout"), 0);
    assert_eq!(folder.run(&format!("{verify} bad")), 2);
}
/// The signer's digest stands at the beginning of the message too, for who reads it in one pass.
#[test]
fn a_digest_that_nobody_announced() {
    let folder = Folder::new("digest");
    let sign = "cms -sign -in pass.txt -signer server.pem -inkey rsa.key -outform DER -nodetach \
                -md sha256 -out own";
    assert_eq!(folder.run(sign), 0);
    let check = "cms -verify -noverify -inform DER -out out -in";
    assert_eq!(folder.run(&format!("{check} own")), 0);
    folder.with("own", b"\x60\x86\x48\x01\x65\x03\x04\x02\x01");
    assert_eq!(folder.run(&format!("{check} bad")), 4);
}
#[test]
fn settings_that_say_nothing() {
    let folder = Folder::new("settings");
    let ask = |text: &str| {
        folder.put("bad", text.as_bytes());
        folder.run("req -new -key p256.key -config bad -out out")
    };
    let good = "[req]\ndistinguished_name=dn\nprompt=no\n[dn]\nCN=a\n";
    assert_eq!(ask(good), 0);
    for start in [
        "openssl_conf=\n",
        "openssl_conf=o\n",
        "openssl_conf=o\n[o]\nx=req\n",
        "a:b=c\n",
    ] {
        assert_eq!(ask(&format!("{start}{good}")), 1, "{start}");
    }
    assert_eq!(ask(good.trim_end_matches("CN=a\n")), 1);
}
/// An attribute of a bag whose kind is no object identifier.
#[test]
fn a_store_with_a_damaged_attribute() {
    let folder = Folder::new("store");
    let make = "pkcs12 -export -in self.pem -inkey rsa.key -name a -nomac -keypbe NONE \
                -certpbe NONE -passout pass: -out own";
    assert_eq!(folder.run(make), 0);
    let read = "pkcs12 -passin pass: -nodes -in";
    assert_eq!(folder.run(&format!("{read} own")), 0);
    // friendlyName, 1.2.840.113549.1.9.20, whose last part gets a first byte of 128.
    let mut raw = folder.read("own");
    let name = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x14";
    let at = raw.windows(name.len()).position(|own| own == name).unwrap();
    raw[at + 7] = 0x80;
    folder.put("bad", &raw);
    assert_eq!(folder.run(&format!("{read} bad")), 1);
}
