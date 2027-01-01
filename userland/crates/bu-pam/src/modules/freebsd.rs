//! The modules that rules on FreeBSD can name, after its manual pages. Those of the same name on
//! Linux do other things, so that each has its own answer here. The ones that are not in this list,
//! such as pam_krb5.so, are unknown, and a rule that requires one lets nobody in.
use super::*;
use crate::engine::WARNING;
use bu_accounts::Database;
use bu_sys::accounts::class;

static MODULES: &[Module] = &[
    Module::new("pam_deny.so").all(small::deny, small::deny),
    Module::new("pam_google_authenticator.so").auth(authenticator::authenticate, success),
    Module::new("pam_group.so").auth(group, success).account(group),
    // sshd writes its logins down itself.
    Module::new("pam_lastlog.so").session(success, success),
    Module::new("pam_login_access.so").account(login_access),
    Module::new("pam_nologin.so").account(nologin),
    Module::new("pam_oath.so").auth(oath::authenticate, success),
    Module::new("pam_permit.so").all(success, success),
    Module::new("pam_rootok.so").auth(small::rootok, success),
    Module::new("pam_self.so").auth(self_, success),
    Module::new("pam_unix.so").auth(unix_authenticate, success).account(unix_account).password(unix::password),
    Module::new("pam_xdg.so").session(xdg::open, xdg::close),
];
/// The module of this name, if there is one.
pub fn find(name: &str) -> Option<&'static Module> {
    MODULES.iter().find(|module| module.name == name)
}

/// Tell the user why, unless the rule says no_warn.
fn complain(call: &mut Call, text: &[u8]) {
    if !call.has("no_warn") {
        call.talk.tell(true, text);
    }
}

fn unix_authenticate(call: &mut Call) -> Code {
    // A password of NIS is not here, and a rule that wants one, or that of somebody else, says no.
    if let Some(option) = ["nis_pass", "auth_as_self"].into_iter().find(|option| call.has(option)) {
        call.log(ERROR, &format!("the option {option} is not here"));
        return Code::ServiceErr;
    }
    // Without these two a password that an earlier module had is not this one's.
    let earlier = call.pam.token.is_some();
    if earlier && !call.has("try_first_pass") && !call.has("use_first_pass") {
        call.pam.token = None;
    }
    let code = unix::check(call);
    if code.is_success() || !earlier || !call.has("try_first_pass") || call.has("use_first_pass") {
        return code;
    }
    call.pam.token = None;
    unix::check(call)
}

fn unix_account(call: &mut Call) -> Code {
    let name = match call.user() {
        Ok(name) => String::from_utf8_lossy(&name).into_owned(),
        Err(code) => return code,
    };
    // An account that pw(8) has locked is locked for keys too.
    let files = Database::read_for_login(Path::new("/"));
    if files.is_ok_and(|files| files.shadow(&name).is_some_and(|own| own.fields[1].starts_with(b"!"))) {
        call.log(WARNING, &format!("the account {} is locked", name.escape_debug()));
        return Code::AuthErr;
    }
    // sshd has no terminal yet, and gives a word in its place.
    let own = |item| call.item(item).map(|value| String::from_utf8_lossy(value).into_owned());
    let tty = own(Item::Terminal).filter(|name| name != "ssh");
    if let Some(why) = class::refusal(&name, tty.as_deref(), own(Item::RemoteHost).as_deref()) {
        call.log(WARNING, &format!("{}: {why}", name.escape_debug()));
        return Code::AuthErr;
    }
    unix::account(call)
}

/// The file of nologin(5), which the class of the user in login.conf(5) can name.
fn nologin(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => String::from_utf8_lossy(&user.name).into_owned(),
        Err(code) => return code,
    };
    if class::flag(&user, "ignorenologin") {
        return Code::Success;
    }
    let file = class::text(&user, "nologin").unwrap_or_else(|| "/var/run/nologin".into());
    match text(&file) {
        Ok(None) => Code::Success,
        Ok(Some(text)) => {
            complain(call, &text);
            Code::AuthErr
        }
        Err(error) => {
            call.log(ERROR, &why(&file, &error));
            Code::SystemErr
        }
    }
}

fn login_access(call: &mut Call) -> Code {
    access::check_in(call, &access::FREEBSD)
}

fn self_(call: &mut Call) -> Code {
    let target = match user(call) {
        Ok(user) => user.uid,
        Err(code) => return code,
    };
    let own = call.pam.caller();
    if own == target && (own != 0 || call.has("allow_root")) { Code::Success } else { Code::AuthErr }
}

fn group(call: &mut Call) -> Code {
    if call.has("luser") && call.has("ruser") {
        call.log(ERROR, "luser and ruser do not go together");
        return Code::ServiceErr;
    }
    let target = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    if call.has("root_only") && target.uid != 0 {
        return Code::Ignore;
    }
    let who = if call.has("luser") { target } else {
        match caller(call) {
            Some(caller) => caller,
            None => return Code::AuthErr,
        }
    };
    let name = call.value("group=").unwrap_or(b"wheel").to_vec();
    let deny = call.has("deny");
    let is_in = match database::find_group(&name) {
        Ok(None) => call.has("fail_safe"),
        Ok(Some(group)) if group.members.is_empty() && call.has("fail_safe") => true,
        // The page does not say whether the own group of an account counts. So it keeps out, and
        // lets nobody in.
        Ok(Some(group)) if deny => member(call, &who, &Wanted::Found(group)).unwrap_or(true),
        Ok(Some(group)) => group.members.contains(&who.name),
        Err(error) => {
            call.log(ERROR, &format!("cannot look up the group: {}", bu_diag::file_error(&error)));
            deny
        }
    };
    if is_in != deny { Code::Success } else { Code::AuthErr }
}
