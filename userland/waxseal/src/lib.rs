//! waxseal(1), which is compatible with Certbot: get certificates from an ACME server (RFC 8555), keep them where the
//! original does, and renew them in time. The files, the words, and the exit statuses
//! follow Certbot 4.0.0 as observed in the pinned capture image.
#![forbid(unsafe_code)]
mod accounts;
mod acme;
mod answer;
mod cert;
mod clock;
mod conf;
mod dns;
mod files;
mod help;
mod hooks;
mod keys;
mod lineage;
mod log;
mod manage;
mod manual;
mod obtain;
mod options;
mod renew;
mod stop;
mod talk;
mod web;

use options::{Options, Wrong};
use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::OnceLock;
use talk::Talk;

const NAME: &str = "waxseal";
/// The original, whose name a link to this program can have.
const ORIGINAL: &str = "certbot";
const COMPATIBLE: &str = "certbot 4.0.0";
/// The name that this program was called by. Scripts look for the original's at the start of a
/// message, and it is the command that whoever reads advice can type.
static CALLED: OnceLock<&str> = OnceLock::new();
fn called() -> &'static str {
    CALLED.get_or_init(|| NAME)
}
/// The name of the program inside of a message, where the original has "Certbot".
fn title() -> &'static str {
    match called() {
        ORIGINAL => "Certbot",
        name => name,
    }
}
const SERVER: &str = "https://acme-v02.api.letsencrypt.org/directory";
const TEST_SERVER: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";

/// Why a run ends without what it was for.
#[derive(Debug)]
pub enum Failure {
    /// What the server said.
    Server(Box<acme::Problem>),
    /// Something that no option is to blame for.
    Unexpected(String),
    Plain(String),
    /// A plain one that needs no log and no help.
    Clear(String),
    /// The user knows already.
    Told,
    /// A signal came.
    Stopped,
}
impl Failure {
    fn io(place: &str, error: &io::Error) -> Self {
        if stop::asked() {
            return Self::Stopped;
        }
        Self::Plain(format!("{place}: {}", bu_sys::errno::reason(error)))
    }
    /// The reason alone.
    fn text(&self) -> String {
        match self {
            Self::Server(problem) => problem.text(),
            Self::Unexpected(text) | Self::Plain(text) | Self::Clear(text) => text.clone(),
            Self::Told => format!("{NAME} gave up"),
            Self::Stopped => "Exiting due to user request.".into(),
        }
    }
}

/// What a run, or the renewal of one certificate in it, has to go by.
struct Run<'a> {
    /// With what the settings of the certificate add.
    options: &'a Options,
    /// Only what the user gave now.
    typed: &'a Options,
    talk: &'a Talk,
    folders: &'a files::Folders,
    hooks: &'a hooks::Hooks,
    server: String,
    /// The names with the folders that they got, once there were challenges.
    asked: RefCell<Vec<(String, String)>>,
    /// The file with credentials that the user named when asked.
    credentials: RefCell<Option<String>>,
}
impl<'a> Run<'a> {
    /// Which server to go to. A test does not go to the server of the certificate.
    fn server(options: &Options, typed: &Options) -> String {
        if let Some(server) = typed.text("server") {
            return server.into();
        }
        if options.on("staging") || options.on("dry_run") {
            return TEST_SERVER.into();
        }
        options.text("server").unwrap_or(SERVER).into()
    }
    fn connect(&self, verb: &str) -> Result<acme::Acme<'a>, Failure> {
        let own = self.options.text("user_agent").map(String::from);
        let agent = own.unwrap_or_else(|| self.agent(verb));
        let web = web::Web::new(self.talk, agent, !self.options.off("verify_ssl"))?;
        acme::Acme::new(self.talk, web, &self.server)
    }
    /// Who we are, with what the original tells an authority too.
    fn agent(&self, verb: &str) -> String {
        let options = self.options;
        let hooks = ["pre_hook", "post_hook", "renew_hook"]
            .iter()
            .any(|key| options.given(key));
        let flags = [
            (options.on("duplicate"), "dup"),
            (options.on("force_renewal"), "frn"),
            (options.on("allow_subset_of_names"), "asn"),
            (options.on("noninteractive") || options.on("quiet"), "n"),
            (hooks, "hook"),
        ];
        let flags: Vec<_> = flags
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, flag)| *flag)
            .collect();
        let comment = options
            .text("user_agent_comment")
            .map(|text| format!("; {text}"));
        format!(
            "{NAME}/{} (Wonderland; {}{}) Authenticator/{} ({verb}; flags: {})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            comment.unwrap_or_default(),
            options.text("authenticator").unwrap_or("None"),
            flags.join(" "),
        )
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let mut argv = argv;
    let own = argv.next().unwrap_or_default();
    if Path::new(&own).file_name() == Some(OsStr::new(ORIGINAL)) {
        let _ = CALLED.set(ORIGINAL);
    }
    let mut options = match options::read(argv) {
        Ok(options) => options,
        Err(Wrong::Usage(reason)) => {
            bu_sys::eprintln!("{}\n{}: error: {reason}", help::usage(), called());
            return ExitCode::from(2);
        }
        Err(Wrong::Plain(reason)) => {
            bu_sys::eprintln!("{reason}");
            return ExitCode::FAILURE;
        }
    };
    if options.on("help") {
        return match help::text(options.topic.as_deref()) {
            Some(text) => bu_sys::finish(called(), write!(bu_sys::stdout(), "{text}")),
            None => {
                let topic = options.topic.unwrap_or_default();
                bu_sys::eprintln!("{}: no help on {topic}. Try --help all.", called());
                ExitCode::from(2)
            }
        };
    }
    if options.on("version") {
        let version = env!("CARGO_PKG_VERSION");
        if called() == NAME {
            return bu_diag::Diagnostics(NAME).version(version, 0);
        }
        let line = format_args!(
            "{}: {NAME} (Wonderland) {version}, compatible with {COMPATIBLE}",
            called()
        );
        return bu_sys::finish(called(), writeln!(bu_sys::stdout(), "{line}"));
    }
    let absolute = |path: &mut String| {
        if let Ok(own) = std::path::absolute(&*path) {
            *path = talk::shown(&own);
        }
    };
    options.webroots.iter_mut().for_each(absolute);
    options
        .folders
        .iter_mut()
        .for_each(|(_, path)| absolute(path));

    let talk = Talk::new(&options);
    if let Err(error) = stop::watch() {
        talk.error(&format!("signals: {}", bu_sys::errno::reason(&error)));
        return ExitCode::FAILURE;
    }
    let done = start(&options, &talk);
    if let Err(failure) = &done {
        let text = match failure {
            Failure::Told => None,
            Failure::Server(_) | Failure::Unexpected(_) => {
                Some(format!("An unexpected error occurred:\n{}", failure.text()))
            }
            _ => Some(failure.text()),
        };
        if let Some(text) = text {
            talk.error(&text);
        }
        if !matches!(failure, Failure::Stopped | Failure::Clear(_)) {
            let log = talk.log_path().map(|path| {
                format!(
                    " See the logfile {} or re-run {} with -v for more details.",
                    talk::shown(&path),
                    title()
                )
            });
            talk.hint(&format!(
                "Ask for help or search for solutions at https://community.letsencrypt.org.{}",
                log.unwrap_or_default()
            ));
        }
    }
    let lost = talk.end();
    match (done, lost) {
        (Err(_), _) => ExitCode::FAILURE,
        (Ok(()), Some(error)) => bu_sys::finish(called(), Err(error)),
        (Ok(()), None) => ExitCode::SUCCESS,
    }
}

fn start(options: &Options, talk: &Talk) -> Result<(), Failure> {
    let verb = options.verb.as_str();
    // These have nothing to do without a plug-in for a web server.
    let hopeless = match verb {
        "run" | "install" => Some(format!(
            "{} doesn't know how to automatically configure the web server on this system. \
             However, it can still get a certificate for you. Please run \"{} certonly\" to do \
             so. You'll need to manually configure your web server to use the resulting \
             certificate.",
            title(),
            called()
        )),
        "enhance" => Some(format!(
            "{} has no plug-in for a web server that it could enhance.",
            title()
        )),
        "rollback" => Some(format!(
            "{} has no plug-in for a web server, so there is no change of its settings to take \
             back.",
            title()
        )),
        _ => None,
    };
    if let Some(reason) = hopeless {
        return Err(Failure::Plain(reason));
    }
    let hooks = match verb {
        "certonly" | "renew" | "reconfigure" => hooks::validate(options)?,
        _ => hooks::Hooks::default(),
    };
    let folders = files::Folders::new(options).map_err(|error| Failure::io("folder", &error))?;
    folders.make(options.on("strict_permissions"))?;
    // The log belongs to the run that has the lock.
    let locks = files::lock(&folders)?;
    let keep = options.number("max_log_backups").unwrap_or(1000);
    let log = log::Log::begin(&folders.logs, keep.try_into().unwrap_or(u32::MAX));
    talk.begin(log.map_err(|error| Failure::io(&talk::shown(&folders.logs), &error))?);
    talk.debug(&format!(
        "{NAME} {} (Wonderland): {verb}",
        env!("CARGO_PKG_VERSION")
    ));
    for kind in ["pre", "deploy", "post"] {
        let path = folders.config.join("renewal-hooks").join(kind);
        // Someone may look at certificates who cannot make this.
        let _ = files::make(&path, 0o755);
    }
    let run = Run {
        options,
        typed: options,
        talk,
        folders: &folders,
        hooks: &hooks,
        server: Run::server(options, options),
        asked: RefCell::default(),
        credentials: RefCell::default(),
    };
    let done = match verb {
        "certonly" => obtain::certonly(&run),
        "renew" => renew::renew(&run),
        "reconfigure" => renew::reconfigure(&run),
        "certificates" => manage::certificates(&run),
        "delete" => manage::delete(&run),
        "revoke" => manage::revoke(&run),
        "plugins" => manage::plugins(&run),
        "register" => accounts::make(&run),
        "update_account" => accounts::update(&run),
        "show_account" => accounts::show(&run),
        _ => accounts::end(&run),
    };
    // Whatever happened, what the pre-hooks stopped has to start again.
    hooks.after(talk);
    drop(locks);
    done
}
