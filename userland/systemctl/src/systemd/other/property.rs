//! The settings that set-property changes in a running system, by systemd.resource-control(5), as
//! the properties of org.freedesktop.systemd1(5) that stand for them.
use super::{parts, times};
use bu_dbus::Value;
use std::net::IpAddr;

#[derive(Debug, PartialEq)]
pub enum Bad {
    /// No setting that can be changed so.
    Unknown,
    Value,
}

const NONE: u64 = u64::MAX;
/// The number that stands for a hundred percent.
const WHOLE: u64 = u32::MAX as u64;

/// The properties for one assignment. An empty value takes a setting back.
pub fn values(kind: &str, name: &str, value: &str) -> Result<Vec<(String, Value)>, Bad> {
    let one = |value: Value| Ok(vec![(name.to_owned(), value)]);
    let named = |name: &str, value: Value| Ok(vec![(name.to_owned(), value)]);
    let value = value.trim();
    match name {
        "Description" => return one(value.into()),
        "Documentation" | "Markers" => return one(Value::strings(value.split_whitespace())),
        "CollectMode" | "FailureAction" | "SuccessAction" => return Err(Bad::Unknown),
        _ => {}
    }
    // The other settings are for units that have processes, or that hold such units.
    if !["service", "socket", "mount", "swap", "slice", "scope"].contains(&kind) {
        return Err(Bad::Unknown);
    }
    match name {
        "CPUAccounting"
        | "MemoryAccounting"
        | "IOAccounting"
        | "TasksAccounting"
        | "IPAccounting"
        | "MemoryZSwapWriteback"
        | "CoredumpReceive" => one(truth(value)?.into()),
        "CPUWeight" | "StartupCPUWeight" if value == "idle" => one(0u64.into()),
        "CPUWeight" | "StartupCPUWeight" | "IOWeight" | "StartupIOWeight" => {
            one(weight(value)?.into())
        }
        "CPUQuota" => named("CPUQuotaPerSecUSec", quota(value)?.into()),
        "CPUQuotaPeriodSec" => named("CPUQuotaPeriodUSec", time(value)?.into()),
        "AllowedCPUs"
        | "StartupAllowedCPUs"
        | "AllowedMemoryNodes"
        | "StartupAllowedMemoryNodes" => one(Value::Bytes(set(value)?)),
        "MemoryMin"
        | "MemoryLow"
        | "StartupMemoryLow"
        | "DefaultMemoryMin"
        | "DefaultMemoryLow"
        | "DefaultStartupMemoryLow" => limit(name, value, 0, size),
        "MemoryHigh"
        | "StartupMemoryHigh"
        | "MemoryMax"
        | "StartupMemoryMax"
        | "MemorySwapMax"
        | "StartupMemorySwapMax"
        | "MemoryZSwapMax"
        | "StartupMemoryZSwapMax"
        | "MemoryLimit" => limit(name, value, NONE, size),
        "TasksMax" => limit(name, value, NONE, |text| text.parse().ok()),
        "DevicePolicy"
        | "ManagedOOMSwap"
        | "ManagedOOMMemoryPressure"
        | "ManagedOOMPreference"
        | "MemoryPressureWatch" => one(value.into()),
        "ManagedOOMMemoryPressureLimit" => {
            let scale = if value.is_empty() {
                0
            } else {
                share(value).ok_or(Bad::Value)?
            };
            one((scale as u32).into())
        }
        "ManagedOOMMemoryPressureDurationSec" => {
            named("ManagedOOMMemoryPressureDurationUSec", time(value)?.into())
        }
        "MemoryPressureThresholdSec" => named("MemoryPressureThresholdUSec", time(value)?.into()),
        "DeviceAllow" => one(pairs("(ss)", value, |device, access| {
            Some(vec![device.into(), access.into()])
        })?),
        "IODeviceWeight" => one(pairs("(st)", value, |device, text| {
            Some(vec![device.into(), weight(text).ok()?.into()])
        })?),
        "IOReadBandwidthMax" | "IOWriteBandwidthMax" => {
            one(pairs("(st)", value, |device, text| {
                Some(vec![device.into(), decimal(text)?.into()])
            })?)
        }
        "IOReadIOPSMax" | "IOWriteIOPSMax" => one(pairs("(st)", value, |device, text| {
            Some(vec![device.into(), decimal(text)?.into()])
        })?),
        "IODeviceLatencyTargetSec" => {
            let value = pairs("(st)", value, |device, text| {
                Some(vec![device.into(), time(text).ok()?.into()])
            })?;
            named("IODeviceLatencyTargetUSec", value)
        }
        "IPAddressAllow" | "IPAddressDeny" => one(addresses(value)?),
        "SocketBindAllow" | "SocketBindDeny" => one(rules(value)?),
        "RestrictNetworkInterfaces" => {
            let (allowed, names) = match value.strip_prefix('~') {
                Some(names) => (false, names),
                None => (true, value),
            };
            let names = Value::strings(names.split_whitespace());
            one(Value::Struct(vec![allowed.into(), names]))
        }
        "IPIngressFilterPath" | "IPEgressFilterPath" => {
            one(Value::strings(value.split_whitespace()))
        }
        _ => Err(Bad::Unknown),
    }
}

fn truth(value: &str) -> Result<bool, Bad> {
    match value {
        "yes" | "true" | "1" | "on" | "y" | "t" => Ok(true),
        "no" | "false" | "0" | "off" | "n" | "f" => Ok(false),
        _ => Err(Bad::Value),
    }
}

fn weight(value: &str) -> Result<u64, Bad> {
    if value.is_empty() {
        return Ok(NONE);
    }
    let number = value.parse().ok().filter(|n| (1..=10_000).contains(n));
    number.ok_or(Bad::Value)
}

/// Microseconds of a processor in a second.
fn quota(value: &str) -> Result<u64, Bad> {
    if value.is_empty() {
        return Ok(NONE);
    }
    let hundredths = percent(value).filter(|&n| n > 0).ok_or(Bad::Value)?;
    hundredths.checked_mul(100).ok_or(Bad::Value)
}

fn time(value: &str) -> Result<u64, Bad> {
    if value.is_empty() {
        return Ok(NONE);
    }
    times::span_of(value).ok_or(Bad::Value)
}

/// `12.5%` in hundredths of a percent.
fn percent(text: &str) -> Option<u64> {
    let text = text.strip_suffix('%')?;
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    if part.is_empty() || part.len() > 2 || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let part = format!("{part:0<2}").parse::<u64>().ok()?;
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(part)
}

/// A percentage of what there is, as a part of `WHOLE`.
fn share(text: &str) -> Option<u64> {
    let hundredths = percent(text).filter(|&n| n <= 10_000)?;
    Some((hundredths * WHOLE).div_ceil(10_000))
}

/// A number, a percentage of what the system has, or no limit.
fn limit(
    name: &str,
    value: &str,
    none: u64,
    read: impl Fn(&str) -> Option<u64>,
) -> Result<Vec<(String, Value)>, Bad> {
    if value.ends_with('%') {
        let share = share(value).ok_or(Bad::Value)? as u32;
        return Ok(vec![(format!("{name}Scale"), share.into())]);
    }
    let number = match value {
        "" => none,
        "infinity" => NONE,
        text => read(text).ok_or(Bad::Value)?,
    };
    Ok(vec![(name.into(), number.into())])
}

fn scaled(text: &str, base: u64) -> Option<u64> {
    let digits = text.find(|c: char| !c.is_ascii_digit() && c != '.');
    let (number, unit) = text.split_at(digits.unwrap_or(text.len()));
    let power = match unit.trim() {
        "" | "B" => 0,
        "K" => 1,
        "M" => 2,
        "G" => 3,
        "T" => 4,
        "P" => 5,
        "E" => 6,
        _ => return None,
    };
    let unit = base.pow(power);
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    let part = if part.is_empty() {
        0
    } else {
        // More digits than a size can have say nothing.
        let part = &part[..part.len().min(15)];
        let width = 10u128.pow(part.len() as u32);
        (part.parse::<u128>().ok()? * u128::from(unit) / width) as u64
    };
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(unit)?
        .checked_add(part)
}
fn size(text: &str) -> Option<u64> {
    scaled(text, 1024)
}
/// Bytes in a second go by thousands.
fn decimal(text: &str) -> Option<u64> {
    if text == "infinity" {
        return Some(NONE);
    }
    scaled(text, 1000)
}

/// `0-3,8` as a bit for each.
fn set(value: &str) -> Result<Vec<u8>, Bad> {
    let mut bytes: Vec<u8> = Vec::new();
    for part in parts(value) {
        let (from, to) = part.split_once('-').unwrap_or((&part, &part));
        let number = |text: &str| text.parse::<usize>().ok().filter(|&n| n < 8192);
        let (Some(from), Some(to)) = (number(from), number(to)) else {
            return Err(Bad::Value);
        };
        if from > to {
            return Err(Bad::Value);
        }
        if bytes.len() <= to / 8 {
            bytes.resize(to / 8 + 1, 0);
        }
        for n in from..=to {
            bytes[n / 8] |= 1 << (n % 8);
        }
    }
    Ok(bytes)
}

/// A list with one entry, `DEVICE WORD`, or none.
fn pairs(
    signature: &str,
    value: &str,
    read: impl Fn(&str, &str) -> Option<Vec<Value>>,
) -> Result<Value, Bad> {
    let mut all = Vec::new();
    if !value.is_empty() {
        let (device, word) = value
            .split_once(char::is_whitespace)
            .unwrap_or((value, "rwm"));
        let entry = read(device, word.trim()).ok_or(Bad::Value)?;
        all.push(Value::Struct(entry));
    }
    Ok(Value::Array(signature.into(), all))
}

fn addresses(value: &str) -> Result<Value, Bad> {
    let mut all = Vec::new();
    for word in parts(value) {
        let known: &[&str] = match &*word {
            "any" => &["0.0.0.0/0", "::/0"],
            "localhost" => &["127.0.0.0/8", "::1/128"],
            "link-local" => &["169.254.0.0/16", "fe80::/64"],
            "multicast" => &["224.0.0.0/4", "ff00::/8"],
            own => &[own],
        };
        for text in known {
            let (address, length) = match text.split_once('/') {
                Some((address, length)) => (address, Some(length)),
                None => (*text, None),
            };
            let address: IpAddr = address.parse().map_err(|_| Bad::Value)?;
            let (family, bytes) = match address {
                IpAddr::V4(ip) => (2i32, ip.octets().to_vec()),
                IpAddr::V6(ip) => (10, ip.octets().to_vec()),
            };
            let most = bytes.len() as u32 * 8;
            let length = length.map_or(Ok(most), |text| text.parse::<u32>());
            let length = length.ok().filter(|&n| n <= most).ok_or(Bad::Value)?;
            let entry = vec![family.into(), Value::Bytes(bytes), length.into()];
            all.push(Value::Struct(entry));
        }
    }
    Ok(Value::Array("(iayu)".into(), all))
}

/// `ipv4:tcp:80-90`, whose parts can all be left out.
fn rules(value: &str) -> Result<Value, Bad> {
    let mut all = Vec::new();
    if !value.is_empty() {
        let (mut family, mut protocol, mut count, mut first) = (0i32, 0i32, 0u16, 0u16);
        let mut rest = value.split(':').peekable();
        if value == "any" {
            rest.next();
        }
        if let Some(word @ ("ipv4" | "ipv6")) = rest.peek().copied() {
            family = if word == "ipv4" { 2 } else { 10 };
            rest.next();
        }
        if let Some(word @ ("tcp" | "udp")) = rest.peek().copied() {
            protocol = if word == "tcp" { 6 } else { 17 };
            rest.next();
        }
        if let Some(ports) = rest.next() {
            let (from, to) = ports.split_once('-').unwrap_or((ports, ports));
            let port = |text: &str| text.parse::<u16>().ok().filter(|&n| n > 0);
            let (from, to) = (port(from).ok_or(Bad::Value)?, port(to).ok_or(Bad::Value)?);
            count = to.checked_sub(from).ok_or(Bad::Value)?;
            // All 65535 ports are as good as no word about them.
            (count, first) = count.checked_add(1).map_or((0, 0), |count| (count, from));
        }
        if rest.next().is_some() {
            return Err(Bad::Value);
        }
        let entry = vec![
            family.into(),
            protocol.into(),
            Value::U16(count),
            Value::U16(first),
        ];
        all.push(Value::Struct(entry));
    }
    Ok(Value::Array("(iiqq)".into(), all))
}

#[test]
fn settings_become_properties() {
    let one = |name: &str, value: &str| {
        let mut found = values("service", name, value)?;
        let (name, value) = found.remove(0);
        Ok::<_, Bad>(format!("{name} {value:?}"))
    };
    for (name, value, text) in [
        ("CPUQuota", "20%", "CPUQuotaPerSecUSec U64(200000)"),
        ("CPUQuota", "12.5%", "CPUQuotaPerSecUSec U64(125000)"),
        ("CPUWeight", "idle", "CPUWeight U64(0)"),
        ("CPUWeight", "", "CPUWeight U64(18446744073709551615)"),
        ("MemoryMax", "1.5G", "MemoryMax U64(1610612736)"),
        ("MemoryMax", "100%", "MemoryMaxScale U32(4294967295)"),
        ("MemoryLow", "", "MemoryLow U64(0)"),
        ("TasksMax", "infinity", "TasksMax U64(18446744073709551615)"),
        ("AllowedCPUs", "0-1,9", "AllowedCPUs Bytes([3, 2])"),
        ("IOAccounting", "no", "IOAccounting Bool(false)"),
    ] {
        assert_eq!(one(name, value).as_deref(), Ok(text));
    }
    for (name, value) in [
        ("CPUWeight", "0"),
        ("CPUQuota", "20"),
        ("MemoryMax", "1X"),
        ("AllowedCPUs", "3-1"),
        ("AllowedCPUs", "99999999"),
        ("IPAddressDeny", "10.0.0.0/33"),
        ("SocketBindAllow", "tcp:9:9"),
        ("TasksMax", "-1"),
    ] {
        assert_eq!(one(name, value), Err(Bad::Value), "{name}={value}");
    }
    assert_eq!(one("Bogus", "1"), Err(Bad::Unknown));
    assert_eq!(one("ExecStart", "/bin/sh"), Err(Bad::Unknown));
}
