//! `openssl req`: requests for certificates, and certificates that sign themselves.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Format, Missing, Rest, Row, SOURCES},
    config::Config,
    digests,
    ext::{self, Context, Issuer, Own},
    fail, fault,
    files::{self, Outs},
    keygen::Plan,
    keys::{self, Save},
    make::{self, Dates, Draft, How},
    names::{self, field, Look, Name, Strings},
    text::{self, Parts},
    Result,
};
use bu_cipher::{
    der::{self, value},
    locked::Cipher,
    private::Private,
};
use bu_tls::x509::{encoded, named, View};
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    io::Read,
    path::Path,
};

/// What holds where there is no configuration file. The questions are those that people know, and
/// that scripts answer.
const BUILT_IN: &str = "
[req]
distinguished_name = names
attributes = extra
x509_extensions = v3_ca
default_keyfile = privkey.pem
[names]
countryName = Country Name (2 letter code)
countryName_default = AU
countryName_min = 2
countryName_max = 2
stateOrProvinceName = State or Province Name (full name)
stateOrProvinceName_default = Some-State
localityName = Locality Name (eg, city)
0.organizationName = Organization Name (eg, company)
0.organizationName_default = Internet Widgits Pty Ltd
organizationalUnitName = Organizational Unit Name (eg, section)
commonName = Common Name (e.g. server FQDN or YOUR name)
commonName_max = 64
emailAddress = Email Address
emailAddress_max = 64
[extra]
challengePassword = A challenge password
challengePassword_min = 4
challengePassword_max = 20
unstructuredName = An optional company name
[v3_req]
basicConstraints = CA:FALSE
keyUsage = nonRepudiation, digitalSignature, keyEncipherment
[v3_ca]
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always, issuer
basicConstraints = critical, CA:true
";
/// The settings of -config, of the variable OPENSSL_CONF, of the system, or those above.
pub fn settings(path: Option<&OsStr>) -> Result<(Config, String)> {
    if let Some(path) = path {
        return Ok((
            Config::read(Path::new(path))?,
            path.to_string_lossy().into_owned(),
        ));
    }
    let own = std::env::var_os("OPENSSL_CONF").filter(|own| !own.is_empty());
    let own = own.unwrap_or_else(|| "/etc/ssl/openssl.cnf".into());
    let shown = own.to_string_lossy().into_owned();
    // An empty device for a file means that there are no settings.
    match std::fs::metadata(&own).is_ok_and(|own| !own.is_dir()) {
        true => Ok((Config::read(Path::new(&own))?, shown)),
        false => Ok((
            Config::parse(BUILT_IN)?,
            "the settings of the program".into(),
        )),
    }
}

const OPTIONS: &[Row] = &[
    (
        "in",
        Any("FILE"),
        "read the request from this file, and not from standard input",
    ),
    ("inform", Form, "the format of that: PEM or DER"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
    ("new", Flag, "make a request, and ask for its names"),
    ("x509", Flag, "make a certificate and not a request"),
    (
        "x509v1",
        Flag,
        "the same; it has version 3 when it has extensions",
    ),
    ("key", Any("FILE"), "the private key to use"),
    ("keyform", Form, "the format of that: PEM, DER, or P12"),
    (
        "newkey",
        Any("KIND"),
        "make a key: rsa, rsa:BITS, rsa-pss, ec:FILE with the curve, or ed25519",
    ),
    (
        "pkeyopt",
        Any("NAME:VALUE"),
        "an option for the new key, as in genpkey",
    ),
    ("keyout", Any("FILE"), "write the private key to this file"),
    ("noenc", Flag, "do not lock the new key with a password"),
    ("nodes", Flag, "the same"),
    (
        "cipher",
        Any("NAME"),
        "lock the new key with this cipher, and not with aes-256-cbc",
    ),
    (
        "passin",
        Any("SOURCE"),
        "where the password of the key comes from",
    ),
    (
        "passout",
        Any("SOURCE"),
        "where the password of the new key comes from",
    ),
    (
        "subj",
        Any("NAME"),
        "the subject, such as \"/C=US/O=Example/CN=www.example.com\"",
    ),
    (
        "multivalue-rdn",
        Flag,
        "nothing: a plus sign always joins two parts of a name",
    ),
    ("utf8", Flag, "names are in UTF-8, and not in Latin-1"),
    ("config", Any("FILE"), "read the settings from this file"),
    (
        "section",
        Any("NAME"),
        "take this section of the settings, and not req",
    ),
    (
        "extensions",
        Any("SECTION"),
        "add the extensions of this section",
    ),
    ("reqexts", Any("SECTION"), "the same"),
    (
        "addext",
        Any("NAME=VALUE"),
        "add this extension, such as subjectAltName=DNS:example.com",
    ),
    (
        "copy_extensions",
        Any("HOW"),
        "take the extensions of the request over: none, copy, or copyall",
    ),
    (
        "precert",
        Flag,
        "mark the certificate as one that is not valid yet (RFC 6962)",
    ),
    (
        "CA",
        Any("FILE"),
        "sign with this certificate, which gives a certificate",
    ),
    ("CAkey", Any("FILE"), "the private key of that"),
    (
        "days",
        Count,
        "how long the certificate counts, 30 days without this",
    ),
    (
        "not_before",
        Any("TIME"),
        "when it begins to count: [CC]YYMMDDHHMMSSZ or today",
    ),
    ("not_after", Any("TIME"), "when it ends, in the same form"),
    (
        "set_serial",
        Any("NUMBER"),
        "the serial number, which is a random one without this",
    ),
    (
        "sigopt",
        Any("NAME:VALUE"),
        "how to sign, such as rsa_padding_mode:pss",
    ),
    (
        "vfyopt",
        Any("NAME:VALUE"),
        "how to check: distid or hexdistid, the identifier of a signer with SM2",
    ),
    ("verify", Flag, "check the signature of the request"),
    ("noout", Flag, "write no request and no certificate"),
    ("text", Flag, "show it as text"),
    (
        "reqopt",
        Any("WORDS"),
        "what the text leaves out, such as no_pubkey",
    ),
    (
        "nameopt",
        Any("WORDS"),
        "how names are shown, such as RFC2253 or oneline",
    ),
    ("subject", Flag, "show the subject"),
    ("pubkey", Flag, "show the public key"),
    ("modulus", Flag, "show the modulus of an RSA key"),
    ("newhdr", Flag, "write NEW in the first and the last line"),
    ("batch", Flag, "ask nothing"),
    ("verbose", Flag, "tell which settings are used"),
    (
        "quiet",
        Flag,
        "tell nothing about new keys, which is so anyway",
    ),
    ("keygen_engine", Missing, ""),
];

pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read("req", tables, Rest::Digest, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make or show a request for a certificate, or make a certificate that \
                         signs itself.\nThe name of a digest, such as -sha384, is an option too.";
            return super::help("req [OPTION]...", about, tables);
        }
    };
    let (config, shown) = settings(own.value("config"))?;
    config.objects()?;
    if own.has("verbose") {
        bu_sys::eprintln!("Using configuration from {shown}");
    }
    Req::new(&own, config)?.run()
}

struct Req<'a> {
    own: &'a Args,
    config: Config,
    section: Cow<'a, str>,
    /// Make a certificate.
    certificate: bool,
    /// Make it from nothing, and not from a request.
    new: bool,
    utf8: bool,
    kinds: Strings,
    how: How,
}
impl<'a> Req<'a> {
    fn new(own: &'a Args, config: Config) -> Result<Self> {
        let certificate = ["x509", "x509v1", "CA", "precert"]
            .iter()
            .any(|name| own.has(name));
        let wants = ["new", "newkey", "precert"]
            .iter()
            .any(|name| own.has(name));
        let section = own.text("section").unwrap_or("req".into());
        let get = |name: &str| config.get(&section, name);
        let kinds = match get("string_mask") {
            None => Strings::Utf8,
            Some(text) => match Strings::named(&text) {
                Some(own) => own,
                None => return fail(format!("Invalid global string mask setting {text}")),
            },
        };
        let mut names = own.others.clone();
        if names.is_empty() {
            names.extend(get("default_md").filter(|own| own != "default"));
        }
        let digest = digests::chosen(&names)?;
        Ok(Self {
            how: How::read(digest, &own.all("sigopt"))?,
            new: wants || certificate && !own.has("in"),
            utf8: own.has("utf8") || get("utf8").is_some_and(|own| own == "yes"),
            own,
            kinds,
            certificate,
            section,
            config,
        })
    }
    fn get(&self, name: &str) -> Option<String> {
        self.config.get(&self.section, name)
    }
    fn run(&self) -> Result<()> {
        let own = self.own;
        let mut parts = Parts::default();
        for text in &own.all("reqopt") {
            if !parts.choose(text) {
                return Err(own.usage());
            }
        }
        if let Some(text) = own.text("nameopt") {
            parts.look = Look::read(&text).ok_or_else(|| own.usage())?;
        }
        let copies = match own.text("copy_extensions").as_deref() {
            None | Some("none") => false,
            Some("copy" | "copyall") => true,
            Some(own) => return fail(format!("Invalid extension copy option: \"{own}\"")),
        };
        let serial = match own.text("set_serial") {
            Some(text) => Some(make::given_serial(&text).ok_or_else(|| own.usage())?),
            None => None,
        };
        if own.has("days") && !self.certificate {
            bu_sys::eprintln!(
                "Warning: Ignoring -days without -x509; not generating a certificate"
            );
        }
        if own.has("days") && own.has("not_after") {
            bu_sys::eprintln!("Warning: -not_after option overriding -days option");
        }
        let [mut first, mut second] = files::passwords(
            own.text("passin").as_deref(),
            own.text("passout").as_deref(),
        )?;
        let password = |name: &str| self.get(name).map(|own| keys::secret(own.into_bytes()));
        first = first.or_else(|| password("input_password"));
        second = second.or_else(|| password("output_password"));
        let section = self.extension_section()?;
        let added = self.added()?;

        // A new key gets into its file with what is made with it, or not at all.
        let mut outs = Outs::default();
        let (key, saves) = match own.value("key") {
            Some(path) => {
                let form = own.told_form("keyform");
                let key = keys::private(Some(path), form, first.as_ref(), "private key")?;
                (Some(key), own.has("keyout"))
            }
            None if self.new => (Some(self.new_key()?), true),
            None => (None, false),
        };
        if let Some(key) = key.as_ref().filter(|_| saves) {
            self.save_key(key, second, &mut outs)?;
            bu_sys::eprintln!("-----");
        }
        let raw;
        let old = match self.new {
            true => None,
            false => {
                raw = self.input()?;
                bu_tls::x509::Request::read(&raw)
            }
        };
        if old.is_some() && key.is_some() && !own.has("CA") {
            bu_sys::eprintln!("Warning: Not placing -key in cert or request since request is used");
        }
        if old.is_some() && self.certificate && !copies {
            bu_sys::eprintln!(
                "Warning: No -copy_extensions given; ignoring any extensions in the request"
            );
        }
        if old.is_none() && own.has("CA") && own.has("key") {
            bu_sys::eprintln!(
                "Warning: Not using -key or -newkey for signing since -CA option is given"
            );
        }
        let given = own.text("subj");
        let given = match &given {
            Some(text) => Some(names::subject("req", text, self.utf8, self.kinds)?),
            None => None,
        };
        let (subject, extra) = match (given, &old) {
            (Some(subject), _) => (subject, Vec::new()),
            (None, Some(old)) => (old.subject.to_vec(), Vec::new()),
            (None, None) => self.asked()?,
        };
        let info = match (&old, &key) {
            (Some(old), _) => old.info.to_vec(),
            (None, Some(key)) => key.public(),
            (None, None) => return fail("There is no key"),
        };
        let result = if self.certificate {
            let copied = old
                .as_ref()
                .filter(|_| copies)
                .and_then(|own| own.extensions());
            let copied = copied.unwrap_or_default().iter().map(Own::of).collect();
            self.certificate(key, &subject, &info, copied, section, &added, serial, first)?
        } else if let Some(old) = &old {
            let changed = own.has("subj");
            match &key {
                Some(key) if changed => {
                    let all = old.attributes.iter();
                    let all = all
                        .map(|(oid, values)| der::sequence(&[&value(6, oid), &value(49, values)]));
                    make::request(&subject, &info, all.collect(), key, &self.how)?
                }
                _ if changed => replaced(old, &subject),
                _ => raw_of(old),
            }
        } else {
            let mut all = Vec::new();
            let context = Context {
                config: &self.config,
                subject: &subject,
                info: &info,
                issuer: None,
            };
            if let Some(name) = &section {
                all = context.section(name).or_else(|why| {
                    fail(format!(
                        "{why}\nError adding request extensions from section {name}"
                    ))
                })?;
            }
            for (name, text) in &added {
                let own = context.make(name, text).or_else(|why| {
                    fail(format!(
                        "{why}\nError adding request extensions defined via -addext"
                    ))
                })?;
                ext::add(&mut all, own);
            }
            let mut attributes = extra;
            all.retain(|own| !own.value.is_empty());
            if !all.is_empty() {
                let oid = value(6, bu_tls::x509::ASKED[0]);
                attributes.push(der::sequence(&[&oid, &value(49, &ext::der(&all))]));
            }
            let Some(key) = &key else {
                return fail("There is no key");
            };
            make::request(&subject, &info, attributes, key, &self.how)?
        };
        self.show(&result, &info, parts, outs)
    }
    /// The section with extensions, once each of them has been tried.
    fn extension_section(&self) -> Result<Option<String>> {
        let (what, setting) = match self.certificate {
            true => ("x509", "x509_extensions"),
            false => ("request", "req_extensions"),
        };
        let given = self.own.text("extensions").or(self.own.text("reqexts"));
        let own = given.map(Cow::into_owned).or_else(|| self.get(setting));
        if let Some(name) = &own {
            if let Err(why) = Context::trial(&self.config, self.certificate).section(name) {
                return fail(format!(
                    "{why}\nError checking {what} extension section {name}"
                ));
            }
        }
        Ok(own)
    }
    /// What -addext says, in its order.
    fn added(&self) -> Result<Vec<(String, String)>> {
        let mut all: Vec<(String, String)> = Vec::new();
        for text in self.own.all("addext") {
            let bad = |why: &str| fail(format!("Parse error on -addext: {why}"));
            let Some((name, value)) = text.split_once('=') else {
                return bad("missing '='");
            };
            let (name, value) = (name.trim(), value.trim());
            if name.is_empty() {
                return bad("missing key");
            }
            if all.iter().any(|own| own.0 == name) {
                return fail(format!("Duplicate extension name: {name}"));
            }
            all.push((name.into(), value.into()));
        }
        for (name, value) in &all {
            if let Err(why) = Context::trial(&self.config, self.certificate).make(name, value) {
                return fail(format!(
                    "{why}\nError checking extensions defined using -addext"
                ));
            }
        }
        Ok(all)
    }
    /// The key that -newkey names, or one of RSA.
    fn new_key(&self) -> Result<Private> {
        let bits = self
            .get("default_bits")
            .and_then(|own| own.trim().parse().ok());
        let usual = |alone| Plan::Rsa {
            bits: bits.unwrap_or(2048),
            exponent: 65537,
            alone,
        };
        let text = self.own.text("newkey").unwrap_or("rsa".into());
        let (name, rest) = match text.split_once(':') {
            Some((name, rest)) => (name, Some(rest)),
            None => (&text[..], None),
        };
        let mut plan = if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
            Plan::sized(&text, false)?
        } else if ["rsa", "rsa-pss"].contains(&name)
            && rest.is_some_and(|own| own.starts_with(|c: char| c.is_ascii_digit()))
        {
            Plan::sized(rest.unwrap_or_default(), name == "rsa-pss")?
        } else {
            let file = |path: &str| match Path::new(path).exists() {
                true => super::params::file(path.as_ref()).map(Plan::of),
                false => fail(format!("Cannot open parameter file {path}")),
            };
            match (Plan::named(name)?, rest) {
                (_, Some(rest)) if name == "param" => file(rest)?,
                (Some(Plan::Rsa { alone, .. }), None) => usual(alone),
                (Some(own), None) => own,
                (Some(own), Some(rest)) => match file(rest)? {
                    other if own.name() == other.name() => other,
                    _ => return fail("Key type does not match parameters"),
                },
                (None, _) => return fail("Error allocating keygen context"),
            }
        };
        for text in self.own.all("pkeyopt") {
            if !plan.option(&text) {
                return fail(format!("Key parameter error \"{text}\""));
            }
        }
        if !plan.is_whole() {
            return fail(format!("req: Error generating {name} key"));
        }
        plan.make("req")
    }
    /// Write the new key, locked unless there is a reason not to.
    fn save_key(
        &self,
        key: &Private,
        password: Option<keys::Secret>,
        outs: &mut Outs,
    ) -> Result<()> {
        let own = self.own;
        let open = ["encrypt_rsa_key", "encrypt_key"]
            .iter()
            .any(|name| self.get(name).is_some_and(|own| own == "no"));
        let cipher = match own.text("cipher") {
            _ if own.has("noenc") || own.has("nodes") || open => None,
            None => Some(Cipher::Aes(32)),
            Some(name) if super::ciphers::is(&name) => keys::cipher(&[name.into_owned()])?,
            Some(name) => return Err(own.wrong(&format!("Unknown option or cipher: {name}"))),
        };
        let mut save = Save {
            cipher,
            password,
            ..Save::default()
        };
        let path = own.value("keyout").map(OsStr::to_owned);
        let path = path.or_else(|| self.get("default_keyfile").map(OsString::from));
        let at = outs.open("", path.as_deref())?;
        outs[at].secret(&save.bytes(key)?.0);
        Ok(())
    }
    /// The bytes of the request that is there already.
    fn input(&self) -> Result<Vec<u8>> {
        let path = self.own.value("in");
        let form = self.own.told_form("inform");
        let raw = keys::request(path, form).or_else(|e| {
            let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
            fail(format!("Can't open \"{name}\" for reading, {why}"))
        })?;
        match raw {
            Some(own) => Ok(own),
            None if form == Some(Format::Der) => fail("Unable to load X509 request"),
            None => {
                let name = path.map_or("<NULL>".into(), OsStr::to_string_lossy);
                fail(format!(
                    "error: unable to load X509 request from file '{name}'"
                ))
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn certificate(
        &self,
        key: Option<Private>,
        subject: &[u8],
        info: &[u8],
        copied: Vec<Own>,
        section: Option<String>,
        added: &[(String, String)],
        serial: Option<Vec<u8>>,
        password: Option<keys::Secret>,
    ) -> Result<Vec<u8>> {
        let own = self.own;
        let dates = Dates::read(
            own.text("not_before").as_deref(),
            own.text("not_after").as_deref(),
            own.number("days"),
        )?;
        let serial = match serial {
            Some(own) => own,
            None => make::serial()?,
        };
        let raw;
        let (issuer, key) = match own.value("CA") {
            None => {
                let Some(key) = key else {
                    return fail("Must specify a signature key using -key when using -x509");
                };
                (None, key)
            }
            Some(path) => {
                raw = keys::certificate(Some(path), None, password.as_ref(), "issuer certificate")?;
                let (from, what) = match own.value("CAkey") {
                    Some(own) => (own, "issuer private key from -CAkey arg"),
                    None => (path, "issuer private key from -CA arg"),
                };
                let key = keys::private(Some(from), None, password.as_ref(), what)?;
                (View::read(&raw), key)
            }
        };
        if issuer.as_ref().is_some_and(|own| own.info != key.public()) {
            return fail("Issuer CA certificate and key do not match");
        }
        let signer = key.public();
        let mine = signer == info;
        if issuer.is_none() && !mine {
            bu_sys::eprintln!("Warning: Signature key and public key of cert do not match");
        }
        let context = Context {
            config: &self.config,
            subject,
            info,
            issuer: Some(match &issuer {
                Some(own) => Issuer::of(own),
                None => Issuer {
                    name: subject,
                    serial: &serial,
                    key_id: Some(keys::identifier(&signer)),
                    others: None,
                    info: &signer,
                    own: mine,
                },
            }),
        };
        let mut all = copied;
        if let Some(name) = &section {
            let more = context.section(name).or_else(|why| {
                fail(format!(
                    "{why}\nError adding x509 extensions from section {name}"
                ))
            })?;
            more.into_iter()
                .for_each(|own| ext::add(&mut all, Some(own)));
        }
        for (name, text) in added {
            let own = context.make(name, text).or_else(|why| {
                fail(format!(
                    "{why}\nError adding x509 extensions defined via -addext"
                ))
            })?;
            ext::add(&mut all, own);
        }
        if own.has("precert") {
            let oid = encoded("1.3.6.1.4.1.11129.2.4.3").unwrap_or_default();
            ext::add(&mut all, Some(Own::new(&oid, true, vec![5, 0])));
        }
        // The first version has no place for these, so it asks for none.
        match own.has("x509v1") {
            true => all.retain(|own| !own.value.is_empty()),
            false => context.identify(&mut all).or_else(fail)?,
        }
        let draft = Draft {
            serial: &serial,
            issuer: issuer.as_ref().map_or(subject, |own| own.subject),
            subject,
            dates: &dates.der(),
            info,
            extensions: &all,
        };
        draft.signed(&key, &self.how)
    }
    /// The subject and the attributes that the settings have or ask for.
    fn asked(&self) -> Result<(Vec<u8>, Vec<Vec<u8>>)> {
        let batch = self.own.has("batch");
        let fixed = self.get("prompt").is_some_and(|own| own == "no");
        let stuck = || fault("Error making certificate request");
        let Some(section) = self.get("distinguished_name") else {
            return Err(self.no_names(!fixed && !batch));
        };
        let Some(all) = self.config.all(&section) else {
            return Err(self.no_names(!fixed && !batch));
        };
        let extra = self.get("attributes").filter(|_| !self.certificate);
        let extra = extra
            .and_then(|own| self.config.all(&own))
            .unwrap_or_default();
        let mut subject = Name::default();
        let mut attributes = Vec::new();
        let attribute = |oid: &[u8], text: &str| {
            let own = names::string(oid, text, self.kinds)?;
            Some(der::sequence(&[&value(6, oid), &value(49, &own)]))
        };
        if fixed {
            for (name, value) in all {
                let (kind, joined) = field(name);
                let oid = named(kind).ok_or_else(|| {
                    fault(format!("Unknown name in the section {section}: {kind}"))
                })?;
                if !subject.add(&oid, &names::text(value, self.utf8), self.kinds, joined) {
                    return Err(stuck());
                }
            }
            if all.is_empty() {
                return fail(
                    "Error: No objects specified in config file\nError making certificate \
                             request",
                );
            }
            for (name, value) in extra {
                let oid = named(field(name).0);
                let own = oid.and_then(|oid| attribute(&oid, &names::text(value, self.utf8)));
                attributes.push(own.ok_or_else(stuck)?);
            }
        } else {
            if !batch {
                intro();
            }
            for question in questions(all) {
                let Some(text) = question.answer(batch).ok_or_else(stuck)? else {
                    continue;
                };
                let text = names::text(&text, self.utf8);
                if !subject.add(&question.oid, &text, self.kinds, question.joined) {
                    return Err(stuck());
                }
            }
            if subject.is_empty() {
                return fail(
                    "Error: No objects specified in config file\nError making certificate \
                             request",
                );
            }
            let extra = questions(extra);
            if !batch && !extra.is_empty() {
                bu_sys::eprintln!(
                    "\nPlease enter the following 'extra' attributes\nto be sent with your \
                     certificate request"
                );
            }
            for question in extra {
                if let Some(text) = question.answer(batch).ok_or_else(stuck)? {
                    let own = attribute(&question.oid, &names::text(&text, self.utf8));
                    attributes.push(own.ok_or_else(stuck)?);
                }
            }
        }
        Ok((subject.der(), attributes))
    }
    fn no_names(&self, asks: bool) -> super::Fault {
        if asks {
            intro();
        }
        fault("Error: No objects specified in config file\nError making certificate request")
    }
    /// Show and write what came out.
    fn show(&self, raw: &[u8], info: &[u8], parts: Parts, mut outs: Outs) -> Result<()> {
        let own = self.own;
        let request = bu_tls::x509::Request::read(raw).filter(|_| !self.certificate);
        let view = View::read(raw).filter(|_| self.certificate);
        if own.has("verify") {
            if let Some(request) = &request {
                let id = make::named_signer(&own.all("vfyopt")).map_err(|own| {
                    let line = "Warning: error while verifying CSR self-signature";
                    fault(format!("{}\n{line}", own.text))
                })?;
                match make::is_signed(&request.signed, request.info, id.as_deref()) {
                    Some(true) => {
                        bu_sys::println!("Certificate request self-signature verify OK");
                    }
                    own => {
                        if own.is_some() {
                            bu_sys::eprintln!(
                                "Warning: CSR self-signature does not match the contents"
                            );
                        }
                        return fail("Certificate request self-signature verify failure");
                    }
                }
            }
        }
        // A key and what was made with it can share a file.
        let at = outs.open("", own.value("out"))?;
        let out = &mut outs[at];
        if own.has("pubkey") {
            keys::put(out, false, "PUBLIC KEY", info);
        }
        if own.has("text") {
            match (&request, &view) {
                (Some(own), _) => out.add(text::request(own, parts)),
                (None, Some(own)) => out.add(text::certificate(own, parts, None)),
                _ => {}
            }
        }
        if own.has("subject") {
            let name = request.as_ref().map(|own| own.subject);
            let name = name
                .or(view.as_ref().map(|own| own.subject))
                .unwrap_or_default();
            out.line(parts.look.titled("subject=", name, 0));
        }
        if own.has("modulus") {
            out.line(keys::modulus(info));
        }
        if !own.has("noout") {
            let label = match (self.certificate, own.has("newhdr")) {
                (true, _) => "CERTIFICATE",
                (false, true) => "NEW CERTIFICATE REQUEST",
                (false, false) => "CERTIFICATE REQUEST",
            };
            keys::put(out, own.form("outform") == Format::Der, label, raw);
        }
        outs.close()
    }
}
/// The bytes of a request that was read.
fn raw_of(own: &bu_tls::x509::Request) -> Vec<u8> {
    let signature = value(3, &[&[0], own.signed.signature].concat());
    der::sequence(&[
        own.signed.text,
        &value(48, own.signed.algorithm.0),
        &signature,
    ])
}
/// The same with another subject, and the signature that it had, which counts no more.
fn replaced(own: &bu_tls::x509::Request, subject: &[u8]) -> Vec<u8> {
    let text = own.signed.text;
    let at = |part: &[u8]| part.as_ptr() as usize - text.as_ptr() as usize;
    let mut inside = der::Der::sequence(text).unwrap_or(der::Der(&[]));
    let version = inside.element(2).map_or(&[][..], |own| own.0);
    let rest = &text[at(own.subject) + own.subject.len()..];
    let signature = value(3, &[&[0], own.signed.signature].concat());
    let text = der::sequence(&[version, subject, rest]);
    der::sequence(&[&text, &value(48, own.signed.algorithm.0), &signature])
}

fn intro() {
    bu_sys::eprintln!(
        "You are about to be asked to enter information that will be incorporated\n\
         into your certificate request.\n\
         What you are about to enter is what is called a Distinguished Name or a DN.\n\
         There are quite a few fields but you can leave some blank\n\
         For some fields there will be a default value,\n\
         If you enter '.', the field will be left blank.\n-----"
    );
}
/// A field that is asked for.
struct Question {
    oid: Vec<u8>,
    joined: bool,
    text: String,
    usual: String,
    /// An answer that is there already.
    value: Option<String>,
    least: Option<usize>,
    most: Option<usize>,
}
const PARTS: [&str; 5] = ["_default", "_value", "_min", "_max", ""];
/// The questions of a section, in its order.
fn questions(all: &[(String, String)]) -> Vec<Question> {
    let get = |name: &str, part: &str| {
        let mut own = all.iter().rev();
        own.find(|own| own.0.strip_suffix(part) == Some(name))
            .map(|own| own.1.clone())
    };
    let mut out = Vec::new();
    for (name, text) in all {
        if PARTS[..4].iter().any(|part| name.ends_with(part)) {
            continue;
        }
        let (kind, joined) = field(name);
        let Some(oid) = named(kind) else {
            continue;
        };
        let size = |part: &str| get(name, part).and_then(|own| own.trim().parse().ok());
        out.push(Question {
            oid,
            joined,
            text: text.clone(),
            usual: get(name, "_default").unwrap_or_default(),
            value: get(name, "_value"),
            least: size("_min"),
            most: size("_max"),
        });
    }
    out
}
impl Question {
    /// The answer. None inside for a field that stays out, and None for the end of the input.
    fn answer(&self, batch: bool) -> Option<Option<String>> {
        loop {
            if !batch {
                bu_sys::eprint!("{} [{}]:", self.text, self.usual);
            }
            let own = if let Some(own) = &self.value {
                bu_sys::eprintln!("{own}");
                own.clone()
            } else if batch {
                String::new()
            } else {
                line()?
            };
            let own = match &own[..] {
                "" if self.usual.is_empty() => return Some(None),
                "" => self.usual.clone(),
                "." => return Some(None),
                _ => own,
            };
            let size = own.len();
            match (self.least, self.most) {
                (Some(least), _) if size < least => {
                    bu_sys::eprintln!("String too short, must be at least {least} bytes long")
                }
                (_, Some(most)) if size > most => {
                    bu_sys::eprintln!("String too long, must be at most {most} bytes long")
                }
                _ => return Some(Some(own)),
            }
            // The same answer would come again.
            if batch || self.value.is_some() {
                return None;
            }
        }
    }
}
/// A line of standard input. What follows it is for the next question.
fn line() -> Option<String> {
    let mut input = bu_sys::stdin().ok()?;
    let mut own = Vec::new();
    let mut byte = [0];
    loop {
        match input.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => break,
            Ok(1) if own.len() < 1023 => own.push(byte[0]),
            Ok(1) => {}
            _ => return None,
        }
    }
    if own.last() == Some(&b'\r') {
        own.pop();
    }
    Some(String::from_utf8_lossy(&own).into_owned())
}
