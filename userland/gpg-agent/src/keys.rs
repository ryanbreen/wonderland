//! The private keys: how one is opened with a passphrase that is remembered, or that the user gives,
//! and what becomes of a new passphrase.
use crate::{
    ask::{Client, Question},
    cache::{Kind, Typed},
    now, Agent, Result,
};
use bu_assuan::fault::{self, Fault, AGENT};
use bu_pgp::{
    algorithm::Hash,
    key::PublicKey,
    private::Private,
    say::{hex, Failure},
    store::{self, Form, Kept, List, Over, Shadow},
};
use bu_secret::Secret;
use std::sync::PoisonError;

/// What a key is opened for.
pub struct Wish<'a> {
    pub grip: &'a [u8],
    /// The name of a passphrase that was typed for the command before this one.
    pub nonce: &'a str,
    /// What the user reads. Without it there is a text for all, and so there is for a program on
    /// another machine, whose words nobody can trust.
    pub about: &'a str,
    /// The key signs or opens something, to which its user may have to agree each time.
    pub uses: bool,
    /// What the user reads then, up to the question itself. Without it there is a text for all.
    pub wants: &'a str,
    pub signs: bool,
    /// The program does not want what is remembered for signatures.
    pub skips_cache: bool,
    /// For ssh, the seconds that the passphrase stays, if the key has some of its own.
    pub ssh: Option<Option<u32>>,
    /// The passphrase is asked for even if it is remembered, and not remembered afterwards.
    pub anew: bool,
}
impl<'a> Wish<'a> {
    pub fn of(grip: &'a [u8]) -> Self {
        Self {
            grip,
            nonce: "",
            about: "",
            uses: false,
            wants: "",
            signs: false,
            skips_cache: false,
            ssh: None,
            anew: false,
        }
    }
}
/// A key that is open, and what its file says.
pub struct Opened {
    pub key: Private,
    pub kept: Kept,
    /// The passphrase, or an empty one where there is none.
    pub word: Typed,
}
pub fn failed(own: Failure) -> Fault {
    let text = fault::text(own.code);
    match own.code {
        0 => Fault::new(AGENT, fault::UNUSABLE).with(own.text),
        // Another program's own.
        code if code > 0xffff => Fault::new(AGENT, code & 0xffff).with(own.text),
        code if text == own.text => Fault::new(AGENT, code),
        code => Fault::new(AGENT, code).with(own.text),
    }
}
const ABOUT: &str =
    "Please enter your passphrase, so that the secret key can be unlocked for this session";
/// A key in words that no program chose.
fn named(name: &str, kept: Option<&Kept>) -> String {
    let more = kept.and_then(|own| own.attribute("Label").or(own.remark.as_deref()));
    let more = more.filter(|own| !own.is_empty());
    let more = more.map(|own| format!("\n  ({})", String::from_utf8_lossy(own)));
    format!("\n  {name}{}", more.unwrap_or_default())
}

impl Agent {
    pub fn found(&self, grip: &[u8]) -> Result<(PublicKey, Kept)> {
        let own = self.store.find(grip).map_err(failed)?;
        own.ok_or(Fault::new(AGENT, fault::NO_SECRET))
    }
    pub fn cached(&self, kind: Kind, far: bool, name: &str) -> Option<Typed> {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.get(kind, far, name, now())
    }
    pub fn forget(&self, kind: Kind, far: bool, name: &str) {
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.forget(kind, far, name);
    }
    /// Remember a passphrase for as long as the settings say, or for this long after its last use.
    pub fn remember(&self, kind: Kind, far: bool, name: &str, word: &Typed, life: Option<u32>) {
        let set = self.settings();
        let [usual, most] = match kind {
            Kind::Ssh => [("default-cache-ttl-ssh", 1800), ("max-cache-ttl-ssh", 7200)],
            _ => [("default-cache-ttl", 600), ("max-cache-ttl", 7200)],
        }
        .map(|(name, usual)| set.number(name, usual));
        let times = match kind {
            // It is for the next commands of the same program.
            Kind::Nonce => [Some(600), Some(3600)],
            Kind::Value => [life, None],
            _ => [Some(life.unwrap_or(usual)), Some(most)],
        };
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.put((kind, far, name), word, times, [word.at, now()]);
        let locked = cache.state().1;
        drop(cache);
        if !locked
            && !self
                .told_of_memory
                .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            self.log("passphrases are not in locked memory, because of a limit (ulimit -l)");
        }
        self.wake();
    }
    /// Remember a passphrase under a new random name, which nobody else can know.
    pub fn nonce(&self, word: &Typed) -> Result<String> {
        let own = bu_cipher::random::<12>().map_err(|e| Fault::system(AGENT, &e))?;
        let own = hex(&own);
        self.remember(Kind::Nonce, false, &own, word, None);
        Ok(own)
    }
    /// Whether a key may be used, and whether its user has to agree to that, by its own file or by
    /// the list for ssh, and why, where that is not clear from them. It is the same for a key in a
    /// file, in a card that a file names, and in a card alone, which has no file.
    fn rule(&self, wish: &Wish<'_>, kept: Option<&Kept>, far: bool) -> Result<Option<String>> {
        let list = List::of(&self.home.path);
        if wish.ssh.is_some() && list.is_off(wish.grip) {
            let own = Fault::new(AGENT, fault::NO_SECRET);
            return Err(own.with("sshcontrol switches this key off"));
        }
        if kept.is_some_and(|own| own.asks(far)) {
            return Ok(Some(String::new()));
        }
        let asks = list.asks(wish.grip);
        Ok(asks.then(|| list.doubt(wish.grip).unwrap_or_default()))
    }
    /// Go on with a use of a key only if it may be, and its user agrees where that is wanted. This
    /// is before every use.
    pub fn allowed(
        &self,
        client: &mut Client,
        wish: &Wish<'_>,
        kept: Option<&Kept>,
    ) -> Result<()> {
        if !wish.uses {
            return Ok(());
        }
        let Some(doubt) = self.rule(wish, kept, client.far)? else {
            return Ok(());
        };
        let mut about = match wish.wants {
            "" => format!(
                "A program wants to use the key{}",
                named(&hex(wish.grip), kept)
            ),
            own => own.into(),
        };
        if !doubt.is_empty() {
            self.log(&doubt);
            about = format!("{about}\n{doubt}");
        }
        about += "\nDo you want to allow this?";
        let question = Question {
            about: &about,
            ok: "Allow",
            cancel: "Deny",
            ..Question::default()
        };
        self.agrees(client, &question)
    }
    /// The card with a key, if one has it: the file says so, or there is no file, and the card in
    /// the reader has it. Its user agreed to the use then.
    pub fn in_card(
        &self,
        client: &mut Client,
        wish: &Wish<'_>,
    ) -> Result<Option<(PublicKey, Shadow)>> {
        match self.store.find(wish.grip).map_err(failed)? {
            Some((key, kept)) => {
                let Form::Card(own) = &kept.form else {
                    return Ok(None);
                };
                self.allowed(client, wish, Some(&kept))?;
                Ok(Some((key, own.clone())))
            }
            None => {
                let Some((serial, all)) = self.card_keys() else {
                    return Ok(None);
                };
                let own = all.into_iter().find(|own| own.2 == wish.grip);
                let Some((slot, key, _)) = own else {
                    return Ok(None);
                };
                self.allowed(client, wish, None)?;
                Ok(Some((key, crate::card::shadow(&serial, slot))))
            }
        }
    }
    /// The numbers of a signature over a digest, and the key that made it.
    pub fn signature(
        &self,
        client: &mut Client,
        wish: &Wish<'_>,
        hash: Hash,
        digest: &[u8],
    ) -> Result<(PublicKey, Vec<Vec<u8>>)> {
        if let Some((key, shadow)) = self.in_card(client, wish)? {
            let own = self.card_sign(client, &shadow, &key, hash, digest)?;
            return Ok((key, own));
        }
        let own = self.open(client, wish)?.key;
        let made = own.sign(hash, digest).map_err(failed)?;
        Ok((own.key, made))
    }
    /// Open a key.
    pub fn open(&self, client: &mut Client, wish: &Wish<'_>) -> Result<Opened> {
        let (key, kept) = self.found(wish.grip)?;
        let name = hex(wish.grip);
        if let Form::Card(_) = kept.form {
            return Err(Fault::new(AGENT, fault::UNUSABLE));
        }
        self.allowed(client, wish, Some(&kept))?;
        if let Form::Open(_) = &kept.form {
            let mut kept = kept;
            let none = Form::Card(Shadow::default());
            let Form::Open(key) = std::mem::replace(&mut kept.form, none) else {
                return Err(Fault::new(AGENT, fault::INTERNAL));
            };
            let word = Typed::now(Secret(Vec::new()));
            return Ok(Opened { key, kept, word });
        }
        let kind = if wish.ssh.is_some() {
            Kind::Ssh
        } else {
            Kind::Key
        };
        let try_ = |word: &[u8]| kept.form.open(&key, word).map_err(failed);
        let set = self.settings();
        let skips = wish.skips_cache || set.has("ignore-cache-for-signing");
        let fresh = wish.anew || wish.signs && skips;
        let known = [
            (!wish.nonce.is_empty()).then_some((Kind::Nonce, wish.nonce)),
            (!fresh).then_some((kind, &name[..])),
        ];
        for (kind, name) in known.into_iter().flatten() {
            let far = client.far && kind != Kind::Nonce;
            let Some(word) = self.cached(kind, far, name) else {
                continue;
            };
            if let Some(key) = try_(&word)? {
                return Ok(Opened { key, kept, word });
            }
            self.forget(kind, far, name);
        }
        // The parts of a key have one passphrase as a rule, and so have the keys of a user. Nothing
        // is signed that way without a question.
        if !fresh && !wish.signs && kind == Kind::Key {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            let last = cache.latest(kind, client.far, now());
            drop(cache);
            if let Some(word) = last {
                if let Some(key) = try_(&word)? {
                    self.remember(kind, client.far, &name, &word, None);
                    return Ok(Opened { key, kept, word });
                }
            }
        }
        let about = match wish.about {
            _ if client.far => format!(
                "Please enter the passphrase to use the key{}",
                named(&name, Some(&kept))
            ),
            "" => ABOUT.into(),
            own => own.to_owned(),
        };
        let letter = match kind {
            Kind::Ssh => 's',
            _ => 'n',
        };
        let question = Question {
            about: &about,
            item: (!wish.anew).then_some((letter, &name)),
            ..Question::default()
        };
        let (key, word) = self.right_word(client, &question, &try_)?;
        let word = Typed::now(word);
        if !wish.anew {
            self.remember(kind, client.far, &name, &word, wish.ssh.flatten());
        }
        Ok(Opened { key, kept, word })
    }
    /// Open a key that comes in, which has no name in the cache yet.
    pub fn opened_by(
        &self,
        client: &mut Client,
        about: &str,
        nonce: &str,
        opens: &dyn Fn(&[u8]) -> Result<Option<Private>>,
    ) -> Result<(Private, Typed)> {
        let known = (!nonce.is_empty()).then(|| self.cached(Kind::Nonce, false, nonce));
        if let Some(word) = known.flatten() {
            if let Some(key) = opens(&word)? {
                return Ok((key, word));
            }
        }
        let question = Question {
            about: if about.is_empty() { ABOUT } else { about },
            ..Question::default()
        };
        let (key, word) = self.right_word(client, &question, opens)?;
        Ok((key, Typed::now(word)))
    }
    /// Put a key into its file, under a passphrase or in the open.
    pub fn save(
        &self,
        key: &Private,
        word: &[u8],
        remark: Option<&[u8]>,
        over: Over<'_>,
    ) -> Result<bool> {
        let raw = store::noted(key, word, remark).map_err(failed)?;
        let done = self.store.put(&key.key, &raw, over).map_err(failed)?;
        self.count_key();
        Ok(done)
    }
}
