//! The commands that run before and after a renewal, and for each new certificate.
use crate::options::{Options, RENEWALS_ONLY};
use crate::{stop, talk::shown, talk::Talk, Failure};
use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What the hooks of a run have in common.
#[derive(Default)]
pub struct Hooks {
    /// The pre-hooks that ran. Each runs once.
    before: RefCell<Vec<String>>,
    /// The post-hooks to run at the end.
    after: RefCell<Vec<String>>,
    renewed: RefCell<Vec<String>>,
    failed: RefCell<Vec<String>>,
    /// The folder of the last certificate that the deploy-hooks ran for. The original leaves
    /// it in the environment of the post-hooks.
    live: RefCell<Option<String>>,
    /// The PATH in which the hooks were found, if it is not the one that this program has.
    path: Option<String>,
}

/// Where the programs of administrators are. The PATH of cron(8) often leaves them out.
const MORE: [&str; 3] = ["/usr/sbin", "/usr/local/bin", "/usr/local/sbin"];

pub const PRE: (&str, &str, &str) = ("pre_hook", "pre-hook", "pre");
pub const POST: (&str, &str, &str) = ("post_hook", "post-hook", "post");
pub const DEPLOY: (&str, &str, &str) = ("renew_hook", "deploy-hook", "deploy");
/// These two answer challenges, and no folder has them.
pub const AUTH: (&str, &str, &str) = ("manual_auth_hook", "manual-auth-hook", "");
pub const CLEANUP: (&str, &str, &str) = ("manual_cleanup_hook", "manual-cleanup-hook", "");

/// Look whether the programs of the hooks are there, and where.
pub fn validate(options: &Options) -> Result<Hooks, Failure> {
    let mut path = std::env::var("PATH").unwrap_or_default();
    let mut longer = false;
    for (key, name, _) in [PRE, POST, DEPLOY, AUTH, CLEANUP] {
        let Some(hook) = options.text(key) else {
            continue;
        };
        let name = match key {
            "renew_hook" if options.on(RENEWALS_ONLY) => "renew-hook",
            _ => name,
        };
        if !crate::conf::writable(hook) {
            return Err(Failure::Plain(format!(
                "The {name} has both kinds of three quotes in a row, which the settings of a \
                 certificate cannot hold"
            )));
        }
        if options.off("validate_hooks") {
            continue;
        }
        let Some(program) = hook.split_whitespace().next() else {
            continue;
        };
        let runs = |path: &Path| {
            let own = std::fs::metadata(path);
            own.is_ok_and(|own| own.is_file() && own.permissions().mode() & 0o111 != 0)
        };
        if program.contains('/') {
            if runs(Path::new(program)) {
                continue;
            }
            if Path::new(program).exists() {
                return Err(Failure::Plain(format!(
                    "{name} command {program} exists, but is not executable."
                )));
            }
        } else {
            let found = |path: &str| {
                let mut folders = path.split(':');
                folders.any(|folder| runs(&Path::new(folder).join(program)))
            };
            if found(&path) {
                continue;
            }
            for folder in MORE {
                if !path.split(':').any(|own| own == folder) {
                    path = format!("{path}:{folder}");
                    longer = true;
                }
            }
            if found(&path) {
                continue;
            }
        }
        return Err(Failure::Plain(format!(
            "Unable to find {name} command {program} in the PATH.\n(PATH is {path})\nSee also the \
             --disable-hook-validation option."
        )));
    }
    Ok(Hooks {
        path: longer.then_some(path),
        ..Hooks::default()
    })
}

/// The hooks in a folder, in the order of their names.
fn folder(options: &Options, config: &Path, kind: &str) -> Vec<PathBuf> {
    if options.off("directory_hooks") {
        return Vec::new();
    }
    let entries = std::fs::read_dir(config.join("renewal-hooks").join(kind));
    let entries = entries
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    let mut found: Vec<PathBuf> = entries
        .filter(|path| {
            let own = std::fs::metadata(path);
            let runs = own.is_ok_and(|own| own.is_file() && own.permissions().mode() & 0o111 != 0);
            runs && !shown(path).ends_with('~')
        })
        .collect();
    found.sort();
    found
}

impl Hooks {
    /// Run a hook in a shell, and show what it says. One that answers a challenge has the
    /// domain, and its output comes back.
    pub fn run(
        &self,
        talk: &Talk,
        (name, domain): (&str, Option<&str>),
        hook: &str,
        variables: &[(&str, &str)],
    ) -> String {
        talk.info(&format!("Running {name} command: {hook}"));
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(hook).stdin(Stdio::inherit());
        command.envs(variables.iter().copied());
        command.envs(self.path.iter().map(|path| ("PATH", path)));
        // A signal that ends the run reaches the hook too, and it ends as it likes.
        let title = match domain {
            Some(domain) => format!("Hook '--{name}' for {domain}"),
            None => format!("Hook '{name}'"),
        };
        let output = bu_sys::preserve_sigpipe(&mut command).output();
        let output = match output {
            Ok(output) => output,
            Err(error) => {
                let reason = bu_sys::errno::reason(&error);
                talk.error(&format!("{title} did not run: {reason}"));
                return String::new();
            }
        };
        let indented = |bytes: &[u8]| {
            let text = String::from_utf8_lossy(bytes);
            let lines: Vec<_> = text
                .trim_end()
                .lines()
                .map(|line| match line {
                    "" => String::new(),
                    line => format!(" {line}"),
                })
                .collect();
            lines.join("\n")
        };
        if !output.status.success() {
            let status = output.status.code().map_or_else(
                || output.status.to_string(),
                |code| format!("error code {code}"),
            );
            talk.warning(&format!("{title} reported {status}"));
        }
        let (out, err) = (indented(&output.stdout), indented(&output.stderr));
        if !out.is_empty() {
            talk.notice(&format!("{title} ran with output:\n{out}"));
        }
        if !err.is_empty() {
            talk.warning(&format!("{title} ran with error output:\n{err}"));
        }
        String::from_utf8_lossy(&output.stdout).trim().into()
    }

    /// Run what comes before the first certificate, and keep in mind what comes after.
    pub fn before(&self, talk: &Talk, options: &Options, config: &Path) -> Result<(), Failure> {
        let all = |(key, _, kind): (&str, &str, &str)| {
            let mut all: Vec<_> = folder(options, config, kind)
                .iter()
                .map(|path| shown(path))
                .collect();
            all.extend(options.text(key).map(String::from));
            all
        };
        for hook in all(POST) {
            let mut after = self.after.borrow_mut();
            if !after.contains(&hook) {
                after.push(hook);
            }
        }
        for hook in all(PRE) {
            if !self.before.borrow().contains(&hook) {
                self.run(talk, (PRE.1, None), &hook, &[]);
                self.before.borrow_mut().push(hook);
            }
            stop::check()?;
        }
        Ok(())
    }
    /// For the hooks at the end.
    pub fn count(&self, renewed: bool, names: &[String]) {
        let list = if renewed { &self.renewed } else { &self.failed };
        list.borrow_mut().extend_from_slice(names);
    }
    pub fn after(&self, talk: &Talk) {
        let (renewed, failed) = (
            self.renewed.borrow().join(" "),
            self.failed.borrow().join(" "),
        );
        for hook in self.after.borrow_mut().drain(..) {
            let live = self.live.borrow();
            let mut variables = vec![
                ("RENEWED_DOMAINS", &renewed[..]),
                ("FAILED_DOMAINS", &failed),
            ];
            variables.extend(live.as_ref().map(|live| ("RENEWED_LINEAGE", &live[..])));
            self.run(talk, (POST.1, None), &hook, &variables);
        }
    }
    /// Run what is there for a new certificate. A new lineage has only the command of its
    /// own --deploy-hook, as nothing was renewed.
    pub fn deploy(
        &self,
        talk: &Talk,
        options: &Options,
        config: &Path,
        (live, names, new): (&Path, &[String], bool),
    ) {
        let mut all = Vec::new();
        if !new {
            let own = folder(options, config, DEPLOY.2);
            all.extend(own.iter().map(|path| shown(path)));
        }
        if let Some(hook) = options
            .text(DEPLOY.0)
            .filter(|hook| !all.iter().any(|own| own == hook))
            .filter(|_| !new || !options.on(RENEWALS_ONLY))
        {
            all.push(hook.into());
        }
        let (live, names) = (shown(live), names.join(" "));
        for hook in all {
            let variables = [("RENEWED_LINEAGE", &live[..]), ("RENEWED_DOMAINS", &names)];
            *self.live.borrow_mut() = Some(live.clone());
            self.run(talk, (DEPLOY.1, None), &hook, &variables);
        }
    }
}
