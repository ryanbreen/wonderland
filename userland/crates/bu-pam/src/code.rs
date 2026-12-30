//! The answers of a module and of a whole stack, with the numbers, the names, and the
//! texts of pam(3), pam.conf(5), and pam_strerror(3).

macro_rules! codes {
    ($($name:ident $word:literal $text:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Code { $($name,)* }
        impl Code {
            pub const ALL: &'static [Code] = &[$(Code::$name,)*];
            const WORDS: &'static [&'static str] = &[$($word,)*];
            const TEXTS: &'static [&'static str] = &[$($text,)*];
        }
    };
}
codes! {
    Success "success" "Success",
    OpenErr "open_err" "Failed to load module",
    SymbolErr "symbol_err" "Symbol not found",
    ServiceErr "service_err" "Error in service module",
    SystemErr "system_err" "System error",
    BufErr "buf_err" "Memory buffer error",
    PermDenied "perm_denied" "Permission denied",
    AuthErr "auth_err" "Authentication failure",
    CredInsufficient "cred_insufficient" "Insufficient credentials to access authentication data",
    AuthinfoUnavail "authinfo_unavail" "Authentication service cannot retrieve authentication info",
    UserUnknown "user_unknown" "User not known to the underlying authentication module",
    MaxTries "maxtries" "Have exhausted maximum number of retries for service",
    NewAuthtokReqd "new_authtok_reqd" "Authentication token is no longer valid; new one required",
    AcctExpired "acct_expired" "User account has expired",
    SessionErr "session_err" "Cannot make/remove an entry for the specified session",
    CredUnavail "cred_unavail" "Authentication service cannot retrieve user credentials",
    CredExpired "cred_expired" "User credentials expired",
    CredErr "cred_err" "Failure setting user credentials",
    NoModuleData "no_module_data" "No module specific data is present",
    ConvErr "conv_err" "Conversation error",
    AuthtokErr "authtok_err" "Authentication token manipulation error",
    AuthtokRecoverErr "authtok_recover_err" "Authentication information cannot be recovered",
    AuthtokLockBusy "authtok_lock_busy" "Authentication token lock busy",
    AuthtokDisableAging "authtok_disable_aging" "Authentication token aging disabled",
    TryAgain "try_again" "Failed preliminary check by password service",
    Ignore "ignore" "The return value should be ignored by PAM dispatch",
    Abort "abort" "Critical error - immediate abort",
    AuthtokExpired "authtok_expired" "Authentication token expired",
    ModuleUnknown "module_unknown" "Module is unknown",
    BadItem "bad_item" "Bad item passed to pam_*_item()",
    ConvAgain "conv_again" "Conversation is waiting for event",
    Incomplete "incomplete" "Application needs to call libpam again",
}
impl Code {
    /// The code of a name in the brackets of a control.
    pub(crate) fn named(word: &[u8]) -> Option<Self> {
        let at = Self::WORDS.iter().position(|known| known.as_bytes() == word)?;
        Some(Self::ALL[at])
    }
    pub fn word(self) -> &'static str {
        Self::WORDS[self as usize]
    }
    pub fn text(self) -> &'static str {
        Self::TEXTS[self as usize]
    }
    pub fn is_success(self) -> bool {
        self == Code::Success
    }
}
