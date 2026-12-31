//! VerifyHostKeyDNS: whether the zone of a host has the fingerprint of its key (RFC 4255).
use crate::{
    log::{self, Level},
    options::Plan,
};
use bu_dns::{Client, Record};
use bu_ssh::{config::shown, sshfp};
use std::{io, time::Duration};

/// The number of the records that hold fingerprints.
const SSHFP: u16 = 44;

/// What DNS says about a key.
#[derive(Clone, Copy, PartialEq)]
pub enum Said {
    Nothing,
    /// It has the key. `sure` is whether the answer is proven to be from the owner of the zone.
    Same {
        sure: bool,
    },
    Other,
}

/// Ask about the key that a host has shown.
pub fn ask(plan: &Plan, key: &[u8]) -> Said {
    let name = plan.settings.word("hostname");
    if bu_inet::numeric(name, 0).is_some() {
        log::debug("No fingerprints of an address are in DNS");
        return Said::Nothing;
    }
    let (records, sure) = match look(name) {
        Ok(found) => found,
        Err(why) => {
            log::at(Level::Verbose, &format!("DNS lookup error: {why}"));
            return Said::Nothing;
        }
    };
    log::debug(&format!(
        "found {} {} fingerprints in DNS",
        records.len(),
        if sure { "secure" } else { "insecure" }
    ));
    let said = compare(&records, key, sure);
    log::debug(match said {
        Said::Same { .. } => "matching host key fingerprint found in DNS",
        Said::Other => "mismatching host key fingerprint found in DNS",
        Said::Nothing => "no host key fingerprint found in DNS",
    });
    said
}
/// Whether the records are those of this key. All that are about its kind have to be.
fn compare(records: &[Record], key: &[u8], sure: bool) -> Said {
    let (mut fine, mut other, mut strange) = (false, false, false);
    for record in records {
        // The numbers of the kind and of the hash, and then the hash, which can have spaces.
        let text = String::from_utf8_lossy(&record.data);
        let mut words = text.split_ascii_whitespace();
        let mut number = || words.next().and_then(|word| word.parse::<u8>().ok());
        let (Some(kind), Some(hash)) = (number(), number()) else {
            continue;
        };
        let theirs: String = words.collect();
        let own = sshfp::record(key, hash).filter(|(own, _)| *own == kind);
        let Some((_, sum)) = own else {
            other = true;
            continue;
        };
        if !sshfp::HASHES.contains(&hash) {
            strange = true;
            continue;
        }
        let same = theirs.eq_ignore_ascii_case(&sshfp::hex(&sum));
        let what = if same { "matched" } else { "failed" };
        log::debug(&format!(
            "verify_host_key_dns: {what} SSHFP type {kind} fptype {hash}"
        ));
        if !same {
            return Said::Other;
        }
        fine = true;
    }
    match (fine, other) {
        // One whose hash is not known here can be about another key.
        _ if strange => Said::Nothing,
        (true, _) => Said::Same { sure },
        (false, true) => Said::Other,
        (false, false) => Said::Nothing,
    }
}
/// The records of a name, and whether they are proven. Only a server that the user calls
/// trustworthy, on a way to it that nobody else is on, can say that they are.
fn look(name: &[u8]) -> Result<(Vec<Record>, bool), &'static str> {
    const FAILED: &str = "general failure";
    let own = bu_inet::Resolver::load(53);
    let mut servers = own.servers.clone();
    if servers.is_empty() {
        servers.push(([127, 0, 0, 1], 53).into());
    }
    let mut client = Client {
        server: servers[0],
        timeout: Duration::from_secs(own.timeout.unwrap_or(5).clamp(1, 30)),
        tcp: false,
        edns: true,
        signed: true,
    };
    let attempts = own.attempts.unwrap_or(2).clamp(1, 5);
    let answer = client.ask_servers(attempts, &servers, name, SSHFP, true);
    let answer = answer.map_err(|error: io::Error| {
        log::debug(&format!(
            "SSHFP records of {}: {}",
            shown(name),
            bu_diag::file_error(&error)
        ));
        FAILED
    })?;
    match answer.flags & 15 {
        0 => {}
        3 => return Err("name does not exist"),
        _ => return Err(FAILED),
    }
    let mut records = answer.records;
    records.retain(|record| record.section == 0 && record.ty == SSHFP);
    if records.is_empty() {
        return Err("data does not exist");
    }
    // The flag AD.
    Ok((records, answer.flags & 0x20 != 0 && own.has("trust-ad")))
}

#[test]
fn each_record_about_the_kind_of_a_key_has_to_be_its_own() {
    let key = b"AAAAC3NzaC1lZDI1NTE5AAAAIGfGFUo+8y9c0Sy+Ay5NrB9JhVHUaUYowT4mcI5K4wEs";
    let key = bu_ssh::key::line(&[&b"ssh-ed25519 "[..], key].concat()).unwrap();
    let right = |hash| sshfp::hex(&sshfp::record(&key, hash).unwrap().1).to_uppercase();
    let (one, two) = (format!("4 1 {}", right(1)), format!("4 2 {}", right(2)));
    // The text of a record can have a space in the hash.
    let apart = format!("{} {}", &two[..20], &two[20..]);
    let same = Said::Same { sure: true };
    for (lines, want) in [
        (vec![&one[..], &two], same),
        (vec![&apart], same),
        (vec!["1 2 00", &two], same),
        (vec![&one, "4 2 00"], Said::Other),
        (vec!["1 2 00"], Said::Other),
        (vec![&two, "4 9 00"], Said::Nothing),
        (vec!["4 2"], Said::Other),
        (vec![], Said::Nothing),
    ] {
        let records = lines.iter().map(|line| Record {
            name: Vec::new(),
            ty: SSHFP,
            ttl: 0,
            data: line.as_bytes().to_vec(),
            raw: Vec::new(),
            section: 0,
        });
        let records: Vec<_> = records.collect();
        assert!(compare(&records, &key, true) == want, "{lines:?}");
    }
}
