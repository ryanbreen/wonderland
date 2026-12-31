//! The directives of ngx_mail_core_module and of the other modules of mail.
use super::*;
use crate::{listen::Address, proxy::Url};

pub fn protocol(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let kind = match &words[0][..] {
        b"imap" => Mailing::Imap,
        b"pop3" => Mailing::Pop3,
        b"smtp" => Mailing::Smtp,
        word => return Err(format!("unknown protocol \"{}\"", text(word)).into()),
    };
    reader.said().mail.protocol = Some(Some(kind));
    Ok(())
}
/// The server that is asked about users.
pub fn auth_http(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let word = &words[0][..];
    let word = word.strip_prefix(b"http://").unwrap_or(word);
    let url = Url::parse(word).map_err(|text| text.replace(" in upstream ", " in auth_http "))?;
    let address = url.addresses(true).and_then(|all| all.into_iter().next());
    let missing = || format!("host not found in auth_http \"{}\"", text(word));
    let authority = Authority {
        address: address.ok_or_else(missing)?,
        host: match url.is_local() {
            true => b"localhost".into(),
            false => url.host,
        },
        uri: url.uri.unwrap_or_else(|| b"/".into()),
    };
    reader.said().mail.auth_http = Some(Some(Rc::new(authority)));
    Ok(())
}
/// The ways in which clients can say who they are.
pub fn ways(reader: &mut Reader<'_>, source: &Source, kind: Mailing, words: Words<'_>) -> Outcome {
    let known = [
        ("plain", login::PLAIN),
        ("login", login::LOGIN),
        ("apop", login::APOP),
        ("cram-md5", login::CRAM),
        ("external", login::EXTERNAL),
        ("none", login::NONE),
    ];
    let has = |bit| match kind {
        Mailing::Imap => !matches!(bit, login::APOP | login::NONE),
        Mailing::Pop3 => !matches!(bit, login::LOGIN | login::NONE),
        Mailing::Smtp => bit != login::APOP,
    };
    let known = known.into_iter().filter(|(_, bit)| has(*bit));
    let known: Vec<(String, u16)> = known.map(|(name, bit)| (name.into(), bit)).collect();
    let set = proxy::bits(reader, source, words, &known)?;
    let mail = &mut reader.said().mail;
    let slot = match kind {
        Mailing::Imap => &mut mail.imap_auth,
        Mailing::Pop3 => &mut mail.pop3_auth,
        Mailing::Smtp => &mut mail.smtp_auth,
    };
    *slot.get_or_insert(0) |= set;
    Ok(())
}
/// What a server says that it can do. More lines name more of it.
pub fn abilities(
    reader: &mut Reader<'_>,
    words: Words<'_>,
    slot: Slot<Rc<Vec<Vec<u8>>>>,
) -> Outcome {
    let mut words = words.iter();
    words.try_for_each(|word| proxy::push(slot(reader.said()), word.clone()))
}

/// What is spoken at a port that everybody knows.
fn of_port(address: &Address) -> Option<Mailing> {
    let Address::Net(address) = address else {
        return None;
    };
    match address.port() {
        143 | 993 => Some(Mailing::Imap),
        110 | 995 => Some(Mailing::Pop3),
        25 | 465 | 587 => Some(Mailing::Smtp),
        _ => None,
    }
}
impl Reader<'_> {
    /// Look at a server of a mail block once all of it is there.
    pub fn end_mail_server(&mut self, node: usize, number: usize) -> Outcome {
        let fail = |text: &str| {
            let text = format!("{text} for server{}", self.servers[number].place);
            Err(Fault::Placed(Level::Emerg, text))
        };
        if !self.listens(number) {
            return fail("no \"listen\" is defined");
        }
        let said = &self.nodes[node].said.mail;
        if said.protocol.is_none() {
            let own = self.addresses(number).find_map(of_port);
            if own.is_none() {
                return fail("unknown mail protocol");
            }
            self.nodes[node].said.mail.protocol = Some(own);
        }
        Ok(())
    }
    /// Look at what the servers of a mail block have from the block around them, too.
    pub fn check_mail(&self) -> Outcome {
        for server in &self.servers {
            let settings = &self.nodes[server.node].settings;
            let fail = |text: &str, place: &str| {
                Err(Fault::Placed(Level::Emerg, format!("{text}{place}")))
            };
            if settings.mail.auth_http.is_none() {
                return fail("no \"auth_http\" is defined for server", &server.place);
            }
            if settings.mail.starttls != Upgrade::Never {
                let missing = match (&settings.ssl_certificate, &settings.ssl_certificate_key) {
                    (certificates, _) if certificates.is_empty() => "ssl_certificate",
                    (certificates, keys) if keys.len() < certificates.len() => {
                        "ssl_certificate_key"
                    }
                    _ => continue,
                };
                let text = format!("no \"{missing}\" is defined for the \"starttls\" directive");
                return fail(&text, &settings.mail.starttls_place);
            }
        }
        Ok(())
    }
}
