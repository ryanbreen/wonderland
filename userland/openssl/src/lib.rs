//! The openssl command (openssl(1ssl) and the pages of its commands), written from the manual
//! pages, the RFCs, and what the command of Debian prints. The cryptography, certificates, and TLS
//! are those of bu-cipher, bu-hash, and bu-tls.
#![forbid(unsafe_code)]

mod args;
mod asn1parse;
mod base64;
mod ca;
mod ciphers;
mod cmp;
mod cms;
mod config;
mod crl;
#[cfg(test)]
mod damaged;
mod dgst;
mod digests;
mod enc;
mod errstr;
mod ext;
mod files;
mod generate;
mod info;
mod kdf;
mod keygen;
mod keys;
mod keytool;
mod lists;
mod mac;
mod make;
mod modules;
mod names;
mod ocsp;
mod params;
mod passwd;
mod pkcs12;
mod pkeyutl;
mod pss;
mod rehash;
mod req;
mod s_client;
mod s_server;
mod s_time;
mod session;
mod speed;
mod spkac;
mod srp;
mod store;
mod text;
mod tls;
mod trust;
mod ts;
mod verify;
mod web;
mod x509;

use std::{ffi::OsString, process::ExitCode};

/// Why a command ends early: a line for standard error, if there is anything left to say, and the
/// exit status.
#[derive(Debug)]
pub struct Fault {
    text: String,
    status: u8,
}
pub type Result<T> = std::result::Result<T, Fault>;
fn fault(text: impl Into<String>) -> Fault {
    Fault {
        text: text.into(),
        status: 1,
    }
}
fn fail<T>(text: impl Into<String>) -> Result<T> {
    Err(fault(text))
}
fn help(usage: &str, about: &str, tables: &[&[args::Row]]) -> Result<()> {
    tell(&args::help(usage, about, tables))
}
/// Scripts look for the help of this program among the messages.
fn tell(text: &str) -> Result<()> {
    use std::io::Write;
    let sent = bu_sys::messages().lock().write_all(text.as_bytes());
    sent.or_else(|_| fail(""))
}

type Run = fn(&[OsString]) -> Result<()>;
/// The commands, in the order of a list.
const COMMANDS: [(&str, Run); 54] = [
    ("asn1parse", asn1parse::main),
    ("ca", ca::main),
    ("ciphers", info::ciphers),
    ("cmp", cmp::main),
    ("cms", cms::cms),
    ("crl", crl::main),
    ("crl2pkcs7", cms::crl2pkcs7),
    ("dgst", dgst::main),
    ("dhparam", params::dhparam),
    ("dsa", params::dsa),
    ("dsaparam", params::dsaparam),
    ("ec", keytool::ec),
    ("ecparam", keytool::ecparam),
    ("enc", enc::main),
    ("engine", modules::engine),
    ("errstr", errstr::main),
    ("fipsinstall", modules::fipsinstall),
    ("gendsa", params::gendsa),
    ("genpkey", keygen::genpkey),
    ("genrsa", keygen::genrsa),
    ("help", info::help),
    ("info", info::info),
    ("kdf", kdf::main),
    ("list", lists::list),
    ("mac", mac::main),
    ("nseq", cms::nseq),
    ("ocsp", ocsp::main),
    ("passwd", passwd::main),
    ("pkcs12", pkcs12::main),
    ("pkcs7", cms::pkcs7),
    ("pkcs8", keytool::pkcs8),
    ("pkey", keytool::pkey),
    ("pkeyparam", params::pkeyparam),
    ("pkeyutl", pkeyutl::main),
    ("prime", info::prime),
    ("rand", info::rand),
    ("rehash", rehash::main),
    ("req", req::main),
    ("rsa", keytool::rsa),
    ("rsautl", pkeyutl::rsautl),
    ("s_client", s_client::main),
    ("s_server", s_server::main),
    ("s_time", s_time::main),
    ("sess_id", session::main),
    ("skeyutl", modules::skeyutl),
    ("smime", cms::smime),
    ("speed", speed::main),
    ("spkac", spkac::main),
    ("srp", srp::main),
    ("storeutl", store::main),
    ("ts", ts::main),
    ("verify", verify::main),
    ("version", info::version),
    ("x509", x509::main),
];

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let args: Vec<OsString> = args.skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(own) => {
            if !own.text.is_empty() {
                bu_sys::eprintln!("{}", own.text);
            }
            ExitCode::from(own.status)
        }
    }
}
fn run(args: &[OsString]) -> Result<()> {
    let name = args
        .first()
        .map(|own| own.to_string_lossy())
        .unwrap_or("help".into());
    let rest = args.get(1..).unwrap_or_default();
    // The first word can be an option for the two that have to answer to any program.
    let name = match &name[..] {
        "-help" | "--help" | "-h" => "help",
        "-version" | "--version" | "-v" => {
            let mut out = files::Out::standard();
            out.line(bu_diag::version_line("openssl", env!("CARGO_PKG_VERSION")));
            return out.close();
        }
        own => own,
    };
    if let Some((_, own)) = COMMANDS.iter().find(|own| own.0 == name) {
        return own(rest);
    }
    if digests::is(name) {
        return dgst::named(name, rest);
    }
    if name == "base64" || ciphers::is(name) {
        return enc::named(name, rest);
    }
    if ["zlib", "brotli", "zstd"].contains(&name) {
        return fail(format!("{name}: This command is not built"));
    }
    let shown = String::from_utf8_lossy(&bu_tls::printable(name.as_bytes())).into_owned();
    fail(format!(
        "Invalid command '{shown}'; type \"help\" for a list."
    ))
}
