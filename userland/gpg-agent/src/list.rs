//! What KEYINFO says about the keys.
use crate::{
    ask::Client,
    cache::Kind,
    now,
    session::{data, status, Words},
    Agent, Result,
};
use bu_assuan::fault::{self, Fault, AGENT};
use bu_pgp::{
    say::hex,
    store::{Form, Listed},
};
use bu_ssh::key::Print;
use std::sync::PoisonError;

/// The keys that a program asks for, one line for each.
pub fn info(agent: &Agent, client: &mut Client, words: &Words<'_>) -> Result<()> {
    let print = match (words.has("ssh-fpr"), words.value("ssh-fpr")) {
        (false, _) => None,
        (true, "") => Some(agent.print()),
        (true, own) => {
            let own = Print::named(own.as_bytes());
            Some(own.ok_or(Fault::new(AGENT, fault::NO_HASH))?)
        }
    };
    let for_ssh = words.has("ssh-list");
    let entries = match for_ssh || words.has("with-ssh") {
        true => agent.entries(),
        false => Vec::new(),
    };
    // Each key of the card in the reader, with the name of its place.
    let in_card: Vec<(Vec<u8>, String)> = match agent.card_keys() {
        Some((serial, all)) => {
            let place = |slot| crate::card::shadow(&serial, slot).place;
            let all = all.into_iter();
            all.map(|own| (own.2, format!("{} {}", hex(&serial), place(own.0))))
                .collect()
        }
        None => Vec::new(),
    };
    let all = match (for_ssh, words.has("list")) {
        // It may ask about a key that it knows.
        _ if client.far && (for_ssh || words.has("list")) => Vec::new(),
        (true, _) => entries.iter().map(|own| own.grip.clone()).collect(),
        (_, true) => {
            let mut all = agent.store.grips();
            all.extend(in_card.iter().map(|own| own.0.clone()));
            all.sort_unstable();
            all.dedup();
            all
        }
        _ => vec![words.grip()?],
    };
    let is_one = !for_ssh && !words.has("list");
    let need = words.value("need-attr");
    for grip in all {
        let entry = entries.iter().find(|own| own.grip == grip);
        let place = in_card.iter().find(|own| own.0 == grip);
        let place = place.map(|own| &own.1[..]);
        let line = line(agent, client.far, (&grip, place), entry, print, need);
        let line = match line {
            None if is_one => return Err(Fault::new(AGENT, fault::NOT_FOUND)),
            None => continue,
            Some(own) => own,
        };
        match words.has("data") {
            true => data(client, format!("{line}\n").as_bytes())?,
            false => status(client, "KEYINFO", &line)?,
        }
    }
    Ok(())
}
fn line(
    agent: &Agent,
    far: bool,
    (grip, place): (&[u8], Option<&str>),
    entry: Option<&Listed>,
    print: Option<Print>,
    need: &str,
) -> Option<String> {
    let name = hex(grip);
    let found = agent.found(grip).ok();
    if found.is_none() && entry.is_none() && place.is_none() && !agent.store.path(grip).exists() {
        return None;
    }
    if !need.is_empty() {
        let own = found.as_ref().and_then(|own| own.1.attribute(need));
        let own = String::from_utf8_lossy(own.unwrap_or_default()).to_ascii_lowercase();
        let is_true =
            ["yes", "true"].contains(&&own[..]) || own.parse().is_ok_and(|own: i64| own != 0);
        if !is_true {
            return None;
        }
    }
    let mut shadow = String::from("- -");
    if let Some(Form::Card(own)) = found.as_ref().map(|own| &own.1.form) {
        shadow = format!("{} {}", hex(&own.serial), own.place);
    }
    if let Some(own) = place.filter(|_| found.is_none()) {
        shadow = own.into();
    }
    let (kind, guard) = match found.as_ref().map(|own| &own.1.form) {
        None if agent.store.path(grip).exists() => ("X", "-"),
        None if place.is_some() => ("T", "-"),
        None => ("-", "-"),
        Some(Form::Card(_)) => ("T", "-"),
        Some(Form::Open(_)) => ("D", "C"),
        Some(_) => ("D", "P"),
    };
    let mut cache = agent.cache.lock().unwrap_or_else(PoisonError::into_inner);
    let is_in = |own: &Kind| cache.has(*own, far, &name, now());
    let cached = match [Kind::Key, Kind::Ssh].iter().any(is_in) {
        true => "1",
        false => "-",
    };
    let print = print.and_then(|own| Some(own.text(&found.as_ref()?.0.ssh()?)));
    let print = print.as_deref().unwrap_or("-");
    let life = entry.and_then(|own| own.life);
    let life = life.map_or("-".into(), |own| own.to_string());
    let mut flags = String::new();
    if let Some(own) = entry {
        flags.extend(own.is_off.then_some('D'));
        flags.push('S');
        flags.extend(own.confirm.then_some('c'));
    }
    // It is in the reader now.
    flags.extend(place.map(|_| 'A'));
    let flags = if flags.is_empty() { "-" } else { &flags };
    Some(format!(
        "{name} {kind} {shadow} {cached} {guard} {print} {life} {flags}"
    ))
}
