//! The configuration as -T and -G print it: a line for each setting that the
//! server has, with what it does for the connection of -C.
use crate::{
    config::Settings,
    file::Connection,
    keys::{absolute, DEFAULT_HOST_KEYS},
    keywords::TABLE,
};
use std::os::unix::ffi::OsStrExt;

pub fn text(settings: &Settings, to: Option<&Connection>) -> Vec<u8> {
    let mut out = Vec::new();
    for keyword in TABLE {
        let name = keyword.name;
        let mut line = |values: &[&[u8]]| {
            out.extend_from_slice(name.as_bytes());
            for value in values {
                out.push(b' ');
                out.extend_from_slice(value);
            }
            out.push(b'\n');
        };
        let config = &settings.config;
        let usual = keyword.usual.as_bytes();
        match name {
            "port" => {
                for port in settings.ports() {
                    line(&[port.to_string().as_bytes()]);
                }
            }
            "listenaddress" => {
                for address in settings.listen() {
                    line(&[address.to_string().as_bytes()]);
                }
            }
            "hostkey" => match settings.key_files() {
                Some(files) => {
                    for file in files {
                        line(&[absolute(&file).as_os_str().as_bytes()]);
                    }
                }
                None => {
                    for file in DEFAULT_HOST_KEYS {
                        line(&[file.as_bytes()]);
                    }
                }
            },
            "allowusers" | "denyusers" | "allowgroups" | "denygroups" | "acceptenv"
            | "hostcertificate" => {
                for value in config.every(name, to).into_iter().flatten() {
                    line(&[value]);
                }
            }
            "setenv" => {
                for value in config.values(name, to).into_iter().flatten() {
                    line(&[value]);
                }
            }
            // The command is one value, and of several for a name the first counts.
            "subsystem" => {
                let mut known: Vec<&[u8]> = Vec::new();
                for values in config.every(name, to) {
                    if !known.contains(&&values[0][..]) {
                        known.push(&values[0]);
                        line(&[&values[0], &values[1]]);
                    }
                }
                if known.is_empty() {
                    line(&[usual]);
                }
            }
            // Where the line gets a warning, it still counts for the questions of a login.
            "usepam" => line(&[if config.asks_for_pam() { b"yes" } else { b"no" }]),
            _ if usual.is_empty() => {}
            "persourcepenalties" => match crate::penalty::settings(config) {
                Some(all) => {
                    let all = all.iter().map(|(name, value)| format!("{name}:{value}"));
                    line(&[all.collect::<Vec<_>>().join(" ").as_bytes()]);
                }
                None => line(&[b"no"]),
            },
            "rekeylimit" => {
                let (bytes, seconds) = config.renewal(to);
                line(&[format!("{bytes} {seconds}").as_bytes()]);
            }
            _ => match config.values(name, to) {
                Some(values) => line(&values.iter().map(Vec::as_slice).collect::<Vec<_>>()),
                None => line(&[usual]),
            },
        }
    }
    out
}
