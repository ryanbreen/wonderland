//! A transaction of a program with its rules: what pam_start(3) begins and pam_end(3) ends.
use crate::{
    code::Code,
    openpam,
    rules::{Action, Find, Kind, Reader, Refused, Rule, Stacks, Step, Target},
    Secret,
};
use bu_accounts::variables::{listed, RISKY};
use std::{
    any::Any,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

/// LOG_AUTHPRIV of syslog(3), and the priorities.
const FACILITY: u8 = 10 * 8;
pub const ALERT: u8 = 1;
pub const CRITICAL: u8 = 2;
pub const ERROR: u8 = 3;
pub const WARNING: u8 = 4;
pub const NOTICE: u8 = 5;
pub const INFO: u8 = 6;
pub const DEBUG: u8 = 7;

/// The conversation is over: the input ended, a signal came, or the time was up.
#[derive(Clone, Copy, Debug)]
pub struct Ended;

/// How the program talks with its user. That is the program's, and never a module's.
pub trait Talk {
    /// Show a prompt and read the answer, which nobody sees if it is `hidden`.
    fn ask(&mut self, hidden: bool, prompt: &[u8]) -> Result<Secret, Ended>;
    /// Show a line, or the text of an error.
    fn tell(&mut self, is_error: bool, text: &[u8]);
    /// Let a refusal wait.
    fn wait(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// What a program tells of itself and of its user, with the names of pam_set_item(3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    User,
    Terminal,
    RemoteHost,
    RemoteUser,
    UserPrompt,
    /// The word before "password" in the prompts for a new one.
    TokenType,
}

/// What a program can ask for with a call.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flags {
    /// No module shows anything but its questions.
    pub silent: bool,
    /// An account without a password lets nobody in.
    pub no_empty: bool,
    /// Only a password that is too old is changed.
    pub expired_only: bool,
}

/// Which call of a module this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Authenticate,
    /// Give the user the credentials.
    Establish,
    /// Take them away.
    Delete,
    Account,
    Open,
    Close,
    /// The first round of a new password, in which nothing changes.
    Check,
    /// The second one.
    Update,
}
impl Phase {
    /// The word for a line in the log.
    fn word(self) -> &'static str {
        match self {
            Phase::Establish | Phase::Delete => "setcred",
            Phase::Check | Phase::Update => "chauthtok",
            _ => self.kind().word(),
        }
    }
    fn kind(self) -> Kind {
        match self {
            Phase::Authenticate | Phase::Establish | Phase::Delete => Kind::Auth,
            Phase::Account => Kind::Account,
            Phase::Open | Phase::Close => Kind::Session,
            Phase::Check | Phase::Update => Kind::Password,
        }
    }
}

/// Variables, by their names.
type Variables = Vec<(Vec<u8>, Vec<u8>)>;
fn value<'a>(all: &'a Variables, name: &[u8]) -> Option<&'a [u8]> {
    all.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_slice())
}
fn put(all: &mut Variables, name: &[u8], value: Option<&[u8]>) {
    let at = all.iter().position(|(known, _)| known == name);
    match (at, value) {
        (Some(at), Some(value)) => all[at].1 = value.to_vec(),
        (None, Some(value)) => all.push((name.to_vec(), value.to_vec())),
        (Some(at), None) => drop(all.remove(at)),
        (None, None) => {}
    }
}

pub struct Handle {
    /// The service, whose file has the rules.
    service: String,
    /// The program, for its lines in the log.
    program: String,
    items: [Option<Vec<u8>>; 6],
    /// The password that the user typed, and the one that it replaces.
    pub(crate) token: Option<Secret>,
    pub(crate) old_token: Option<Secret>,
    /// What the modules and the files of the system set.
    trusted: Variables,
    /// The same together with what a user wrote, by the ID of that user. Each is for a session of
    /// that user alone: a program with the rights of another one never gets it.
    own: BTreeMap<u32, Variables>,
    /// The lines that the log has once.
    noted: RefCell<BTreeSet<String>>,
    data: BTreeMap<&'static str, Box<dyn Any>>,
    stacks: [Stacks; 2],
    /// Whether the rules of auth, and of session, have run, so that the other call of the
    /// pair takes the same way.
    ran: [bool; 4],
    /// Whether the rules are those of FreeBSD, where no call takes the way of another one.
    pub(crate) is_freebsd: bool,
    delay: Duration,
    /// The real user ID, unless the program has changed it.
    caller: Option<u32>,
}

/// What a stack has come to so far.
#[derive(Clone, Copy)]
struct State {
    /// Whether some answer counts yet, and whether it is good.
    good: Option<bool>,
    code: Code,
}
/// Where the rules go on.
enum Next {
    On,
    /// The stack has its answer.
    End,
}

impl Handle {
    /// Read the rules of a service. Without rules that can be read whole there is no
    /// handle, and so nobody gets in.
    pub fn start(program: &str, service: &str, user: Option<&[u8]>) -> Result<Self, Code> {
        Self::start_with(Path::new("/"), program, service, user, crate::modules::find)
    }
    /// The same with the rules and the modules of FreeBSD.
    pub fn start_on_freebsd(root: &Path, program: &str, service: &str, user: Option<&[u8]>) -> Result<Self, Code> {
        let read = |service: &str| (openpam::read(root, crate::modules::freebsd::find, service), Vec::new());
        let handle = Self::begin(read, program, service, user)?;
        Ok(Self { is_freebsd: true, ..handle })
    }
    /// The same below another root directory, and with other modules.
    pub fn start_with(
        root: &Path,
        program: &str,
        service: &str,
        user: Option<&[u8]>,
        find: Find,
    ) -> Result<Self, Code> {
        let read = |service: &str| {
            let mut reader = Reader::new(root, find);
            (reader.read(service), reader.said)
        };
        Self::begin(read, program, service, user)
    }
    /// `read` gives the rules of a service, and what the log has to know.
    fn begin(
        read: impl FnOnce(&str) -> (Result<[Stacks; 2], Refused>, Vec<String>),
        program: &str,
        service: &str,
        user: Option<&[u8]>,
    ) -> Result<Self, Code> {
        // Only the last part of a path counts, and no letter is a capital, neither in the name of
        // the file nor in what the modules see. So it is with Debian 13's.
        let service = service.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
        let mut handle = Self {
            service,
            program: program.into(),
            items: Default::default(),
            token: None,
            old_token: None,
            trusted: Variables::new(),
            own: BTreeMap::new(),
            noted: RefCell::default(),
            data: BTreeMap::new(),
            stacks: Default::default(),
            ran: [false; 4],
            is_freebsd: false,
            delay: Duration::ZERO,
            caller: None,
        };
        handle.set(Item::User, user);
        let (read, said) = read(&handle.service);
        for line in said {
            handle.log(ERROR, &format!("PAM {line}"));
        }
        handle.stacks = read.map_err(|why| {
            handle.log(ERROR, &format!("PAM {}", why.0));
            Code::Abort
        })?;
        Ok(handle)
    }

    /// Say who runs a program that has taken root's real user ID.
    pub fn called_by(&mut self, uid: u32) {
        self.caller = Some(uid);
    }
    pub(crate) fn caller(&self) -> u32 {
        self.caller.unwrap_or_else(bu_sys::accounts::session::caller_uid)
    }
    pub(crate) fn program(&self) -> &str {
        &self.program
    }
    pub fn service(&self) -> &str {
        &self.service
    }
    pub fn item(&self, item: Item) -> Option<&[u8]> {
        self.items[item as usize].as_deref()
    }
    pub fn set(&mut self, item: Item, value: Option<&[u8]>) {
        self.items[item as usize] = value.map(<[u8]>::to_vec);
    }
    /// The variables that the modules give a session. What a user wrote is among them only for the
    /// user with this ID, whose rights, and no more, the programs of the session have to have.
    pub fn variables(&self, user: Option<u32>) -> &[(Vec<u8>, Vec<u8>)] {
        self.list(user)
    }
    fn list(&self, user: Option<u32>) -> &Variables {
        user.and_then(|user| self.own.get(&user)).unwrap_or(&self.trusted)
    }
    pub(crate) fn variable(&self, user: Option<u32>, name: &[u8]) -> Option<&[u8]> {
        value(self.list(user), name)
    }
    /// Set a variable, or take it out.
    pub fn set_variable(&mut self, name: &[u8], value: Option<&[u8]>) {
        put(&mut self.trusted, name, value);
        for own in self.own.values_mut() {
            put(own, name, value);
        }
    }
    /// The same with what this user wrote.
    pub(crate) fn set_users_variable(&mut self, user: u32, name: &[u8], value: Option<&[u8]>) {
        put(self.own.entry(user).or_insert_with(|| self.trusted.clone()), name, value);
    }
    /// Whether this user has a part in the value that a session of theirs has for a name.
    pub(crate) fn is_users(&self, user: Option<u32>, name: &[u8]) -> bool {
        self.variable(user, name) != value(&self.trusted, name)
    }
    /// The variables for a program that a rule starts: nothing that a user wrote, and nothing that
    /// changes how a program is loaded.
    pub(crate) fn variables_of_programs(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        let all = self.trusted.iter().map(|(name, value)| (&name[..], &value[..]));
        all.filter(|(name, value)| !value.starts_with(b"()") && !listed(RISKY.iter().map(|name| name.as_bytes()), name, b""))
    }
    /// What a module keeps from one call to the next.
    pub(crate) fn kept<T: Any>(&self, name: &str) -> Option<&T> {
        self.data.get(name)?.downcast_ref()
    }
    pub(crate) fn keep(&mut self, name: &'static str, value: impl Any) {
        self.data.insert(name, Box::new(value));
    }
    pub(crate) fn take_kept<T: Any>(&mut self, name: &str) -> Option<T> {
        self.data.remove(name)?.downcast().ok().map(|kept| *kept)
    }
    pub(crate) fn drop_kept(&mut self, name: &str) {
        self.data.remove(name);
    }
    /// Ask that a refusal takes at least about this long.
    pub fn delay(&mut self, time: Duration) {
        self.delay = self.delay.max(time);
    }
    /// A line in the system's log.
    pub(crate) fn log(&self, priority: u8, text: &str) {
        // As with syslog(3), nobody hears of a syslogd that is not there.
        let _ = bu_syslog::local(FACILITY + priority, self.program.as_bytes(), text.as_bytes());
    }

    /// The same for something that is so at each call. One line tells it.
    pub(crate) fn log_once(&self, priority: u8, text: &str) {
        if self.noted.borrow_mut().insert(text.into()) {
            self.log(priority, text);
        }
    }

    /// Whether the user is who they say.
    pub fn authenticate(&mut self, talk: &mut dyn Talk, flags: Flags) -> Code {
        self.delay = Duration::ZERO;
        self.drop_kept(crate::modules::SHOWN);
        let code = self.run(Phase::Authenticate, talk, flags);
        crate::modules::settle(self, code.is_success());
        self.finish(code, talk)
    }
    /// Passwords do not outlive the call that they were typed for, and a refusal waits.
    fn finish(&mut self, code: Code, talk: &mut dyn Talk) -> Code {
        (self.token, self.old_token) = (None, None);
        let time = std::mem::take(&mut self.delay);
        if !code.is_success() && !time.is_zero() {
            talk.wait(about(time));
        }
        code
    }
    /// Give the user credentials, such as groups, before the session, or take them away.
    pub fn credentials(&mut self, talk: &mut dyn Talk, establish: bool, flags: Flags) -> Code {
        self.run(if establish { Phase::Establish } else { Phase::Delete }, talk, flags)
    }
    /// Whether the account may be used now.
    pub fn account(&mut self, talk: &mut dyn Talk, flags: Flags) -> Code {
        self.run(Phase::Account, talk, flags)
    }
    pub fn open(&mut self, talk: &mut dyn Talk, flags: Flags) -> Code {
        self.run(Phase::Open, talk, flags)
    }
    pub fn close(&mut self, talk: &mut dyn Talk, flags: Flags) -> Code {
        self.run(Phase::Close, talk, flags)
    }
    /// Have the user choose a new password.
    pub fn password(&mut self, talk: &mut dyn Talk, flags: Flags) -> Code {
        self.delay = Duration::ZERO;
        let mut code = self.run(Phase::Check, talk, flags);
        if code.is_success() {
            code = self.run(Phase::Update, talk, flags);
        }
        self.finish(code, talk)
    }

    fn run(&mut self, phase: Phase, talk: &mut dyn Talk, flags: Flags) -> Code {
        let kind = phase.kind() as usize;
        let Some(owner) = self.stacks.iter().position(|stacks| !stacks.0[kind].is_empty()) else {
            let word = phase.kind().word();
            self.log(ERROR, &format!("PAM no rules of {word} for {}", self.service.escape_debug()));
            return Code::PermDenied;
        };
        // The second call of a pair takes the way of the first one.
        let second = matches!(phase, Phase::Establish | Phase::Delete | Phase::Close);
        let again = second && self.ran[kind] && !self.is_freebsd;
        self.ran[kind] |= matches!(phase, Phase::Authenticate | Phase::Open);
        let mut steps = std::mem::take(&mut self.stacks[owner].0[kind]);
        if !again {
            forget_way(&mut steps);
        }
        let mut state = State { good: None, code: Code::PermDenied };
        let all_count = self.is_freebsd && matches!(phase, Phase::Establish | Phase::Delete | Phase::Check);
        let mut run = Run { pam: self, talk, phase, flags, again, all_count };
        run.steps(&mut steps, &mut state);
        self.stacks[owner].0[kind] = steps;
        match state.good {
            Some(_) => state.code,
            // Nothing that counts has said yes.
            None => Code::PermDenied,
        }
    }
}

/// A time at random, up to half more or less, so that it tells nothing.
fn about(time: Duration) -> Duration {
    let mut random = [0; 4];
    match bu_sys::random_bytes(&mut random) {
        Ok(_) => time.mul_f64(0.5 + f64::from(u32::from_ne_bytes(random)) / f64::from(u32::MAX)),
        Err(_) => time,
    }
}

fn forget_way(steps: &mut [Step]) {
    for step in steps {
        match step {
            Step::Rule(rule) => rule.chosen = None,
            Step::Stack(inner) => forget_way(inner),
        }
    }
}

struct Run<'a> {
    pam: &'a mut Handle,
    talk: &'a mut dyn Talk,
    phase: Phase,
    flags: Flags,
    again: bool,
    /// Whether no rule but `requisite` ends the stack: "sufficient and binding modules are treated as
    /// optional by pam_setcred(3), and in the PAM_PRELIM_CHECK phase" (pam.conf(5) of FreeBSD).
    all_count: bool,
}
impl Run<'_> {
    /// Go through the rules of a file.
    fn steps(&mut self, steps: &mut [Step], state: &mut State) -> Next {
        let start = *state;
        let mut skip = 0;
        for step in steps.iter_mut() {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let rule = match step {
                Step::Rule(rule) => rule,
                Step::Stack(inner) => {
                    // What ends the inner rules ends only those.
                    self.steps(inner, state);
                    continue;
                }
            };
            let code = self.call(rule);
            let way = rule.chosen.filter(|_| self.again);
            let control = rule.control.of(code);
            let control = match self.all_count && rule.control.of(Code::Success) == Action::Done {
                true if control == Action::Done => Action::Ok,
                true => Action::Ignore,
                false => control,
            };
            let (action, first) = way.unwrap_or((control, code));
            rule.chosen = Some((action, first));
            match action {
                Action::Ignore => {}
                Action::Ok | Action::Done => {
                    let counts = code != Code::Ignore || first == code;
                    if counts && (state.good.is_none() || state.good == Some(true) && state.code == Code::Success) {
                        *state = State { good: Some(true), code };
                    }
                    if action == Action::Done && state.good == Some(true) {
                        return Next::End;
                    }
                }
                Action::Bad | Action::Die => {
                    if state.good != Some(false) {
                        let is_no = !matches!(code, Code::Success | Code::Ignore);
                        *state = State { good: Some(false), code: if is_no { code } else { Code::PermDenied } };
                    }
                    if action == Action::Die {
                        return Next::End;
                    }
                }
                Action::Reset => *state = start,
                Action::Jump(count) => skip = count,
            }
        }
        if skip > 0 {
            self.pam.log(ERROR, "PAM a rule jumps behind the last one");
            *state = State { good: Some(false), code: Code::PermDenied };
        }
        Next::On
    }

    fn call(&mut self, rule: &Rule) -> Code {
        let what = format!("{}({}:{})", rule.name.escape_debug(), self.pam.service.escape_debug(), self.phase.word());
        let module = match rule.target {
            Target::Module(module) => module,
            Target::Nothing => return Code::PermDenied,
            Target::Unknown => {
                if !rule.quiet {
                    self.pam.log(ERROR, &format!("PAM {what}: there is no such module"));
                }
                return Code::ModuleUnknown;
            }
        };
        let answer = match self.phase {
            Phase::Authenticate => module.authenticate,
            Phase::Establish | Phase::Delete => module.credentials,
            Phase::Account => module.account,
            Phase::Open => module.open,
            Phase::Close => module.close,
            Phase::Check | Phase::Update => module.password,
        };
        let Some(answer) = answer else {
            self.pam.log(ERROR, &format!("PAM {what}: the module has no such call"));
            return Code::ModuleUnknown;
        };
        answer(&mut Call {
            pam: self.pam,
            talk: self.talk,
            args: &rule.args,
            phase: self.phase,
            flags: self.flags,
            module: module.name.trim_end_matches(".so"),
            refuses_unknown: matches!(rule.control.of(Code::UserUnknown), Action::Bad | Action::Die),
        })
    }
}

/// What a module has to answer a call with.
pub struct Call<'a> {
    pub pam: &'a mut Handle,
    pub talk: &'a mut dyn Talk,
    pub args: &'a [Vec<u8>],
    pub phase: Phase,
    pub flags: Flags,
    pub(crate) module: &'static str,
    /// Whether the rule lets nobody in for whom the module answers `UserUnknown`.
    pub(crate) refuses_unknown: bool,
}
impl<'a> Call<'a> {
    /// Whether an argument is this word.
    pub(crate) fn has(&self, word: &str) -> bool {
        self.args.iter().any(|arg| arg == word.as_bytes())
    }
    /// What follows the last argument that starts with `NAME=`.
    pub(crate) fn value(&self, start: &str) -> Option<&'a [u8]> {
        self.args.iter().rev().find_map(|arg| arg.strip_prefix(start.as_bytes()))
    }
    pub(crate) fn number(&self, start: &str) -> Option<u64> {
        std::str::from_utf8(self.value(start)?).ok()?.parse().ok()
    }
    /// A line in the log, with the module, the service, and the call.
    pub(crate) fn log(&self, priority: u8, text: &str) {
        self.pam.log(priority, &self.line(text));
    }
    pub(crate) fn log_once(&self, priority: u8, text: &str) {
        self.pam.log_once(priority, &self.line(text));
    }
    fn line(&self, text: &str) -> String {
        format!("{}({}:{}): {text}", self.module, self.pam.service.escape_debug(), self.phase.word())
    }
    /// The flags as the number that a module gets there.
    pub(crate) fn bits(&self) -> u32 {
        let phase = match self.phase {
            Phase::Establish => 2,
            Phase::Delete => 4,
            Phase::Check => 0x4000,
            Phase::Update => 0x2000,
            _ => 0,
        };
        let Flags { silent, no_empty, expired_only } = self.flags;
        phase | u32::from(no_empty) | u32::from(expired_only) << 5 | u32::from(silent) << 15
    }
    pub(crate) fn say(&mut self, text: &[u8]) {
        if !self.flags.silent {
            self.talk.tell(false, text);
        }
    }
    pub(crate) fn complain(&mut self, text: &[u8]) {
        if !self.flags.silent {
            self.talk.tell(true, text);
        }
    }
    pub(crate) fn item(&self, item: Item) -> Option<&[u8]> {
        self.pam.item(item)
    }
    /// The same as text for a line in the log.
    pub(crate) fn shown(&self, item: Item) -> String {
        self.item(item).unwrap_or_default().escape_ascii().to_string()
    }
    /// The name of the user, asked for if the program has none.
    pub(crate) fn user(&mut self) -> Result<Vec<u8>, Code> {
        if let Some(user) = self.item(Item::User) {
            return Ok(user.to_vec());
        }
        let prompt = self.item(Item::UserPrompt).unwrap_or(b"login:").to_vec();
        let name = self.talk.ask(false, &prompt).map_err(|Ended| Code::ConvErr)?;
        self.pam.set(Item::User, Some(&name.0));
        Ok(name.0.clone())
    }
}
