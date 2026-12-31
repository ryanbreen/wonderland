//! ssh(1), the SSH client.
#![forbid(unsafe_code)]

mod ahead;
mod canonical;
mod channel;
mod client;
mod config;
mod dns;
mod escape;
mod forward;
mod helper;
mod keywords;
mod login;
mod mux;
mod options;
mod place;
mod reach;
mod share;
mod show;
mod terminal;
#[cfg(test)]
mod tests;
mod ticket;
mod tokens;
mod trust;
mod veil;
mod x11;

use bu_ssh::{
    ask, log,
    tunnel::{Layer, Tunnel},
    Error, Greeted, Offer,
};
use client::Client;
use options::{Exit, Plan, Request};
use reach::{Peer, Reached};
use share::{Joined, Road};
use std::{
    ffi::OsString,
    io::{ErrorKind, Write},
    process::ExitCode,
};
use ticket::Tickets;
use trust::Book;

/// What `Match version` looks at, and -v shows.
const VERSION: &str = concat!("Wonderland_", env!("CARGO_PKG_VERSION"));

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    match run(argv.skip(1)) {
        Ok(status) | Err(Exit(status)) => ExitCode::from(status),
    }
}
fn run(argv: impl Iterator<Item = OsString>) -> Result<u8, Exit> {
    match options::read(argv)? {
        Request::Help => Ok(print(HELP.as_bytes())),
        Request::Version { usual } => {
            let line = bu_diag::version_line("ssh", env!("CARGO_PKG_VERSION"));
            if usual {
                return Ok(print(format!("{line}\n").as_bytes()));
            }
            log::plain(&line);
            Ok(0)
        }
        Request::Names(query) => match show::names(&query) {
            Some(names) => {
                let lines = names.iter().map(|name| format!("{name}\n"));
                Ok(print(lines.collect::<String>().as_bytes()))
            }
            None => {
                let query = bu_ssh::config::shown(&query);
                log::say(&format!("Unsupported query \"{query}\""));
                Err(Exit(255))
            }
        },
        Request::Show(plan) => Ok(print(&show::settings(&plan))),
        Request::Run(plan) => {
            if let Some(why) = plan.refused() {
                log::say(&why);
                return Err(Exit(255));
            }
            connect(&plan)
        }
    }
}
/// Reach the host, make sure that it is the right one, log in, and do what is wanted there.
fn connect(plan: &Plan) -> Result<u8, Exit> {
    let settings = &plan.settings;
    if let Some(order) = &plan.order {
        return share::order(plan, order);
    }
    let joined = share::join(plan)?;
    if !matches!(joined, Joined::Alone) && Layer::named(settings.word("tunnel")).is_some() {
        log::info(
            "A session on a shared connection makes no tunnel: only the master can have one.",
        );
    }
    match joined {
        Joined::Alone => {}
        Joined::Road(pipe) => {
            if let Some(status) = Client::shared(plan, pipe) {
                return Ok(status);
            }
        }
        Joined::Other(master) => {
            if let Some(status) = master.session(plan) {
                return Ok(status);
            }
        }
    }
    let mut book = Book::read(plan);
    let Reached { line, mut from } = reach::connect(plan)?;
    let mut offer = Offer::default();
    // An empty list means none, and not each kind.
    offer.hosts.clear();
    offer.signatures = settings.list("hostkeyalgorithms");
    // The key that is known comes first, unless the user has an order.
    let usual = keywords::usual_list(&bu_ssh::algorithms::Family::KEY);
    if settings.word("hostkeyalgorithms") == usual {
        offer.signatures = book.order(plan, offer.signatures)?;
    }
    offer.exchanges = settings.list("kexalgorithms");
    let tickets = Tickets::of(plan, &from);
    if settings.yes("gssapikeyexchange") {
        let names = bu_ssh::ticket::exchanges(settings.word("gssapikexalgorithms"));
        offer.ticketed = names.unwrap_or_default();
        let tickets = tickets.clone();
        offer.begin = Some(Box::new(move || tickets.exchange()));
    }
    offer.ciphers = settings.list("ciphers");
    offer.macs = settings.list("macs");
    offer.packed = settings.yes("compression");
    offer.addendum = settings.word("versionaddendum").to_vec();
    let limits = settings.text("rekeylimit").into_owned();
    let size = limits.split(' ').next().and_then(|size| size.parse().ok());
    if let Some(size) = size.filter(|size| *size > 0) {
        offer.limit = size;
    }
    let greeted = Greeted::open(line, offer).map_err(|error| foreign(&from, &error))?;
    log::debug(&format!(
        "Authenticating to {}:{} as '{}'",
        settings.text("hostname"),
        settings.text("port"),
        settings.text("user")
    ));
    let lost = |error: Error| login::lost(&from, &error);
    let unproven = greeted.agree().map_err(lost)?;

    // From here on the user can have questions to answer, which takes as long as it takes.
    unproven.stream().be_patient(None);
    let follows = unproven.vouched() && settings.yes("gssapirenewalforcesrekey");
    let trusted = match unproven.vouched() {
        // The ticket says which host it is, whatever key it has.
        true => trust::SURE,
        false => trust::check(plan, &mut book, &from, unproven.key())?,
    };
    let line = login::enter(plan, unproven.accept(), &from, trusted.sure, &tickets)?;
    reach::mark(plan, line.stream(), from.address);
    let tunnel = tunnel(plan, trusted.sure)?;
    if settings.yes("permitlocalcommand") {
        if let Some(command) = settings.some("localcommand") {
            let mut all = config::tokens(settings, &plan.facts);
            all.set(b'T', tunnel.as_ref().map_or("NONE", |tunnel| &tunnel.name));
            let command = all.expand(command, false).map_err(|why| {
                log::error(&format!("LocalCommand: {why}"));
                Exit(255)
            })?;
            if let Err(error) = config::shell(&command).status() {
                let why = bu_diag::file_error(&error);
                log::error(&format!("LocalCommand: {why}"));
            }
        }
    }
    let mut client = Client::new(plan, book, trusted, &mut from, Road::Own(line));
    client.tunnel = tunnel;
    client.tickets = follows.then(|| ticket::Watch::new(tickets));
    client.run().ok_or(Exit(255))
}
/// The device for a tunnel, if the settings want one and the host is the right one.
fn tunnel(plan: &Plan, sure: bool) -> Result<Option<Tunnel>, Exit> {
    let settings = &plan.settings;
    let Some(layer) = Layer::named(settings.word("tunnel")).filter(|_| sure) else {
        return Ok(None);
    };
    let (own, _) = keywords::devices(settings.word("tunneldevice"));
    match Tunnel::open(layer, own) {
        Ok(tunnel) => {
            log::debug(&format!("Tunnel at the interface {}", tunnel.name));
            Ok(Some(tunnel))
        }
        Err(error) => {
            let why = bu_diag::file_error(&error);
            log::error(&format!("Tunnel device open failed: {why}"));
            log::error("Could not request tunnel forwarding.");
            match settings.yes("exitonforwardfailure") {
                true => Err(Exit(255)),
                false => Ok(None),
            }
        }
    }
}
/// Why there is not even the greeting of a server.
fn foreign(from: &Peer, error: &Error) -> Exit {
    let name = from.name();
    match error {
        Error::Io(error) if error.kind() == ErrorKind::TimedOut => {
            log::error("Connection timed out during banner exchange");
            log::error(&format!("Connection to {name} timed out"));
        }
        Error::Name(theirs) => {
            log::error(&format!(
                "Bad remote protocol version identification: '{theirs}'"
            ));
            log::error(&format!(
                "banner exchange: Connection to {name}: invalid format"
            ));
        }
        Error::Foreign | Error::Version(_) => {
            if let Error::Version(theirs) = error {
                log::error(&format!("Protocol major versions differ: 2 vs. {theirs}"));
            }
            log::error(&format!(
                "banner exchange: Connection to {name}: could not read protocol version"
            ));
        }
        error => {
            if let (Error::Io(error), Some(_)) = (error, from.address) {
                let why = bu_diag::file_error(error);
                log::error(&format!("kex_exchange_identification: read: {why}"));
            }
            return login::lost(from, error);
        }
    }
    Exit(255)
}
/// Write to standard output, and give the status.
fn print(text: &[u8]) -> u8 {
    match std::io::stdout().write_all(text) {
        Ok(()) => 0,
        Err(error) => {
            let why = bu_diag::file_error(&error);
            log::say(&format!("ssh: standard output: {why}"));
            255
        }
    }
}
const HELP: &str = include_str!("help.txt");
