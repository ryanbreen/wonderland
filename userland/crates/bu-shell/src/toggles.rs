//! The options of `shopt`, which bash(1) lists under that built-in.
use crate::{
    ast::Bytes,
    builtins::{letters, write_first, write_out},
    options,
    shell::{Flow, Opt, Shell},
};

/// The settings that change what the shell does.
#[derive(Clone, Copy, PartialEq)]
pub enum Toggle {
    AsciiRanges,
    AutoCd,
    CdableVars,
    CdSpell,
    /// The shell always checks the files that it remembers.
    CheckHash,
    CheckJobs,
    CheckWinSize,
    CmdHist,
    Comments,
    CompleteFullQuote,
    DirExpand,
    DirSpell,
    DotGlob,
    ExecFail,
    /// A subscript in an argument of `unset` and the like is as it stands.
    ExpandOnce,
    ExpandAliases,
    ExtDebug,
    ExtGlob,
    ExtQuote,
    FailGlob,
    ForceIgnore,
    GlobSkipDots,
    GlobStar,
    GnuErrors,
    HistAppend,
    HistReedit,
    HistVerify,
    HostComplete,
    HupOnExit,
    InheritErrExit,
    LastPipe,
    LitHist,
    LocalInherit,
    LocalUnset,
    /// The shell itself sets it, and nothing can change it.
    LoginShell,
    MailWarn,
    NoCaseGlob,
    NoCaseMatch,
    NoEmptyCommands,
    NoExpandTranslation,
    NullGlob,
    PatSub,
    ProgComp,
    ProgCompAlias,
    PromptVars,
    /// Like `LoginShell`, for a restricted shell.
    Restricted,
    ShiftVerbose,
    SourcePath,
    VarRedirClose,
    XpgEcho,
}
const COUNT: usize = Toggle::XpgEcho as usize + 1;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Works(Toggle),
    /// It has an effect, but only the shell itself sets it.
    Told(Toggle),
    /// It asks for what bash did at this level, and one alone can be on.
    Level(u8),
}
use Kind::{Level, Told, Works};

/// The compatibility level of this version.
pub const LEVEL: u8 = 52;

const TOGGLES: [(&str, bool, Kind); 57] = [
    ("autocd", false, Works(Toggle::AutoCd)),
    ("assoc_expand_once", false, Works(Toggle::ExpandOnce)),
    ("cdable_vars", false, Works(Toggle::CdableVars)),
    ("cdspell", false, Works(Toggle::CdSpell)),
    ("checkhash", false, Works(Toggle::CheckHash)),
    ("checkjobs", false, Works(Toggle::CheckJobs)),
    ("checkwinsize", true, Works(Toggle::CheckWinSize)),
    ("cmdhist", true, Works(Toggle::CmdHist)),
    ("compat31", false, Level(31)),
    ("compat32", false, Level(32)),
    ("compat40", false, Level(40)),
    ("compat41", false, Level(41)),
    ("compat42", false, Level(42)),
    ("compat43", false, Level(43)),
    ("compat44", false, Level(44)),
    ("complete_fullquote", true, Works(Toggle::CompleteFullQuote)),
    ("direxpand", false, Works(Toggle::DirExpand)),
    ("dirspell", false, Works(Toggle::DirSpell)),
    ("dotglob", false, Works(Toggle::DotGlob)),
    ("execfail", false, Works(Toggle::ExecFail)),
    ("expand_aliases", false, Works(Toggle::ExpandAliases)),
    ("extdebug", false, Works(Toggle::ExtDebug)),
    ("extglob", false, Works(Toggle::ExtGlob)),
    ("extquote", true, Works(Toggle::ExtQuote)),
    ("failglob", false, Works(Toggle::FailGlob)),
    ("force_fignore", true, Works(Toggle::ForceIgnore)),
    ("globasciiranges", true, Works(Toggle::AsciiRanges)),
    ("globskipdots", true, Works(Toggle::GlobSkipDots)),
    ("globstar", false, Works(Toggle::GlobStar)),
    ("gnu_errfmt", false, Works(Toggle::GnuErrors)),
    ("histappend", false, Works(Toggle::HistAppend)),
    ("histreedit", false, Works(Toggle::HistReedit)),
    ("histverify", false, Works(Toggle::HistVerify)),
    ("hostcomplete", true, Works(Toggle::HostComplete)),
    ("huponexit", false, Works(Toggle::HupOnExit)),
    ("inherit_errexit", false, Works(Toggle::InheritErrExit)),
    ("interactive_comments", true, Works(Toggle::Comments)),
    ("lastpipe", false, Works(Toggle::LastPipe)),
    ("lithist", false, Works(Toggle::LitHist)),
    ("localvar_inherit", false, Works(Toggle::LocalInherit)),
    ("localvar_unset", false, Works(Toggle::LocalUnset)),
    ("login_shell", false, Told(Toggle::LoginShell)),
    ("mailwarn", false, Works(Toggle::MailWarn)),
    (
        "no_empty_cmd_completion",
        false,
        Works(Toggle::NoEmptyCommands),
    ),
    ("nocaseglob", false, Works(Toggle::NoCaseGlob)),
    ("nocasematch", false, Works(Toggle::NoCaseMatch)),
    (
        "noexpand_translation",
        false,
        Works(Toggle::NoExpandTranslation),
    ),
    ("nullglob", false, Works(Toggle::NullGlob)),
    ("patsub_replacement", true, Works(Toggle::PatSub)),
    ("progcomp", true, Works(Toggle::ProgComp)),
    ("progcomp_alias", false, Works(Toggle::ProgCompAlias)),
    ("promptvars", true, Works(Toggle::PromptVars)),
    ("restricted_shell", false, Told(Toggle::Restricted)),
    ("shift_verbose", false, Works(Toggle::ShiftVerbose)),
    ("sourcepath", true, Works(Toggle::SourcePath)),
    ("varredir_close", false, Works(Toggle::VarRedirClose)),
    ("xpg_echo", false, Works(Toggle::XpgEcho)),
];

#[derive(Clone, Debug)]
pub struct Toggles {
    /// Every setting, in the order of the table.
    all: [bool; TOGGLES.len()],
    works: [bool; COUNT],
}

impl Default for Toggles {
    fn default() -> Self {
        let mut own = Self {
            all: [false; TOGGLES.len()],
            works: [false; COUNT],
        };
        for (index, (_, on, _)) in TOGGLES.iter().enumerate() {
            own.change(index, *on);
        }
        own
    }
}

impl Toggles {
    pub fn is(&self, toggle: Toggle) -> bool {
        self.works[toggle as usize]
    }

    fn change(&mut self, index: usize, on: bool) {
        self.all[index] = on;
        if let Works(toggle) | Told(toggle) = TOGGLES[index].2 {
            self.works[toggle as usize] = on;
        }
    }

    pub fn set(&mut self, toggle: Toggle, on: bool) {
        let own = |kind: Kind| kind == Works(toggle) || kind == Told(toggle);
        let place = TOGGLES.iter().position(|(.., kind)| own(*kind));
        place.into_iter().for_each(|index| self.change(index, on));
    }

    /// Follow the compatibility level.
    pub fn set_level(&mut self, level: u8) {
        for (index, (.., kind)) in TOGGLES.iter().enumerate() {
            if let Level(own) = kind {
                self.all[index] = *own == level;
            }
        }
    }

    fn list(&self) -> impl Iterator<Item = (&'static str, bool)> + '_ {
        TOGGLES.iter().map(|(name, ..)| *name).zip(self.all)
    }

    /// The names of the settings that are on, for `BASHOPTS`.
    pub fn names(&self) -> Bytes {
        let on = self.list().filter(|(_, on)| *on);
        let on: Vec<_> = on.map(|(name, _)| name).collect();
        on.join(":").into()
    }
}

/// The names of all settings.
pub fn all_names() -> impl Iterator<Item = &'static str> {
    TOGGLES.iter().map(|(name, ..)| *name)
}

/// Change a setting by its name. An error is a message without the name of
/// the command.
pub fn set_named(shell: &mut Shell, name: &[u8], on: bool) -> Result<(), Bytes> {
    let place = TOGGLES.iter().position(|(own, ..)| own.as_bytes() == name);
    let Some(index) = place else {
        return Err([name, b": invalid shell option name"].concat());
    };
    match TOGGLES[index].2 {
        Works(_) => {}
        // Nothing can change it, and to ask for that is no error.
        Told(_) => return Ok(()),
        Level(level) => {
            if on {
                shell.set_level(level);
            } else if shell.level == level {
                shell.set_level(LEVEL);
            }
            // The message about a read-only variable is all that is wrong then.
            let text = shell.level.to_string().into();
            let _ = shell.try_assign(b"BASH_COMPAT", text);
            return Ok(());
        }
    }
    shell.toggles.change(index, on);
    if TOGGLES[index].2 == Works(Toggle::ExtDebug) {
        shell.set_option(Opt::ErrTrace as usize, on);
        shell.set_option(Opt::FuncTrace as usize, on);
        if on {
            // The stack of calls begins with the script.
            let _ = shell.argument_stack();
        }
    }
    if TOGGLES[index].2 == Works(Toggle::Comments) {
        // It is an option of `set` as well.
        shell.set_option(Opt::Comments as usize, on);
    }
    if TOGGLES[index].2 == Works(Toggle::HostComplete) {
        // The sign before a host is a word of its own only with this.
        if let Some(mut breaks) = shell.value(b"COMP_WORDBREAKS") {
            if !on {
                breaks.retain(|&b| b != b'@');
            } else if !breaks.contains(&b'@') {
                breaks.insert(0, b'@');
            }
            let _ = shell.assign(b"COMP_WORDBREAKS", breaks);
        }
    }
    Ok(())
}

/// One line of the table, or the command that restores the setting.
fn line(name: &str, on: bool, command: bool) -> String {
    if command {
        format!("shopt -{} {name}\n", if on { 's' } else { 'u' })
    } else {
        format!("{name:<15}\t{}\n", if on { "on" } else { "off" })
    }
}

pub fn shopt(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const SYNOPSIS: &str = "[-pqsu] [-o] [optname ...]";
    let (letters, names) = match letters(shell, args, b"opqsu", SYNOPSIS) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let has = |letter| letters.contains(&letter);
    let (set, unset) = (has(b's'), has(b'u'));
    if set && unset {
        shell.error(b"shopt: cannot set and unset shell options simultaneously");
        return Ok(1);
    }
    if has(b'o') {
        let how = options::Shown {
            set,
            unset,
            print: has(b'p'),
            quiet: has(b'q'),
        };
        return options::shopt(shell, names, &how);
    }
    let mut text = Vec::new();
    let mut status = 0;
    if names.is_empty() {
        for (name, on) in shell.toggles.list() {
            if !(set && !on || unset && on) {
                text.extend(line(name, on, has(b'p')).as_bytes());
            }
        }
    }
    for name in names {
        if set || unset {
            if let Err(message) = set_named(shell, name, set) {
                shell.error(&[b"shopt: ", &message[..]].concat());
                status = 1;
            }
            continue;
        }
        let known = shell
            .toggles
            .list()
            .find(|(own, _)| own.as_bytes() == *name);
        let Some((name, on)) = known else {
            if !has(b'q') {
                write_first(shell, b"shopt", &mut text)?;
            }
            shell.error_about(
                &[b"shopt: ", &name[..]].concat(),
                "invalid shell option name",
            );
            status = 1;
            continue;
        };
        text.extend(line(name, on, has(b'p')).as_bytes());
        status |= i32::from(!on);
    }
    if has(b'q') {
        return Ok(status);
    }
    Ok(write_out(shell, b"shopt", &text)?.max(status))
}

/// List the settings, for `-O` without a name.
pub fn list(shell: &Shell, table: bool) -> Flow<i32> {
    let settings = shell.toggles.list();
    let text: String = settings.map(|(name, on)| line(name, on, !table)).collect();
    write_out(shell, b"shopt", text.as_bytes())
}
