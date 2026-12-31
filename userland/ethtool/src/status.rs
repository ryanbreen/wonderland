//! Parts of a port that have a message of their own: the power of its module,
//! the MAC merge layer, PLCA, power over the cable, PHYs, and tunnels.
use crate::json::{Json, Object};
use crate::kernel::{cmd, number, put_u8, Ask, Reply, Tool, STATS};
use crate::params::{pages, Page};
use crate::words::{Reader, Words};
use bu_netcfg::kernel::Attrs;
use bu_netcfg::Result;

fn nothing_more(tool: &Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    match reader.next()? {
        Some(_) => Err(reader.unknown()),
        None => Ok(()),
    }
}
/// The name for a number that starts at 1.
fn named<'a>(names: &[&'a str], n: u64, other: &'a str) -> &'a str {
    (n as usize)
        .checked_sub(1)
        .and_then(|i| names.get(i))
        .copied()
        .unwrap_or(other)
}

/// --show-module.
pub fn module(tool: &mut Tool, words: Words) -> Result<()> {
    nothing_more(tool, words)?;
    let replies = tool.get(Ask::new(cmd::MODULE), 1)?;
    pages(tool, &replies, |_, reply| module_page(reply))
}
pub fn module_page(reply: &Reply) -> Result<Page> {
    let a = reply.attrs()?;
    let mut p = Page::new("Module parameters", &reply.dev);
    for (kind, key, names) in [
        (2, "power-mode-policy", ["high", "auto"]),
        (3, "power-mode", ["low", "high"]),
    ] {
        if let Some(n) = number(a.get(kind)) {
            let name = named(&names, n, "unknown");
            p.text.push_str(&format!("{key}: {name}\n"));
            p.json.put(key, name)
        }
    }
    Ok(p)
}
/// --set-module.
pub fn set_module(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    if words.is_empty() {
        return Err(reader.missing());
    }
    let mut ask = Ask::new(cmd::MODULE_SET);
    while let Some(name) = reader.next()? {
        if name != b"power-mode-policy" {
            return Err(reader.unknown());
        }
        let n = reader.one_of(&[("high", 1), ("auto", 2)])?;
        ask = ask.with(|r| put_u8(r, 2, n))
    }
    tool.get(ask, 83).map(drop)
}

/// --show-mm.
pub fn merge(tool: &mut Tool, words: Words) -> Result<()> {
    nothing_more(tool, words)?;
    let mut ask = Ask::new(cmd::MM);
    if tool.stats {
        ask = ask.flags(STATS)
    }
    let replies = tool.get(ask, 1)?;
    pages(tool, &replies, |tool, reply| {
        let mut page = merge_page(reply)?;
        page.end(tool);
        Ok(page)
    })
}
fn merge_page(reply: &Reply) -> Result<Page> {
    let a = reply.attrs()?;
    let n = |kind| number(a.get(kind));
    let mut p = Page::new("MAC Merge layer state", &reply.dev);
    p.switch("pMAC enabled: ", "pmac-enabled", n(2), "\n");
    p.switch("TX enabled: ", "tx-enabled", n(3), "\n");
    p.switch("TX active: ", "tx-active", n(4), "\n");
    p.number("TX minimum fragment size: ", "tx-min-frag-size", n(5));
    p.number("RX minimum fragment size: ", "rx-min-frag-size", n(6));
    p.switch("Verify enabled: ", "verify-enabled", n(7), "\n");
    p.number("Verify time: ", "verify-time", n(9));
    p.number("Max verify time: ", "max-verify-time", n(10));
    if let Some(n) = n(8) {
        let names = ["INITIAL", "VERIFYING", "SUCCEEDED", "FAILED", "DISABLED"];
        let name = named(&names, n, "UNKNOWN");
        p.text.push_str(&format!("Verification status: {name}\n"));
        p.json.put("verify-status", name)
    }
    if let Some(data) = a.get(11) {
        let names = [
            "MACMergeFrameAssErrorCount",
            "MACMergeFrameSmdErrorCount",
            "MACMergeFrameAssOkCount",
            "MACMergeFragCountRx",
            "MACMergeFragCountTx",
            "MACMergeHoldCount",
        ];
        p.counters(&Attrs::parse(data)?, 2, &names)
    }
    Ok(p)
}
/// --set-mm.
pub fn set_merge(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let mut ask = Ask::new(cmd::MM_SET);
    while let Some(name) = reader.next()? {
        let (kind, switch) = match name {
            b"verify-enabled" => (7, true),
            b"verify-time" => (9, false),
            b"tx-enabled" => (3, true),
            b"pmac-enabled" => (2, true),
            b"tx-min-frag-size" => (5, false),
            _ => return Err(reader.unknown()),
        };
        if switch {
            let on = reader.on_off()?;
            ask = ask.with(|r| put_u8(r, kind, on.into()))
        } else {
            let n = reader.u32()?;
            ask = ask.with(|r| {
                r.u32(kind, n);
            })
        }
    }
    tool.get(ask, 1).map(drop)
}

/// --get-plca-cfg.
pub fn shared_line(tool: &mut Tool, words: Words) -> Result<()> {
    nothing_more(tool, words)?;
    let replies = tool.get(Ask::new(cmd::PLCA), 1)?;
    pages(tool, &replies, |_, reply| {
        let a = reply.attrs()?;
        let n = |kind| number(a.get(kind));
        let mut p = Page::new("PLCA settings", &reply.dev);
        let node = n(6);
        let lines = [
            ("Enabled", n(3).map(|n| if n != 0 { "Yes" } else { "No" }.to_string())),
            (
                "local node ID",
                node.map(|n| match n {
                    0 => "0 (coordinator)".into(),
                    255 => "255 (unconfigured)".into(),
                    n => format!("{n} (follower)"),
                }),
            ),
            (
                "Node count",
                n(5).map(|n| {
                    // Only the coordinator counts the nodes.
                    let end = if node == Some(0) { "" } else { " (ignored)" };
                    format!("{n}{end}")
                }),
            ),
            ("TO timer", n(7).map(|n| format!("{n} BT"))),
            (
                "Burst count",
                n(8).map(|n| format!("{n} ({})", if n != 0 { "enabled" } else { "disabled" })),
            ),
            ("Burst timer", n(9).map(|n| format!("{n} BT"))),
        ];
        for (title, value) in lines {
            let value = value.unwrap_or_else(|| "not supported".into());
            p.text.push_str(&format!("\t{title}: {value}\n"))
        }
        Ok(p)
    })
}
/// --get-plca-status.
pub fn shared_line_status(tool: &mut Tool, words: Words) -> Result<()> {
    nothing_more(tool, words)?;
    let replies = tool.get(Ask::new(cmd::PLCA_STATUS), 1)?;
    pages(tool, &replies, |_, reply| {
        let state = match number(reply.attrs()?.get(4)) {
            None => "not supported",
            Some(0) => "off",
            Some(_) => "on",
        };
        let mut p = Page::default();
        let dev = String::from_utf8_lossy(&reply.dev);
        p.text = format!("PLCA status of {dev}:\n\tStatus: {state}\n");
        Ok(p)
    })
}
/// --set-plca-cfg.
pub fn set_shared_line(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    if words.is_empty() {
        return Err(reader.missing());
    }
    let mut ask = Ask::new(cmd::PLCA_SET);
    while let Some(name) = reader.next()? {
        let kind = match name {
            b"enable" => {
                let on = reader.on_off()?;
                ask = ask.with(|r| put_u8(r, 3, on.into()));
                continue;
            }
            b"node-id" => 6,
            b"node-cnt" => 5,
            b"to-tmr" => 7,
            b"burst-cnt" => 8,
            b"burst-tmr" => 9,
            _ => return Err(reader.unknown()),
        };
        let n = reader.u32()?;
        ask = ask.with(|r| {
            r.u32(kind, n);
        })
    }
    tool.get(ask, 76).map(drop)
}

/// Why a port gives no power, by the groups of IEEE 802.3, clause 33, and
/// what the kernel says beyond them.
const REASONS: [(&str, &[&str]); 9] = [
    (
        "Group of error_condition states",
        &[
            "Non-existing port number",
            "Undefined port",
            "Internal hardware fault",
            "Communication error after force on",
            "Unknown port status",
            "Host crash turn off",
            "Host crash force shutdown",
            "Configuration change",
            "Over temperature detected",
        ],
    ),
    ("Group of mr_mps_valid states", &["Underload state", "Port is not connected"]),
    ("Group of mr_pse_enable states", &["Disable pin active"]),
    (
        "Group of option_detect_ted",
        &["Detection in process", "Connection check error"],
    ),
    (
        "Group of option_vport_lim states",
        &[
            "Main supply voltage is high",
            "Main supply voltage is low",
            "Voltage injection into the port",
        ],
    ),
    ("Group of ovld_detected states", &["Overload state"]),
    ("Group of pd_dll_power_type states", &[]),
    (
        "Group of power_not_available states",
        &[
            "Power budget exceeded for the controller",
            "Configured port power limit exceeded controller power budget",
            "Power request from PD exceeds port limit",
            "Power denied due to Hardware power limit",
        ],
    ),
    ("Group of short_detected states", &["Short condition was detected"]),
];
/// --show-pse.
pub fn power(tool: &mut Tool, words: Words) -> Result<()> {
    nothing_more(tool, words)?;
    let replies = tool.get(Ask::new(cmd::PSE), 1)?;
    pages(tool, &replies, |_, reply| power_page(reply))
}
fn power_page(reply: &Reply) -> Result<Page> {
    const NONE: &str = "unsupported";
    let admin = ["unknown", "disabled", "enabled"];
    let a = reply.attrs()?;
    let n = |kind| number(a.get(kind));
    let mut p = Page::new("PSE attributes", &reply.dev);
    let mut line = |title: &str, value: Json| {
        let shown = match &value {
            Json::Str(s) => String::from_utf8_lossy(s).into_owned(),
            Json::Raw(n) => n.clone(),
            _ => String::new(),
        };
        p.text.push_str(&format!("{title}: {shown}\n"));
        let key = title.replace("Clause 33", "c33").to_lowercase().replace(' ', "-");
        p.json.put(key, value)
    };
    if let Some(n) = n(2) {
        line("PoDL PSE Admin State", named(&admin, n, NONE).into())
    }
    if let Some(n) = n(4) {
        let names = [
            "unknown",
            "disabled",
            "searching",
            "delivering power",
            "sleep",
            "idle",
            "error",
        ];
        line("PoDL PSE Power Detection Status", named(&names, n, NONE).into())
    }
    if let Some(n) = n(5) {
        line("Clause 33 PSE Admin State", named(&admin, n, NONE).into())
    }
    if let Some(n) = n(7) {
        let names = [
            "unknown",
            "disabled",
            "searching",
            "delivering power",
            "test",
            "fault",
            "otherfault",
        ];
        line("Clause 33 PSE Power Detection Status", named(&names, n, NONE).into())
    }
    if let Some(state) = n(10) {
        let known = (state as usize).checked_sub(1).and_then(|i| REASONS.get(i));
        line("Clause 33 PSE Extended State", known.map_or(NONE, |k| k.0).into());
        if let (Some(more), Some((_, names))) = (n(11), known.filter(|k| !k.1.is_empty())) {
            line("Clause 33 PSE Extended Substate", named(names, more, NONE).into())
        }
    }
    for (kind, title) in [
        (8, "Clause 33 PSE Power Class"),
        (9, "Clause 33 PSE Actual Power"),
        (12, "Clause 33 PSE Available Power Limit"),
    ] {
        if let Some(n) = n(kind) {
            line(title, n.into())
        }
    }
    let mut ranges = vec![];
    for (_, one) in a.0.iter().filter(|x| x.0 == 13) {
        let one = Attrs::parse(one)?;
        let end = |kind| number(one.get(kind)).unwrap_or(0);
        ranges.push((end(1), end(2)))
    }
    if !ranges.is_empty() {
        p.text.push_str("Clause 33 PSE Power Limit Ranges:\n");
        for (min, max) in &ranges {
            p.text.push_str(&format!("\trange:\n\t\tmin {min}\n\t\tmax {max}\n"))
        }
        let list = ranges.into_iter().map(|(min, max)| {
            let mut o = Object::new();
            o.put("min", min);
            o.put("max", max);
            o
        });
        p.json.put("c33-pse-power-limit-ranges", list.collect::<Json>())
    }
    Ok(p)
}
/// --set-pse.
pub fn set_power(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    if words.is_empty() {
        return Err(reader.missing());
    }
    let mut ask = Ask::new(cmd::PSE_SET);
    while let Some(name) = reader.next()? {
        const CONTROL: [(&str, u32); 2] = [("enable", 3), ("disable", 2)];
        let (kind, n) = match name {
            b"podl-pse-admin-control" => (3, reader.one_of(&CONTROL)?),
            b"c33-pse-admin-control" => (6, reader.one_of(&CONTROL)?),
            b"c33-pse-avail-pw-limit" => (12, reader.u32()?),
            _ => return Err(reader.unknown()),
        };
        ask = ask.with(|r| {
            r.u32(kind, n);
        })
    }
    tool.get(ask, 83).map(drop)
}

/// --show-phys. The kernel lists them only to one who asks for all.
pub fn phys(tool: &mut Tool, words: Words) -> Result<()> {
    nothing_more(tool, words)?;
    let dev = tool.dev.clone();
    let replies = match tool.list_of(&dev, Ask::new(cmd::PHYS))? {
        Ok(list) => list,
        Err(e) => return Err(tool.refusal(cmd::PHYS, &e, 1)?),
    };
    for reply in &replies {
        let a = reply.attrs()?;
        let mut text = b"\nPHY for ".to_vec();
        text.extend([&reply.dev[..], b":\n"].concat());
        let mut line = |title: &str, value: Option<&[u8]>| {
            if let Some(v) = value {
                text.extend([title.as_bytes(), b": ", v, b"\n"].concat())
            }
        };
        let decimal = |kind| a.u32(kind).map(|n| n.to_string());
        line("PHY index", decimal(2).as_deref().map(str::as_bytes));
        line("Driver name", a.text(3));
        line("PHY device name", a.text(4));
        line("Downstream SFP bus name", a.text(8));
        if let Some(kind) = a.u32(5) {
            let name = ["mac", "phy"].get(kind as usize).copied();
            line("Upstream type", Some(name.unwrap_or("Unknown").as_bytes()))
        }
        line("Upstream PHY index", decimal(6).as_deref().map(str::as_bytes));
        line("Upstream SFP name", a.text(7));
        tool.out.write_all(&text)?
    }
    Ok(())
}

/// The kernel's names for what a tunnel is.
const TUNNELS: u32 = 15;
/// --show-tunnels.
pub fn tunnels(tool: &mut Tool, words: Words) -> Result<()> {
    nothing_more(tool, words)?;
    let replies = match tool.ask(Ask::new(cmd::TUNNELS))? {
        Ok(list) => list,
        // No port has any.
        Err(e) if tool.all && e.0.errno == 95 => return Ok(()),
        Err(e) => return Err(tool.refusal(cmd::TUNNELS, &e, 1)?),
    };
    for reply in &replies {
        let dev = String::from_utf8_lossy(&reply.dev);
        let mut text = format!("Tunnel information for {dev}:\n");
        for (i, (_, table)) in reply.attrs()?.nest(2)?.0.iter().enumerate() {
            let table = Attrs::parse(table)?;
            text.push_str(&format!("  UDP port table {i}: \n"));
            if let Some(n) = table.u32(1) {
                text.push_str(&format!("    Size: {n}\n"))
            }
            if let Some(data) = table.get(2) {
                let bits = tool.bits(None, TUNNELS, data)?;
                let names: Vec<_> = bits.on().map(|b| String::from_utf8_lossy(&b.name)).collect();
                let types = if names.is_empty() {
                    "none (static entries)".into()
                } else {
                    names.join(", ")
                };
                text.push_str(&format!("    Types: {types}\n"))
            }
            let entries: Vec<_> = table.0.iter().filter(|e| e.0 == 3).collect();
            if entries.is_empty() {
                text.push_str("    No entries\n");
                continue;
            }
            text.push_str(&format!("    Entries ({}):\n", entries.len()));
            for (_, entry) in entries {
                let entry = Attrs::parse(entry)?;
                let port = entry.get(1).and_then(|p| p.try_into().ok()).map_or(0, u16::from_be_bytes);
                let kind = entry.u32(2).unwrap_or(u32::MAX);
                let names = tool.names(None, TUNNELS)?;
                let name = names.get(kind as usize).filter(|n| !n.is_empty());
                let name = name.map_or_else(|| kind.to_string(), |n| String::from_utf8_lossy(n).into());
                text.push_str(&format!("        port {port}, {name}\n"))
            }
        }
        tool.out.write_all(text.as_bytes())?
    }
    Ok(())
}
