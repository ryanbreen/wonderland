//! The settings of the links that fewer hosts have: xfrm, hsr, and netkit.
//! Attribute numbers are those of the kernel's published if_link.h.
use crate::args::*;
use crate::encap::missing;
use crate::kinds::{self, put, unknown_word, Data};
use crate::link::hexadecimal;
use crate::out::{Fields, Json, Row};
use crate::Ip;
use bu_netcfg::kernel::Attrs;
use bu_netcfg::Result;

/// The index of a link that a setting names, with the status of a bad setting.
fn device(ip: &mut Ip, word: &[u8]) -> Result<Vec<u8>> {
    let index = ip.index(word);
    let index = index.map_err(|_| say(&[b"Cannot find device \"", word, b"\""], 255))?;
    Ok(index.to_ne_bytes().into())
}

/// IFLA_XFRM_*: the device below, the number that policies name, and that
/// each packet brings its own.
const BELOW: u16 = 1;
const NUMBER: u16 = 2;
const EXTERNAL: u16 = 3;
pub fn xfrm(ip: &mut Ip, words: &mut Words) -> Result<Data> {
    let mut data: Data = vec![];
    while let Some(key) = words.next() {
        match key {
            b"dev" => data.push((BELOW, device(ip, words.value()?)?)),
            b"if_id" => {
                let word = words.value()?;
                let n = number(word).filter(|&n| n != 0);
                let n = n.ok_or_else(|| wrong(word, "if_id value is invalid"))?;
                data.push((NUMBER, n.to_ne_bytes().into()))
            }
            b"external" => data.push((EXTERNAL, vec![])),
            _ => return Err(unknown_word(b"xfrm", "option", key)),
        }
    }
    let has = |attr| data.iter().any(|d| d.0 == attr);
    if has(EXTERNAL) && data.iter().any(|d| d.0 != EXTERNAL) {
        let text = b"xfrm: external goes with neither if_id nor dev";
        return Err(say(&[text], 1));
    }
    if !has(EXTERNAL) && !has(NUMBER) {
        return Err(missing("if_id"));
    }
    Ok(data)
}
pub fn xfrm_shown(row: &mut Row, a: &Attrs) -> Fields {
    let mut json = vec![];
    if a.get(EXTERNAL).is_some() {
        put(row, &mut json, "external", "external", true)
    } else if let Some(n) = a.u32(NUMBER) {
        let text = format!("{n:#x}");
        put(row, &mut json, "if_id", &format!("if_id {text}"), text)
    }
    json
}

/// IFLA_HSR_*, for the links that hold a port or a number of 8 bits.
const PORTS: [(&str, u16); 3] = [("slave1", 1), ("slave2", 2), ("interlink", 8)];
const BYTES: [(&str, u16, &str); 3] = [
    ("supervision", 3, "ADDR-BYTE is invalid"),
    ("version", 6, "version is invalid"),
    ("proto", 7, "protocol is invalid"),
];
pub fn hsr(ip: &mut Ip, words: &mut Words) -> Result<Data> {
    let mut data: Data = vec![];
    while let Some(key) = words.next() {
        let is = |name: &str| name.as_bytes() == key;
        if let Some(port) = PORTS.iter().find(|p| is(p.0)) {
            let word = words.value()?;
            let index = ip.index(word);
            let index = index.map_err(|_| wrong(word, "No such interface"))?;
            data.push((port.1, index.to_ne_bytes().into()))
        } else if let Some((_, attr, why)) = BYTES.iter().find(|b| is(b.0)) {
            let word = words.value()?;
            let n = number(word).and_then(|n| u8::try_from(n).ok());
            data.push((*attr, vec![n.ok_or_else(|| wrong(word, why))?]))
        } else {
            return Err(unknown_word(b"hsr", "option", key));
        }
    }
    Ok(data)
}
pub fn hsr_shown(ip: &mut Ip, row: &mut Row, a: &Attrs) -> Result<Fields> {
    let mut json = vec![];
    for (word, attr) in PORTS {
        if let Some(index) = a.u32(attr) {
            let name = ip.link_name(index)?;
            row.text(format!("{word} "));
            row.text(name.clone());
            row.text(" ");
            json.push((word, name.into()))
        }
    }
    if let Some(n) = a.u16(5) {
        put(
            row,
            &mut json,
            "seq_nr",
            &format!("sequence {n}"),
            u32::from(n),
        )
    }
    if let Some(address) = a.get(4) {
        let address = String::from_utf8_lossy(&hexadecimal(address)).into_owned();
        let text = format!("supervision {address}");
        put(row, &mut json, "supervision_addr", &text, address)
    }
    if let Some(n) = a.u8(7) {
        put(row, &mut json, "proto", &format!("proto {n}"), u32::from(n))
    }
    Ok(json)
}

/// IFLA_NETKIT_*: how each end treats packets.
const PRIMARY: u16 = 2;
const POLICY: u16 = 3;
const PEER_POLICY: u16 = 4;
const MODE: u16 = 5;
const SCRUB: u16 = 6;
const PEER_SCRUB: u16 = 7;
const MODES: [&str; 2] = ["l2", "l3"];
const POLICIES: [(&str, u32); 2] = [("forward", 0), ("blackhole", 2)];
const SCRUBS: [&str; 2] = ["none", "default"];
/// The settings up to the options of the peer, and whether there are such.
pub fn netkit(words: &mut Words) -> Result<(Data, bool)> {
    let mut data: Data = vec![];
    let mut peer = false;
    while let Some(key) = words.peek() {
        let policy = POLICIES.iter().find(|p| p.0.as_bytes() == key);
        if !peer && key == b"mode" {
            words.next();
            let word = words.value()?;
            let n = MODES.iter().position(|m| m.as_bytes() == word);
            let text = b"Error: argument of \"mode\" must be either \"l3\" or \"l2\"";
            let n = n.ok_or_else(|| say(&[text], 1))?;
            data.push((MODE, (n as u32).to_ne_bytes().into()))
        } else if key == b"scrub" {
            words.next();
            let word = words.value()?;
            let n = SCRUBS.iter().position(|m| m.as_bytes() == word);
            let text = b"Error: scrub must be either \"none\" or \"default\"";
            let n = n.ok_or_else(|| say(&[text], 1))?;
            let attr = if peer { PEER_SCRUB } else { SCRUB };
            data.push((attr, (n as u32).to_ne_bytes().into()))
        } else if let Some((_, n)) = policy {
            words.next();
            let attr = if peer { PEER_POLICY } else { POLICY };
            data.push((attr, n.to_ne_bytes().into()))
        } else if !peer && key == b"peer" {
            words.next();
            peer = true
        } else if peer {
            return Ok((data, true));
        } else {
            return Err(unknown_word(b"netkit", "option", key));
        }
    }
    Ok((data, false))
}
pub fn netkit_shown(row: &mut Row, a: &Attrs) -> Fields {
    let mut json = vec![];
    let named = |list: &[&'static str], n: u32| match list.get(n as usize) {
        Some(name) => (*name).to_owned(),
        None => "UNKNOWN".to_owned(),
    };
    if let Some(n) = a.u32(MODE) {
        let mode = named(&MODES, n);
        put(row, &mut json, "mode", &format!("mode {mode}"), mode)
    }
    if let Some(n) = a.u8(PRIMARY) {
        let kind = if n != 0 { "primary" } else { "peer" };
        put(row, &mut json, "type", &format!("type {kind}"), kind)
    }
    for (attr, word, key) in [
        (POLICY, "policy", "policy"),
        (PEER_POLICY, "peer policy", "peer_policy"),
    ] {
        if let Some(n) = a.u32(attr) {
            let known = POLICIES.iter().find(|p| p.1 == n);
            let name = known.map_or("UNKNOWN".to_owned(), |p| p.0.to_owned());
            put(row, &mut json, key, &format!("{word} {name}"), name)
        }
    }
    for (attr, word, key) in [
        (SCRUB, "scrub", "scrub"),
        (PEER_SCRUB, "peer scrub", "peer_scrub"),
    ] {
        if let Some(n) = a.u32(attr) {
            let name = named(&SCRUBS, n);
            put(row, &mut json, key, &format!("{word} {name}"), name)
        }
    }
    json
}

/// How to give the arguments of one of these kinds.
pub fn help(kind: &[u8]) -> Option<&'static str> {
    Some(match kind {
        b"xfrm" => "\n  [dev NAME] if_id NUMBER\n  external\n",
        b"hsr" => {
            "
  slave1 NAME
  slave2 NAME
  interlink NAME
  supervision NUMBER
  version {0 | 1}
  proto {0 | 1}
"
        }
        b"netkit" => {
            "
  mode {l3 | l2}
  {forward | blackhole}
  scrub {default | none}
  peer [forward | blackhole] [scrub {default | none}] [[name] NAME] [SETTING]...
"
        }
        b"vxcan" => "\n  peer [[name] NAME] [SETTING]...\n",
        _ => return None,
    })
}
pub fn read(ip: &mut Ip, kind: &[u8], words: &mut Words) -> Result<Data> {
    match kind {
        b"xfrm" => xfrm(ip, words),
        b"hsr" => hsr(ip, words),
        _ => Err(kinds::misused(kind, &[])),
    }
}
pub fn details(ip: &mut Ip, row: &mut Row, kind: &[u8], a: &Attrs) -> Result<Option<Json>> {
    let json = match kind {
        b"xfrm" => xfrm_shown(row, a),
        b"hsr" => hsr_shown(ip, row, a)?,
        b"netkit" => netkit_shown(row, a),
        _ => return Ok(None),
    };
    Ok(Some(Json::Object(json)))
}
