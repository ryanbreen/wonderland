//! The messages between a client and a realm (RFC 4120 sections 5.4, 5.5, 5.8, and
//! 5.9).
use crate::{
    bits,
    crypt::{Key, Kind},
    der::*,
    failed, Error, Principal, Ticket,
};
use bu_cipher::der::Der;

/// The tags of the messages, which are their types too.
pub(crate) const FIRST: u8 = 10;
pub(crate) const FIRST_ANSWER: u8 = 11;
pub(crate) const ASK: u8 = 12;
pub(crate) const ANSWER: u8 = 13;
pub(crate) const SHOW: u8 = 14;
pub(crate) const PROVE: u8 = 15;
const CREDENTIALS: u8 = 22;
pub(crate) const FAULT: u8 = 30;
/// The tags of what is encrypted in them.
pub(crate) const AUTHENTICATOR: u8 = 2;
pub(crate) const PARTS: [u8; 2] = [26, 25];
pub(crate) const PROOF: u8 = 27;
const GIFT: u8 = 29;

pub(crate) const TICKET: u8 = 1;
pub(crate) const TICKET_PART: u8 = 3;

/// Bits of a ticket that matter to a server (RFC 4120 section 5.3): it does not count yet, and
/// its realm checked the other realms on the way to it.
pub(crate) const INVALID: u32 = 1 << 24;
pub(crate) const CHECKED: u32 = 1 << 19;

/// What a key is used for (RFC 4120 section 7.5.1).
pub(crate) mod usage {
    pub const STAMP: u32 = 1;
    pub const TICKET: u32 = 2;
    pub const FIRST_ANSWER: u32 = 3;
    pub const ASK_SUM: u32 = 6;
    pub const ASK_AUTHENTICATOR: u32 = 7;
    pub const ANSWER_SESSION: u32 = 8;
    pub const ANSWER_OWN: u32 = 9;
    pub const AUTHENTICATOR: u32 = 11;
    pub const PROOF: u32 = 12;
    pub const CREDENTIALS: u32 = 14;
}

/// A time as the protocol has it: seconds, and millionths of one.
pub(crate) type Moment = (i64, u32);

/// What an authenticator says besides who the client is.
pub(crate) struct Claim<'a> {
    pub(crate) sum: (u32, &'a [u8]),
    pub(crate) own: &'a Key,
    pub(crate) number: u32,
    pub(crate) time: Moment,
}
/// Show a ticket (KRB_AP_REQ).
pub(crate) fn show(
    ticket: &Ticket,
    claim: &Claim,
    usage: u32,
    options: u32,
) -> Result<Vec<u8>, Error> {
    let own = claim.own;
    let text = message(
        AUTHENTICATOR,
        &[
            &field(0, &number(5)),
            &field(1, &crate::der::text(&ticket.client.realm)),
            &field(2, &names(&ticket.client)),
            &field(3, &pair(claim.sum.0, claim.sum.1)),
            &field(4, &number(claim.time.1)),
            &field(5, &time(claim.time.0)),
            &field(6, &pair(own.kind().number(), own.bytes())),
            &field(7, &number(claim.number)),
        ],
    );
    let key = ticket.session()?;
    let text = key.seal(usage, &text)?;
    Ok(message(
        SHOW,
        &[
            &field(0, &number(5)),
            &field(1, &number(SHOW.into())),
            &field(2, &flags(options)),
            &field(3, &ticket.bytes),
            &field(4, &sealed(key.kind().number(), &text)),
        ],
    ))
}

/// A question for a ticket, and what the answer has to fit.
pub(crate) struct Question {
    pub(crate) message: Vec<u8>,
    /// The keys that may open the answer, each for its use.
    keys: Vec<(Key, u32)>,
    /// The type of the answer.
    answer: u8,
    nonce: u32,
    server: Principal,
    client: Principal,
}
impl Question {
    /// Ask with a ticket-granting ticket for one to a server (KRB_TGS_REQ).
    pub(crate) fn new(
        granting: &Ticket,
        server: &Principal,
        options: u32,
        kinds: &[Kind],
        time: Moment,
    ) -> Result<Self, Error> {
        let session = granting.session()?;
        let own = Key::random(session.kind())?;
        // Some programs take this number for one with a sign.
        let nonce = u32::from_be_bytes(bu_cipher::random()?) >> 1;
        let kinds: Vec<_> = kinds.iter().map(|kind| number(kind.number())).collect();
        let kinds: Vec<&[u8]> = kinds.iter().map(|kind| &kind[..]).collect();
        let renew = granting.renew.filter(|_| options & bits::RENEWABLE != 0);
        let renew = renew.map(|until| field(6, &crate::der::time(until)));
        let renew = renew.unwrap_or_default();
        let body = sequence(&[
            &field(0, &flags(options)),
            &field(2, &text(&server.realm)),
            &field(3, &names(server)),
            &field(5, &crate::der::time(granting.end)),
            &renew,
            &field(7, &number(nonce)),
            &field(8, &sequence(&kinds)),
        ]);
        let sum = session.sum(usage::ASK_SUM, &[&body]);
        let claim = Claim {
            sum: (session.kind().sum(), &sum),
            own: &own,
            number: 0,
            time,
        };
        let shown = show(granting, &claim, usage::ASK_AUTHENTICATOR, 0)?;
        // PA-TGS-REQ.
        let proof = sequence(&[&field(1, &number(1)), &field(2, &octets(&shown))]);
        let message = message(
            ASK,
            &[
                &field(1, &number(5)),
                &field(2, &number(ASK.into())),
                &field(3, &sequence(&[&proof])),
                &field(4, &body),
            ],
        );
        Ok(Self {
            message,
            keys: vec![(own, usage::ANSWER_OWN), (session, usage::ANSWER_SESSION)],
            answer: ANSWER,
            nonce,
            server: server.clone(),
            client: granting.client.clone(),
        })
    }
    /// Ask for the first ticket of a client (KRB_AS_REQ), with the key that comes from the
    /// password once the realm said how. Such a question has the time under that key.
    pub(crate) fn first(
        client: &Principal,
        kinds: &[Kind],
        options: u32,
        key: Option<&Key>,
        now: Moment,
    ) -> Result<Self, Error> {
        const DAY: i64 = 86400;
        let server = Principal::granting(&client.realm, &client.realm);
        let nonce = u32::from_be_bytes(bu_cipher::random()?) >> 1;
        let kinds: Vec<_> = kinds.iter().map(|kind| number(kind.number())).collect();
        let kinds: Vec<&[u8]> = kinds.iter().map(|kind| &kind[..]).collect();
        let body = sequence(&[
            &field(0, &flags(options)),
            &field(1, &names(client)),
            &field(2, &text(&client.realm)),
            &field(3, &names(&server)),
            &field(5, &time(now.0 + DAY)),
            &field(7, &number(nonce)),
            &field(8, &sequence(&kinds)),
        ]);
        let mut proof = Vec::new();
        if let Some(key) = key {
            // PA-ENC-TIMESTAMP.
            let stamp = sequence(&[&field(0, &time(now.0)), &field(1, &number(now.1))]);
            let stamp = key.seal(usage::STAMP, &stamp)?;
            let stamp = octets(&sealed(key.kind().number(), &stamp));
            let stamp = sequence(&[&field(1, &number(2)), &field(2, &stamp)]);
            proof = field(3, &sequence(&[&stamp]));
        }
        let message = message(
            FIRST,
            &[
                &field(1, &number(5)),
                &field(2, &number(FIRST.into())),
                &proof,
                &field(4, &body),
            ],
        );
        Ok(Self {
            message,
            keys: key
                .map(|key| (key.clone(), usage::FIRST_ANSWER))
                .into_iter()
                .collect(),
            answer: FIRST_ANSWER,
            nonce,
            server,
            client: client.clone(),
        })
    }
    /// Use the key that comes from the password for an answer that came without a proof.
    pub(crate) fn know(&mut self, key: Key) {
        self.keys = vec![(key, usage::FIRST_ANSWER)];
    }
    /// The ticket in an answer, or why there is none.
    pub(crate) fn answer(&self, bytes: &[u8]) -> Result<Ticket, Error> {
        if let Some(fault) = Fault::read(bytes) {
            return Err(Error::Failed(fault.says(&self.server)));
        }
        let Some(ticket) = self.read(bytes) else {
            return failed("the realm sent a reply that is not valid");
        };
        Ok(ticket)
    }
    fn read(&self, bytes: &[u8]) -> Option<Ticket> {
        let mut der = open(bytes, self.answer)?;
        let known = read_number(&mut der, 0)? == 5;
        let known = known && read_number(&mut der, 1)? == self.answer.into();
        next(&mut der, 2);
        let realm = read_text(&mut der, 3)?;
        let client = read_names(&mut der, 4, realm)?;
        let ticket = next(&mut der, 5)?.0.to_vec();
        let (kind, text) = read_sealed(next(&mut der, 6)?)?;
        let mut keys = self
            .keys
            .iter()
            .filter(|(key, _)| key.kind().number() == kind);
        let text = keys.find_map(|(key, usage)| key.open(*usage, text))?;
        let mut der = PARTS.iter().find_map(|tag| open(&text, *tag))?;
        let (kind, key) = read_pair(next(&mut der, 0)?)?;
        next(&mut der, 1)?;
        let nonce = read_number(&mut der, 2)?;
        next(&mut der, 3);
        let flags = read_flags(&mut der, 4)?;
        let since = read_time(&mut der, 5)?;
        let start = read_time(&mut der, 6).unwrap_or(since);
        let end = read_time(&mut der, 7)?;
        let renew = read_time(&mut der, 8);
        let realm = read_text(&mut der, 9)?;
        let server = read_names(&mut der, 10, realm)?;
        // The realm may know the server by another name, or point to another realm with a
        // ticket for that one. Who asked for such a ticket gets nothing else.
        let fits = self.server.grants().is_none() || server.grants().is_some();
        let good = known && nonce == self.nonce && client == self.client;
        (good && fits && server.realm == self.server.realm).then(|| Ticket {
            client,
            server,
            key: (kind, key.to_vec()),
            start,
            end,
            renew,
            flags,
            bytes: ticket,
        })
    }
}

/// The numbers of KRB_ERROR (RFC 4120 section 7.5.9) that have a meaning here.
pub(crate) mod code {
    pub const UNKNOWN_SERVER: u32 = 7;
    pub const POLICY: u32 = 12;
    pub const KIND: u32 = 14;
    pub const NEEDS_PROOF: u32 = 25;
    pub const CHANGED: u32 = 31;
    pub const LATE: u32 = 32;
    pub const EARLY: u32 = 33;
    pub const NOT_US: u32 = 35;
    pub const OTHER_CLIENT: u32 = 36;
    pub const SKEW: u32 = 37;
    pub const ADDRESS: u32 = 38;
    pub const TYPE: u32 = 40;
    pub const NO_KEY: u32 = 45;
    pub const SUM: u32 = 50;
    pub const TOO_BIG: u32 = 52;
    pub const OTHER: u32 = 60;
}
/// A message that says what went wrong. No key protects it.
pub(crate) struct Fault {
    pub(crate) code: u32,
    says: Vec<u8>,
    /// What comes with the code, such as how to prove a password.
    more: Vec<u8>,
}
impl Fault {
    pub(crate) fn read(bytes: &[u8]) -> Option<Self> {
        let mut der = open(bytes, FAULT)?;
        read_number(&mut der, 0).filter(|version| *version == 5)?;
        // The times of the client and of the server come ahead of the code.
        skip(&mut der, 1..=5);
        let code = read_number(&mut der, 6)?;
        skip(&mut der, 7..=10);
        let says = read_text(&mut der, 11).unwrap_or_default().to_vec();
        let more = read_octets(&mut der, 12).unwrap_or_default().to_vec();
        Some(Self { code, says, more })
    }
    /// The error in words, about a server.
    pub(crate) fn says(&self, server: &Principal) -> String {
        says(self.code, &self.says, server)
    }
}
/// How the key of a user comes from the password: the kind, the salt, and the parameters.
pub(crate) type Recipe = (Kind, Option<Vec<u8>>, Vec<u8>);
/// The best recipe for one of these kinds in a list of PA-DATA (RFC 4120 section 5.2.7), which
/// comes with the answer to `Question::first` or with an error that wants a proof first.
pub(crate) fn recipe(reply: &[u8], kinds: &[Kind]) -> Option<Recipe> {
    const RECIPES: u32 = 19;
    let own = Fault::read(reply).map(|fault| fault.more);
    let mut list = match &own {
        Some(more) => Der(more).seq()?,
        None => {
            let mut der = open(reply, FIRST_ANSWER)?;
            skip(&mut der, 0..=1);
            next(&mut der, 2)?.seq()?
        }
    };
    let mut found: Vec<Recipe> = Vec::new();
    while list.end().is_none() {
        let mut entry = list.seq()?;
        let kind = read_number(&mut entry, 1);
        let bytes = read_octets(&mut entry, 2)?;
        if kind != Some(RECIPES) {
            continue;
        }
        let mut recipes = Der(bytes).seq()?;
        while recipes.end().is_none() {
            let mut recipe = recipes.seq()?;
            let kind = read_number(&mut recipe, 0).and_then(Kind::of);
            let salt = read_text(&mut recipe, 1).map(<[u8]>::to_vec);
            let more = read_octets(&mut recipe, 2).unwrap_or_default().to_vec();
            found.extend(kind.map(|kind| (kind, salt, more)));
        }
    }
    found.retain(|(kind, ..)| kinds.contains(kind));
    found.sort_by_key(|(kind, ..)| kinds.iter().position(|own| own == kind));
    found.into_iter().next()
}
/// The text of an error, with what a realm adds to one that has none here.
pub(crate) fn says(code: u32, more: &[u8], server: &Principal) -> String {
    let text = match code {
        6 => "The user is not in the Kerberos database",
        code::UNKNOWN_SERVER => {
            return format!("Server {server} not found in Kerberos database");
        }
        12 => "KDC policy rejects request",
        13 => "KDC can't fulfill requested option",
        14 => "KDC has no support for encryption type",
        18 => "Client's credentials have been revoked",
        23 => "Password has expired",
        24 => "Preauthentication failed",
        31 => "Decrypt integrity check failed",
        32 => "Ticket expired",
        33 => "Ticket not yet valid",
        34 => "Request is a replay",
        35 => "The ticket isn't for us",
        36 => "Ticket/authenticator do not match",
        37 => "Clock skew too great",
        38 => "Incorrect net address",
        40 => "Invalid message type",
        41 => "Message stream modified",
        50 => "Inappropriate type of checksum in message",
        60 => "Generic error (see e-text)",
        68 => "Wrong realm",
        code => {
            let says = String::from_utf8_lossy(more);
            let says = says.trim_end_matches('\0');
            let mark = if says.is_empty() { "" } else { ": " };
            return format!("Kerberos error {code}{mark}{says}");
        }
    };
    text.into()
}
/// The message for an error of a server or of a realm.
pub(crate) fn fault(code: u32, own: &Principal, (now, part): Moment) -> Vec<u8> {
    message(
        FAULT,
        &[
            &field(0, &number(5)),
            &field(1, &number(FAULT.into())),
            &field(4, &time(now)),
            &field(5, &number(part)),
            &field(6, &number(code)),
            &field(9, &text(&own.realm)),
            &field(10, &names(own)),
        ],
    )
}

/// Hand a ticket-granting ticket on (KRB_CRED), for the server that knows `key`.
pub(crate) fn give(ticket: &Ticket, key: &Key, (now, part): Moment) -> Result<Vec<u8>, Error> {
    let (kind, bytes) = &ticket.key;
    let renew = ticket
        .renew
        .map(|until| field(7, &time(until)))
        .unwrap_or_default();
    let info = sequence(&[
        &field(0, &pair(*kind, bytes)),
        &field(1, &text(&ticket.client.realm)),
        &field(2, &names(&ticket.client)),
        &field(3, &flags(ticket.flags)),
        &field(5, &time(ticket.start)),
        &field(6, &time(ticket.end)),
        &renew,
        &field(8, &text(&ticket.server.realm)),
        &field(9, &names(&ticket.server)),
    ]);
    let parts = message(
        GIFT,
        &[
            &field(0, &sequence(&[&info])),
            &field(2, &time(now)),
            &field(3, &number(part)),
        ],
    );
    let parts = key.seal(usage::CREDENTIALS, &parts)?;
    Ok(message(
        CREDENTIALS,
        &[
            &field(0, &number(5)),
            &field(1, &number(CREDENTIALS.into())),
            &field(2, &sequence(&[&ticket.bytes])),
            &field(3, &sealed(key.kind().number(), &parts)),
        ],
    ))
}

/// What a server proves with (EncAPRepPart).
pub(crate) struct Proof {
    pub(crate) time: Moment,
    pub(crate) own: Option<Key>,
    pub(crate) number: u32,
}
/// The proof in a reply to a shown ticket (KRB_AP_REP).
pub(crate) fn proof(bytes: &[u8], key: &Key) -> Option<Proof> {
    let mut der = open(bytes, PROVE)?;
    let known = read_number(&mut der, 0)? == 5 && read_number(&mut der, 1)? == PROVE.into();
    let (kind, text) = read_sealed(next(&mut der, 2)?)?;
    if !known || kind != key.kind().number() {
        return None;
    }
    let text = key.open(usage::PROOF, text)?;
    let mut der = open(&text, PROOF)?;
    let seconds = read_time(&mut der, 0)?;
    let part = read_number(&mut der, 1)?;
    let own = match next(&mut der, 2) {
        Some(pair) => {
            let (kind, bytes) = read_pair(pair)?;
            Some(Key::new(kind, bytes)?)
        }
        None => None,
    };
    let number = next(&mut der, 3).and_then(|der| signed(der));
    Some(Proof {
        time: (seconds, part),
        own,
        number: number.unwrap_or(0),
    })
}
/// A number of 32 bits, from a program that may have taken it for one with a sign.
pub(crate) fn signed(mut der: Der) -> Option<u32> {
    let bytes = der.read(INTEGER)?;
    let first = if *bytes.first()? >= 128 { u32::MAX } else { 0 };
    (bytes.len() <= 5).then(|| bytes.iter().fold(first, |n, b| n << 8 | u32::from(*b)))
}

/// The server's side of `proof`.
pub(crate) fn prove(proof: &Proof, key: &Key) -> Result<Vec<u8>, Error> {
    let own = proof.own.as_ref();
    let own = own.map(|own| field(2, &pair(own.kind().number(), own.bytes())));
    let part = message(
        PROOF,
        &[
            &field(0, &time(proof.time.0)),
            &field(1, &number(proof.time.1)),
            &own.unwrap_or_default(),
            &field(3, &number(proof.number)),
        ],
    );
    let part = key.seal(usage::PROOF, &part)?;
    Ok(message(
        PROVE,
        &[
            &field(0, &number(5)),
            &field(1, &number(PROVE.into())),
            &field(2, &sealed(key.kind().number(), &part)),
        ],
    ))
}
/// The ticket in a message of `give`.
pub(crate) fn given(bytes: &[u8], key: &Key) -> Option<Ticket> {
    let mut der = open(bytes, CREDENTIALS)?;
    skip(&mut der, 0..=1);
    let ticket = next(&mut der, 2)?.seq()?.0.to_vec();
    let (_, part) = read_sealed(next(&mut der, 3)?)?;
    let part = key.open(usage::CREDENTIALS, part)?;
    let mut der = next(&mut open(&part, GIFT)?, 0)?.seq()?.seq()?;
    let (kind, session) = read_pair(next(&mut der, 0)?)?;
    let realm = read_text(&mut der, 1)?;
    let client = read_names(&mut der, 2, realm)?;
    let flags = read_flags(&mut der, 3)?;
    let since = read_time(&mut der, 4);
    let start = read_time(&mut der, 5).or(since).unwrap_or(0);
    let end = read_time(&mut der, 6)?;
    let renew = read_time(&mut der, 7);
    let realm = read_text(&mut der, 8)?;
    Some(Ticket {
        client,
        server: read_names(&mut der, 9, realm)?,
        key: (kind, session.to_vec()),
        start,
        end,
        renew,
        flags,
        bytes: ticket,
    })
}
