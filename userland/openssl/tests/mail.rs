//! What this command signs and seals, it reads again: the forms whose bytes are new each time.
use bu_case::Fixture;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str, files: &str) -> Self {
        let own = std::env::temp_dir().join(format!("openssl-{name}-{}", std::process::id()));
        fs::create_dir(&own).unwrap();
        Fixture::parse(files).unwrap().materialize(&own).unwrap();
        Self(own)
    }
    /// The status of the command, and what it writes to standard output.
    fn run(&self, line: &str) -> (i32, Vec<u8>) {
        let own = Command::new(env!("CARGO_BIN_EXE_openssl"))
            .args(line.split_whitespace())
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (own.status.code().unwrap(), own.stdout)
    }
    fn good(&self, line: &str) -> Vec<u8> {
        let (status, out) = self.run(line);
        assert_eq!(status, 0, "{line}");
        out
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn change(path: &Path, from: &str, to: &str) {
    let own = fs::read_to_string(path).unwrap();
    assert!(own.contains(from));
    fs::write(path, own.replacen(from, to, 1)).unwrap();
}

#[test]
fn signed_mail_is_verified() {
    let folder = Folder::new("signed", include_str!("../suite/fixtures/mail.json"));
    let text = b"Dear Bob,\n";
    fs::write(folder.path("in"), text).unwrap();
    fs::write(folder.path("mailed"), b"Dear Bob,\r\n").unwrap();
    for command in ["cms", "smime"] {
        for more in [
            "-signer ann.pem -inkey ann.key",
            "-signer eve.pem -inkey eve.key -md sha384",
            "-signer ann.pem -inkey ann.key -signer bob.pem -inkey bob.key -nodetach",
        ] {
            for form in ["SMIME", "PEM", "DER"] {
                let line = format!("{command} -sign -in in {more} -outform {form} -out out");
                folder.good(&line);
                let mut line = format!("{command} -verify -CAfile root.pem -inform {form} -in out");
                if form != "SMIME" && !more.contains("nodetach") {
                    line += " -content mailed";
                }
                let own = folder.good(&line);
                assert_eq!(own.strip_suffix(b"\r\n").unwrap(), &text[..9], "{line}");
            }
        }
        folder.good(&format!(
            "{command} -sign -in in -signer ann.pem -inkey ann.key -out out"
        ));
        change(&folder.path("out"), "Dear", "Near");
        let line = format!("{command} -verify -CAfile root.pem -in out");
        assert_eq!(folder.run(&line).0, 4);
    }
}
/// Keys that sign a text as a whole have no usual digest, and need the attributes.
#[test]
fn keys_that_hash_by_themselves_sign_mail() {
    let folder = Folder::new("whole", include_str!("../suite/fixtures/whole.json"));
    for kind in ["ed25519", "ed448", "ML-DSA-44"] {
        folder.good(&format!(
            "req -x509 -newkey {kind} -noenc -keyout key -out own.pem -subj /CN=own"
        ));
        let sign = "cms -sign -in in -signer own.pem -inkey key -out out";
        for more in ["-md sha512", "-md shake256 -nodetach", "-md sm3 -cades"] {
            folder.good(&format!("{sign} {more}"));
            folder.good("cms -verify -CAfile own.pem -in out");
        }
        folder.good(&format!("{sign} -md sha256"));
        change(&folder.path("out"), "Dear", "Near");
        assert_eq!(folder.run("cms -verify -CAfile own.pem -in out").0, 4);
        for wrong in ["", "-md sha512 -noattr"] {
            assert_eq!(
                folder.run(&format!("{sign} {wrong}")).0,
                3,
                "{kind} {wrong}"
            );
        }
    }
}
#[test]
fn sealed_mail_is_opened() {
    let folder = Folder::new("sealed", include_str!("../suite/fixtures/mail.json"));
    let text = fs::read(folder.path("text.txt")).unwrap();
    let key = "000102030405060708090A0B0C0D0E0F";
    let secret = format!("-secretkey {key} -secretkeyid 01");
    let ways = [
        ("smime", "", "ann.pem", "-recip ann.pem -inkey ann.key"),
        (
            "smime",
            "-des3",
            "ann.pem bob.pem",
            "-recip bob.pem -inkey bob.key",
        ),
        (
            "cms",
            "",
            "ann.pem eve.pem",
            "-recip eve.pem -inkey eve.key",
        ),
        ("cms", "-aes-256-gcm", "bob.pem", "-inkey bob.key"),
        (
            "cms",
            "-keyid -recip ann.pem -keyopt rsa_padding_mode:oaep",
            "",
            "-inkey ann.key",
        ),
        ("cms", "-pwri_password secret", "", "-pwri_password secret"),
        ("cms", &secret, "", &secret),
    ];
    for (command, how, to, with) in ways {
        for form in ["SMIME", "DER"] {
            folder.good(&format!(
                "{command} -encrypt -binary -in text.txt {how} -outform {form} -out out {to}"
            ));
            let line = format!("{command} -decrypt -binary -inform {form} -in out {with}");
            assert_eq!(folder.good(&line), text, "{command} {how} {form}");
        }
    }
}
#[test]
fn a_certificate_of_the_office_is_verified() {
    let folder = Folder::new("office", include_str!("../suite/fixtures/office.json"));
    folder.good("ca -batch -config ca.cnf -in user.csr -out user.pem");
    folder.good("verify -CAfile ca.pem user.pem");
    let serial = String::from_utf8(folder.good("x509 -in user.pem -noout -serial")).unwrap();
    let serial = serial.trim().strip_prefix("serial=").unwrap();
    let book = fs::read_to_string(folder.path("index.txt")).unwrap();
    assert!(book
        .lines()
        .last()
        .unwrap()
        .contains(&format!("\t{serial}\t")));
    folder.good("ca -config ca.cnf -revoke user.pem");
    folder.good("ca -config ca.cnf -gencrl -out ca.crl");
    let line = "verify -CAfile ca.pem -CRLfile ca.crl -crl_check user.pem";
    assert_eq!(folder.run(line).0, 2);
}
