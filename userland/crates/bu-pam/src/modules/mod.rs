//! The modules, each after its own manual page in Linux-PAM.
use crate::{code::Code, engine::Call};

/// How a module answers a call.
pub type Answer = fn(&mut Call) -> Code;

/// A module, by the name that rules have for it. What it has no answer for is an error of
/// the rule that asks.
pub struct Module {
    pub name: &'static str,
    pub authenticate: Option<Answer>,
    pub credentials: Option<Answer>,
    pub account: Option<Answer>,
    pub open: Option<Answer>,
    pub close: Option<Answer>,
    pub password: Option<Answer>,
}
impl Module {
    pub const fn new(name: &'static str) -> Self {
        Self { name, authenticate: None, credentials: None, account: None, open: None, close: None, password: None }
    }
    pub const fn auth(self, authenticate: Answer, credentials: Answer) -> Self {
        Self { authenticate: Some(authenticate), credentials: Some(credentials), ..self }
    }
    pub const fn account(self, account: Answer) -> Self {
        Self { account: Some(account), ..self }
    }
    pub const fn session(self, open: Answer, close: Answer) -> Self {
        Self { open: Some(open), close: Some(close), ..self }
    }
    pub const fn password(self, password: Answer) -> Self {
        Self { password: Some(password), ..self }
    }
    const fn all(self, answer: Answer) -> Self {
        self.auth(answer, answer).account(answer).session(answer, answer).password(answer)
    }
}

static MODULES: &[Module] = &[
    Module::new("pam_deny.so").auth(deny, |_| Code::CredErr).account(deny).session(|_| Code::SessionErr, |_| Code::SessionErr)
        .password(|_| Code::AuthtokErr),
    Module::new("pam_permit.so").all(|_| Code::Success),
];

/// The module of this name, if there is one.
pub fn find(name: &str) -> Option<&'static Module> {
    MODULES.iter().find(|module| module.name == name)
}

fn deny(_: &mut Call) -> Code {
    Code::AuthErr
}
