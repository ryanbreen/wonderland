//! The commands about the modules that the original can load: engines, a module that was examined
//! for FIPS 140, and keys that a module keeps for itself. Everything is built in here and nothing
//! can be loaded, so each does what the original does where there is no such module.
use super::{
    args::{Any, Args, Asked, Flag, Missing, Rest, Row, SOURCES},
    config::Config,
    dgst, digests, fail,
    files::Out,
    mac, text, Result,
};
use std::{ffi::OsString, path::Path};

const ENGINE: &[Row] = &[
    ("v", Flag, "the names of its commands"),
    ("vv", Flag, "what each does too"),
    ("vvv", Flag, "what each takes too"),
    ("vvvv", Flag, "the same"),
    ("c", Flag, "what it can do: nothing"),
    ("t", Flag, "whether it can be used: no"),
    ("tt", Flag, "the same"),
    ("pre", Any("NAME:VALUE"), "give it this command"),
    (
        "post",
        Any("NAME:VALUE"),
        "nothing, since nothing is loaded",
    ),
];
/// The commands of the one engine that is always there: it stands for those that could be loaded.
const COMMANDS: [(&str, &str, &str); 7] = [
    ("SO_PATH", "the file of the engine", "STRING"),
    (
        "NO_VCHECK",
        "whether its version may be another one",
        "NUMERIC",
    ),
    ("ID", "the name of the engine", "STRING"),
    (
        "LIST_ADD",
        "whether it joins the list: 0, 1, or 2 if it has to",
        "NUMERIC",
    ),
    (
        "DIR_LOAD",
        "whether to look in folders: 0, 1, or 2 for them alone",
        "NUMERIC",
    ),
    ("DIR_ADD", "a folder to look in", "STRING"),
    ("LOAD", "load it, which cannot be done here", "NO_INPUT"),
];
/// Whether this command of an engine, with its value, is one that it takes.
fn is_taken(text: &str) -> bool {
    let (name, value) = match text.split_once(':') {
        Some((name, value)) => (name, Some(value)),
        None => (text, None),
    };
    let row = COMMANDS.iter().find(|own| own.0 == name);
    match (row, value) {
        (Some((_, _, "STRING")), Some(_)) => true,
        (Some((name, _, "NUMERIC")), Some(value)) => value
            .parse()
            .is_ok_and(|own: i64| *name == "NO_VCHECK" || (0..=2).contains(&own)),
        _ => false,
    }
}
pub fn engine(args: &[OsString]) -> Result<()> {
    // The names of engines may stand ahead of the options too.
    let first = args
        .iter()
        .take_while(|own| !own.to_string_lossy().starts_with('-'));
    let mut names: Vec<_> = first.cloned().collect();
    let own = match Args::read(
        "engine",
        &[ENGINE],
        Rest::None,
        usize::MAX,
        &args[names.len()..],
    )? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show the engines, which are modules of an older kind. None can be loaded \
                         here, so there is only \"dynamic\", which stands for those.";
            return super::help("engine [NAME]... [OPTION]... [NAME]...", about, &[ENGINE]);
        }
    };
    names.extend(own.rest.iter().cloned());
    if names.is_empty() {
        names.push("dynamic".into());
    }
    let level = own.last(&["v", "vv", "vvv", "vvvv"]).map_or(0, str::len);
    let mut out = Out::standard();
    let mut missing = Vec::new();
    for name in &names {
        if name != "dynamic" {
            missing.push(format!(
                "There is no engine {}, and none can be loaded",
                String::from_utf8_lossy(&bu_tls::printable(name.as_encoded_bytes()))
            ));
            continue;
        }
        out.line("(dynamic) Dynamic engine loading support");
        for text in own.all("pre") {
            let what = if is_taken(&text) {
                "Success"
            } else {
                "Failure"
            };
            out.line(format!("[{what}]: {text}"));
        }
        if own.has("t") || own.has("tt") {
            out.line("     [ unavailable ]");
        }
        if level == 1 {
            let names = COMMANDS.map(|own| own.0);
            out.line(format!("     {}", names.join(", ")));
        }
        for (name, about, takes) in COMMANDS.iter().filter(|_| level > 1) {
            out.line(format!("     {name}: {about}"));
            if level > 2 {
                out.line(format!("          (input flags): {takes}"));
            }
        }
    }
    out.close()?;
    match missing.is_empty() {
        true => Ok(()),
        false => fail(missing.join("\n")),
    }
}

const FIPS: &[Row] = &[
    ("module", Any("FILE"), "the file of the module"),
    (
        "verify",
        Flag,
        "check that the settings are those of this file",
    ),
    ("in", Any("FILE"), "the settings, for -verify"),
    (
        "out",
        Any("FILE"),
        "where the settings of a module would go",
    ),
    (
        "section_name",
        Any("NAME"),
        "their section, which is fips_sect else",
    ),
    ("provider_name", Any("NAME"), "what they call the module"),
    (
        "mac_name",
        Any("NAME"),
        "the code over the file, which is HMAC else",
    ),
    (
        "macopt",
        Any("NAME:VALUE"),
        "what mac(1) takes, such as hexkey",
    ),
    (
        "config",
        Any("FILE"),
        "test whether a module comes with these settings",
    ),
    ("noout", Flag, "write no settings"),
    ("quiet", Flag, "write no verdict either"),
    ("pedantic", Flag, "the settings that are the strictest"),
    ("corrupt_desc", Any("NAME"), "a test that shall fail"),
    ("corrupt_type", Any("NAME"), "the tests that shall fail"),
];
/// Each of these is a line of the settings that only a module writes.
const CHECKS: &[Row] = &[
    ("dsa_sign_disabled", Missing, ""),
    ("ecdh_cofactor_check", Missing, ""),
    ("ems_check", Missing, ""),
    ("hkdf_digest_check", Missing, ""),
    ("hkdf_key_check", Missing, ""),
    ("hmac_key_check", Missing, ""),
    ("kbkdf_key_check", Missing, ""),
    ("kmac_key_check", Missing, ""),
    ("no_conditional_errors", Missing, ""),
    ("no_drbg_truncated_digests", Missing, ""),
    ("no_pbkdf2_lower_bound_check", Missing, ""),
    ("no_security_checks", Missing, ""),
    ("no_short_mac", Missing, ""),
    ("rsa_pkcs15_padding_disabled", Missing, ""),
    ("rsa_pss_saltlen_check", Missing, ""),
    ("rsa_sign_x931_disabled", Missing, ""),
    ("self_test_oninstall", Missing, ""),
    ("self_test_onload", Missing, ""),
    ("signature_digest_check", Missing, ""),
    ("sshkdf_digest_check", Missing, ""),
    ("sshkdf_key_check", Missing, ""),
    ("sskdf_digest_check", Missing, ""),
    ("sskdf_key_check", Missing, ""),
    ("tdes_encrypt_disabled", Missing, ""),
    ("tls13_kdf_digest_check", Missing, ""),
    ("tls13_kdf_key_check", Missing, ""),
    ("tls1_prf_digest_check", Missing, ""),
    ("tls1_prf_key_check", Missing, ""),
    ("x942kdf_key_check", Missing, ""),
    ("x963kdf_digest_check", Missing, ""),
    ("x963kdf_key_check", Missing, ""),
];
pub fn fipsinstall(args: &[OsString]) -> Result<()> {
    let tables = &[FIPS, CHECKS];
    let own = match Args::read("fipsinstall", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Check the settings of a module that was examined for FIPS 140. No such \
                         module can be loaded here, so none can be tested or set up either.";
            return super::help("fipsinstall -module FILE [OPTION]...", about, tables);
        }
    };
    let verify = own.has("verify");
    let what = if verify { "VERIFY" } else { "INSTALL" };
    let end = |text: String| match own.has("quiet") {
        true => fail(text),
        false => fail(format!("{text}\n{what} FAILED")),
    };
    if let Some(path) = own.value("config") {
        return match Config::read(Path::new(path)) {
            Ok(_) => end("FIPS provider is not available".into()),
            Err(why) => end(why.text),
        };
    }
    let Some(module) = own.value("module") else {
        return Err(own.usage());
    };
    if verify && !own.has("in") {
        return Err(own.wrong("Missing -in option for -verify"));
    }
    if !verify {
        // The file is looked at first, since a wrong name is the likelier fault.
        return match std::fs::File::open(module) {
            Err(e) => end(format!(
                "Can't open \"{}\" for reading, {}\nFailed to open module file",
                module.to_string_lossy(),
                bu_diag::file_error(&e)
            )),
            Ok(_) => end("Failed to load FIPS module: nothing can be loaded here".into()),
        };
    }
    match checked(&own, module) {
        Ok(()) if own.has("quiet") => Ok(()),
        Ok(()) => {
            bu_sys::eprintln!("VERIFY PASSED");
            Ok(())
        }
        Err(why) => end(why.text),
    }
}
/// Whether the settings have the code of this file.
fn checked(own: &Args, module: &std::ffi::OsStr) -> Result<()> {
    let settings = Config::read(Path::new(own.value("in").unwrap_or_default()))?;
    let section = own.text("section_name").unwrap_or("fips_sect".into());
    let name = own.text("mac_name").unwrap_or("HMAC".into());
    let Some(kind) = mac::Kind::named(&name)? else {
        return fail(format!("Unable to get MAC of type {name}"));
    };
    let mut told = mac::Told::with(&[], Some(digests::SHA256));
    told.take_all(kind, own)?;
    if !own
        .all("macopt")
        .iter()
        .any(|own| own.starts_with("key:") || own.starts_with("hexkey:"))
    {
        return fail(
            "The code of a module needs the key that it was made with: use -macopt hexkey:DIGITS",
        );
    }
    let Some(engine) = told.start(kind) else {
        return fail("MAC parameter error");
    };
    let code = dgst::digest(Some(module), engine).map_err(|e| {
        super::fault(format!(
            "Can't open \"{}\" for reading, {}\nFailed to open module file",
            module.to_string_lossy(),
            bu_diag::file_error(&e)
        ))
    })?;
    if settings.get(&section, "install-version").is_none() {
        return fail("version not found");
    }
    let Some(told) = settings.get(&section, "module-mac") else {
        return fail("Module integrity MAC not found");
    };
    match told
        .replace(':', "")
        .eq_ignore_ascii_case(&text::capitals(&code, ""))
    {
        true => Ok(()),
        false => fail("Module integrity mismatch"),
    }
}

const SKEY: &[Row] = &[
    ("genkey", Flag, "make a key"),
    ("skeymgmt", Any("NAME"), "who is to keep it"),
    ("cipher", Any("CIPHER"), "the cipher that the key is for"),
    ("skeyopt", Any("NAME:VALUE"), "what the keeper has to know"),
];
pub fn skeyutl(args: &[OsString]) -> Result<()> {
    let tables = &[SKEY, SOURCES];
    let own = match Args::read("skeyutl", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make a secret key that a module keeps and never shows. There is no such \
                         module here, so no key can be made: rand makes one that you keep.";
            return super::help("skeyutl [OPTION]...", about, tables);
        }
    };
    let Some(cipher) = own.text("skeymgmt").or(own.text("cipher")) else {
        return fail("Either -skeymgmt or -cipher has to say what the key is for");
    };
    if !own.has("skeymgmt")
        && !super::ciphers::is(&cipher.to_lowercase())
        && mac::gcm(&cipher).is_none()
    {
        return Err(own.wrong(&format!("Unknown option or cipher: {cipher}")));
    }
    if !own.has("genkey") {
        return fail("Key generation is the only operation: use -genkey");
    }
    // The value of an option can be a key, so no message has it.
    fail(format!(
        "Error creating opaque key for {cipher}: nothing here keeps keys for itself"
    ))
}
