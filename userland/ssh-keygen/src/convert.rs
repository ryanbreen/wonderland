//! Public keys in other forms: RFC 4716, SubjectPublicKeyInfo (RFC 5280), and RSAPublicKey (RFC
//! 8017), and the public key of a private one.
use crate::{
    fatal, load,
    options::{Form, Options},
    print, show, there, wanted, why, Result,
};
use bu_cipher::{
    der::{integer, sequence, value, Der},
    ec, pem,
    private::{EC, RSA},
};
use bu_ssh::{
    key::{bits, encode, title},
    kind,
    wire::{Fields, Put},
    Kind,
};
use std::fs;

pub fn public(options: &Options) -> Result<()> {
    let file = there(options)?;
    let name = file.display().to_string();
    let prompt = format!("Enter passphrase for \"{name}\": ");
    let failed = format!("Load key \"{name}\"");
    let (key, _) = load(&file, options.old.as_deref(), &prompt, &failed)?;
    let note = crate::shown(key.comment().unwrap_or_default());
    let line = plain(key.public());
    print(format!("{line} {note}").trim_end_matches(' '))?;
    print("\n")
}
/// A public key as the line of a file has it, without a comment.
pub fn plain(key: &[u8]) -> String {
    let name = Fields(key).string().unwrap_or_default();
    String::from_utf8_lossy(&[name, b" ", &encode(key)].concat()).into_owned()
}

const CURVES: [(Kind, ec::Name); 3] = [
    (Kind::P256, ec::Name::P256),
    (Kind::P384, ec::Name::P384),
    (Kind::P521, ec::Name::P521),
];

pub fn export(options: &Options) -> Result<()> {
    let file = wanted(options)?;
    let key = show::public(&file)?;
    let key = key.ok_or_else(|| {
        let file = file.display();
        fatal(&format!("Load key \"{file}\": invalid format"))
    })?;
    let unfit = |what: &str| {
        let title = title(&key);
        fatal(&format!("{what}: unsupported key type {title}"))
    };
    let text = match options.form {
        Form::Usual => {
            let (user, machine) = (&options.who.user, &options.who.machine);
            let own = [&user[..], b"@", machine].concat();
            let own = crate::shown(&own);
            let (bits, title) = (bits(&key), title(&key));
            let note = format!("{bits}-bit {title}, converted by {own} from OpenSSH");
            // A line has at most 72 bytes (section 3.3).
            let note: String = note.chars().take(60).collect();
            let text = encode(&key);
            let lines = text.chunks(70).map(String::from_utf8_lossy);
            let lines: String = lines.map(|line| line.into_owned() + "\n").collect();
            format!("{BEGIN}\nComment: \"{note}\"\n{lines}{END}\n")
        }
        Form::Pkcs8 => {
            let raw = info(&key).ok_or_else(|| unfit("do_convert_to_pkcs8"))?;
            pem::encode("PUBLIC KEY", &raw)
        }
        Form::Pem => match numbers(&key) {
            Some((n, e)) => {
                let raw = sequence(&[&integer(n), &integer(e)]);
                pem::encode("RSA PUBLIC KEY", &raw)
            }
            None => {
                let raw = info(&key).ok_or_else(|| unfit("do_convert_to_pem"))?;
                pem::encode("PUBLIC KEY", &raw)
            }
        },
    };
    print(&text)
}
const BEGIN: &str = "---- BEGIN SSH2 PUBLIC KEY ----";
const END: &str = "---- END SSH2 PUBLIC KEY ----";

/// The modulus and the exponent of an RSA key.
fn numbers(key: &[u8]) -> Option<(&[u8], &[u8])> {
    if kind(key)? != Kind::Rsa {
        return None;
    }
    let mut fields = Fields(key);
    fields.string().ok()?;
    let e = fields.integer().ok()?;
    Some((fields.integer().ok()?, e))
}
/// The key as SubjectPublicKeyInfo.
fn info(key: &[u8]) -> Option<Vec<u8>> {
    let bits = |own: &[u8]| value(3, &[&[0], own].concat());
    if let Some((n, e)) = numbers(key) {
        let algorithm = sequence(&[&value(6, RSA), &value(5, &[])]);
        let own = sequence(&[&integer(n), &integer(e)]);
        return Some(sequence(&[&algorithm, &bits(&own)]));
    }
    let kind = kind(key)?;
    let (_, curve) = CURVES.iter().find(|(own, _)| *own == kind)?;
    let mut fields = Fields(key);
    fields.string().and_then(|_| fields.string()).ok()?;
    let algorithm = sequence(&[&value(6, EC), &value(6, curve.oid())]);
    Some(sequence(&[&algorithm, &bits(fields.string().ok()?)]))
}

pub fn import(options: &Options) -> Result<()> {
    let file = wanted(options)?;
    let name = file.display();
    let text = fs::read(&file);
    let text = text.map_err(|error| fatal(&format!("ssh-keygen: {name}: {}", why(&error))))?;
    let blocks = || pem::blocks(&text).into_iter();
    let block = |label: &[u8]| blocks().find(|(own, _)| *own == label)?.1;
    let key = match options.form {
        Form::Usual => older(&text).ok_or("do_convert_from_ssh2: parse key: invalid format".into()),
        Form::Pkcs8 => block(b"PUBLIC KEY")
            .and_then(|raw| from_info(&raw))
            .ok_or_else(|| {
                format!("do_convert_from_pkcs8: {name} is not a recognised public key format")
            }),
        Form::Pem => block(b"RSA PUBLIC KEY")
            .and_then(|raw| rsa(Der::sequence(&raw)?))
            .ok_or("do_convert_from_pem: unrecognised raw private key format".into()),
    };
    let key = key.map_err(|why| fatal(&why))?;
    print(&format!("{}\n", plain(&key)))
}
/// The key of a file of RFC 4716, whose headers can go on in the next line.
fn older(text: &[u8]) -> Option<Vec<u8>> {
    let mut lines = text.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
    lines.find(|line| *line == BEGIN.as_bytes())?;
    let mut digits = Vec::new();
    let mut header = false;
    let mut ended = false;
    for line in lines {
        if line == END.as_bytes() {
            ended = true;
            break;
        }
        let more = line.ends_with(b"\\");
        if !header && !line.contains(&b':') {
            digits.extend(line);
        }
        header = more && (header || line.contains(&b':'));
    }
    let key = pem::decode(&digits).filter(|_| ended)?;
    whole(&key).then_some(key)
}
/// Whether the bytes are a key of a kind that is known here, and nothing more.
fn whole(key: &[u8]) -> bool {
    let parts = match kind(key) {
        None => return false,
        Some(Kind::Ed25519) => 2,
        Some(_) => 3,
    };
    let mut fields = Fields(key);
    (0..parts).all(|_| fields.string().is_ok()) && fields.0.is_empty()
}
fn rsa(mut own: Der) -> Option<Vec<u8>> {
    let (n, e) = (own.integer()?, own.integer()?);
    own.end()?;
    let mut key = Vec::new();
    key.string(b"ssh-rsa");
    key.integer(e);
    key.integer(n);
    Some(key)
}
fn from_info(raw: &[u8]) -> Option<Vec<u8>> {
    let mut info = Der::sequence(raw)?;
    let mut algorithm = info.seq()?;
    let own = info.aligned_bits()?;
    match algorithm.oid()? {
        RSA => rsa(Der::sequence(own)?),
        EC => {
            let curve = algorithm.oid()?;
            let (kind, curve) = CURVES.iter().find(|(_, own)| own.oid() == curve)?;
            // An uncompressed point.
            if own.first() != Some(&4) || own.len() != 2 * curve.size() + 1 {
                return None;
            }
            let name = kind.algorithms().as_bytes();
            let mut key = Vec::new();
            key.string(name);
            key.string(&name[name.len() - 8..]);
            key.string(own);
            Some(key)
        }
        _ => None,
    }
}
