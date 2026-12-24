//! The configuration as -T and -G print it: a line for each setting that the
//! server has, with what it does for the connection of -C.
use crate::{
    config::Settings,
    file::Connection,
    keys::{absolute, DEFAULT_HOST_KEY},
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
                None => line(&[DEFAULT_HOST_KEY.as_bytes()]),
            },
            "allowusers" | "denyusers" | "allowgroups" | "denygroups" => {
                for value in config.every(name, to).into_iter().flatten() {
                    line(&[value]);
                }
            }
            "setenv" => {
                for value in config.values(name, to).into_iter().flatten() {
                    line(&[value]);
                }
            }
            // sftp is the only subsystem, and its command one value.
            "subsystem" => match config.values(name, to) {
                Some(values) => line(&[&values[0], &values[1]]),
                None => line(&[usual]),
            },
            _ if usual.is_empty() => {}
            // The server starts with no other limit.
            "rekeylimit" => line(&[usual]),
            _ => match config.values(name, to) {
                Some(values) => line(&values.iter().map(Vec::as_slice).collect::<Vec<_>>()),
                None => line(&[usual]),
            },
        }
    }
    out
}
