//! What a handshake tells the caller, over TCP and over QUIC alike.
use super::*;

pub struct Met {
    /// What a later connection can take up again. A ticket adds its part.
    pub(super) session: Session,
    pub(super) resumed: bool,
    /// What the server passed on about its certificate.
    pub(super) status: Option<Vec<u8>>,
    /// The scheme of the server's signature, if it made one.
    pub(super) scheme: Option<u16>,
    /// The certificates from that of the server up to an authority.
    pub(super) path: Vec<Vec<u8>>,
    /// What the server said when it asked for a certificate.
    pub(super) asked: Option<Asked>,
    /// The bits of the field of a Diffie-Hellman exchange that has no name, or 0.
    pub(super) field: usize,
    /// As in the settings.
    pub(super) short: bool,
    pub(super) exporter: Option<Exporter>,
}
impl Met {
    pub fn version(&self) -> Version {
        self.session.version
    }
    /// The names of what the two sides agreed on: the suite, the group of the
    /// key exchange, and the kind of the server's signature.
    pub fn agreed(&self) -> (&'static str, &'static str, &'static str) {
        let suite = names::suite(self.session.suite.id).unwrap_or_default();
        let old = self.version() < Version::Tls12 && !self.resumed;
        let kind = match self.scheme {
            // Before TLS 1.2 the suite alone tells of the signature.
            None if old && suite.contains("DHE-RSA-") => "rsaEncryption",
            None if old && suite.contains("DHE-ECDSA-") => "id-ecPublicKey",
            Some(0x303 | 0x403 | 0x503 | 0x603 | 0x81a..=0x81c) => "id-ecPublicKey",
            Some(0x804..=0x806 | 0x809..=0x80b) => "RSASSA-PSS",
            Some(0x807) => "ED25519",
            Some(0x808) => "ED448",
            Some(own) => lattice::name(own).unwrap_or("rsaEncryption"),
            None => "UNDEF",
        };
        (suite, names::group(self.session.group), kind)
    }
    /// The number of the scheme of the server's signature (RFC 8446 section 4.2.3), and that of
    /// the group of the key exchange, or 0 for one without a curve and without a named field.
    pub fn numbers(&self) -> (Option<u16>, u16) {
        (self.scheme, self.session.group)
    }
    /// The bits of the field of a Diffie-Hellman exchange without a name, or 0.
    pub fn field(&self) -> usize {
        self.field
    }
    /// What the server said when it asked for a certificate, if it did.
    pub fn asked(&self) -> Option<&Asked> {
        self.asked.as_ref()
    }
    /// The session of TLS up to 1.2, if the server keeps it or gave a ticket for it. Those of TLS
    /// 1.3 come later, and `Watch::session` hears of them.
    pub fn session(&self) -> Option<&Session> {
        let own = &self.session;
        (own.version < Version::Tls13 && !own.name.is_empty()).then_some(own)
    }
    /// The number of the session, which TLS 1.3 does not have, and whether its secret is bound
    /// to the whole handshake (RFC 7627).
    pub fn number(&self) -> (&[u8], bool) {
        (&self.session.name, self.session.extended)
    }
    /// The certificates that the server showed, now or when the session began.
    pub fn certificates(&self) -> &[Vec<u8>] {
        &self.session.chain
    }
    /// The certificates from that of the server up to the authority that counts,
    /// or as far as they go. None on a session that goes on.
    pub fn path(&self) -> &[Vec<u8>] {
        &self.path
    }
    /// The public key of the server's certificate, as the DER of its
    /// SubjectPublicKeyInfo (RFC 5280 section 4.1).
    pub fn public_key(&self) -> Vec<u8> {
        cert::public_key_info(self.certificates())
    }
    /// Whether this connection took up an earlier one again.
    pub fn resumed(&self) -> bool {
        self.resumed
    }
    /// The status of the server's certificate, for a client that asked for it
    /// and trusts the certificate.
    pub fn status(&self) -> io::Result<Status> {
        let now = cert::now()?;
        let known = self.status.as_ref();
        Ok(known.map_or(Status::Missing, |raw| {
            cert::status(raw, self.certificates(), now)
        }))
    }
    /// What the server's certificate says about this name.
    pub fn named(&self, host: &[u8]) -> Naming {
        cert::naming(self.certificates(), host)
    }
    /// What is wrong with the server's certificates for someone who trusts no
    /// one: a number of verify(1ssl).
    pub fn trouble(&self) -> io::Result<u8> {
        Ok(cert::verdict(self.certificates(), cert::now()?, self.short))
    }
    /// What draws keys for other protocols from the connection, with TLS 1.3.
    pub fn exporter(&self) -> Option<&Exporter> {
        self.exporter.as_ref()
    }
    /// The protocol that the server chose from those offered, if any.
    pub fn protocol(&self) -> Option<&[u8]> {
        self.session.protocol()
    }
}
