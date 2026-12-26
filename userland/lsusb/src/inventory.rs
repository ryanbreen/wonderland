//! The buses as Breenix describes them: descriptors under /dev/bus/usb, and
//! the text records of /proc/bus/usb/devices for speed, strings, and drivers.
//! One controller has its devices attached directly, and no hub record.
use crate::{
    bus::{Device, Interface},
    names::Names,
    page::{say, Page},
};
use std::{fs, io, path::Path};

fn malformed() -> io::Error {
    io::Error::other("invalid /proc/bus/usb/devices record")
}

fn decimal<T: std::str::FromStr>(bytes: &[u8]) -> io::Result<T> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(malformed)
}

fn hex(bytes: &[u8]) -> io::Result<u16> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| u16::from_str_radix(s, 16).ok())
        .ok_or_else(malformed)
}

fn field<'a>(line: &'a [u8], key: &[u8]) -> io::Result<&'a [u8]> {
    let start = line
        .windows(key.len())
        .position(|s| s == key)
        .ok_or_else(malformed)?
        + key.len();
    line[start..]
        .split(u8::is_ascii_whitespace)
        .find(|s| !s.is_empty())
        .ok_or_else(malformed)
}

/// One device of the text, with its vendor and product.
type Record = (Device, (u16, u16));

fn parse(text: &[u8]) -> io::Result<Vec<Record>> {
    let mut devices: Vec<Record> = Vec::new();
    let mut active = false;
    for line in text.split(|&b| b == b'\n') {
        if line.starts_with(b"T:") {
            let device = Device {
                bus: decimal(field(line, b"Bus=")?)?,
                number: decimal(field(line, b"Dev#=")?)?,
                port: decimal::<u32>(field(line, b"Port=")?)?
                    .checked_add(1)
                    .ok_or_else(malformed)?,
                speed: field(line, b"Spd=")?.to_vec(),
                lanes: (1, 1),
                ..Device::default()
            };
            devices.push((device, (0, 0)));
            active = false;
            continue;
        }
        let Some((d, ids)) = devices.last_mut() else {
            continue;
        };
        if line.starts_with(b"P:") {
            *ids = (
                hex(field(line, b"Vendor=")?)?,
                hex(field(line, b"ProdID=")?)?,
            );
        } else if let Some(s) = line.strip_prefix(b"S:  ") {
            let keys = [b"Manufacturer=" as &[u8], b"Product=", b"SerialNumber="];
            for (string, key) in d.strings.iter_mut().zip(keys) {
                if let Some(value) = s.strip_prefix(key) {
                    *string = value.to_vec();
                }
            }
        } else if line.starts_with(b"C:") {
            active = line.starts_with(b"C:*");
        } else if active && line.starts_with(b"I:") && decimal::<u16>(field(line, b"Alt=")?)? == 0 {
            let driver = field(line, b"Driver=")?;
            d.interfaces.push(Interface {
                number: decimal(field(line, b"If#=")?)?,
                class: field(line, b"Cls=").and_then(hex).unwrap_or(0) as u8,
                driver: if driver == b"(none)" {
                    Vec::new()
                } else {
                    driver.to_vec()
                },
            });
        }
    }
    Ok(devices)
}

/// The directories and files of three digits below `dir`, in order.
fn numbered(dir: &Path) -> io::Result<Vec<u32>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        if let Some(name) = entry?.file_name().to_str() {
            if name.len() == 3 && name.bytes().all(|b| b.is_ascii_digit()) {
                found.extend(name.parse::<u32>().ok());
            }
        }
    }
    found.sort_unstable();
    Ok(found)
}

pub fn devices(root: &Path) -> io::Result<Vec<Device>> {
    let mut records = parse(&fs::read(root.join("proc/bus/usb/devices"))?)?;
    let top = root.join("dev/bus/usb");
    let mut devices = Vec::new();
    for bus in numbered(&top)? {
        let dir = top.join(format!("{bus:03}"));
        for number in numbered(&dir)? {
            let node = dir.join(format!("{number:03}"));
            let mut device = Device {
                bus,
                number,
                descriptors: fs::read(&node)?,
                node,
                ..Device::default()
            };
            if crate::descriptors::split(&device.descriptors).is_none() {
                return Err(io::Error::other(format!(
                    "invalid USB descriptors for bus {bus:03} device {number:03}"
                )));
            }
            let ids = device.ids();
            if let Some((record, _)) = records
                .iter_mut()
                .find(|(r, id)| (r.bus, r.number, *id) == (bus, number, ids))
            {
                device.port = record.port;
                device.speed = std::mem::take(&mut record.speed);
                device.strings = std::mem::take(&mut record.strings);
                device.interfaces = std::mem::take(&mut record.interfaces);
            }
            devices.push(device);
        }
    }
    Ok(devices)
}

/// `lsusb -t` without a root hub: a heading for each bus, then its ports.
pub fn tree(page: &mut Page, devices: &[Device], names: &Names, verbose: bool) {
    let mut devices: Vec<&Device> = devices.iter().collect();
    devices.sort_by_key(|d| (d.bus, d.port, d.number));
    let mut bus = None;
    for d in devices {
        if bus != Some(d.bus) {
            say!(page, "/:  Bus {:03}", d.bus);
            bus = Some(d.bus);
        }
        let start = format!("    |__ Port {:03}: Dev {:03}, ", d.port, d.number);
        let speed = String::from_utf8_lossy(&d.speed);
        let mut rows: Vec<String> = d
            .interfaces
            .iter()
            .map(|i| {
                let driver = String::from_utf8_lossy(&i.driver);
                let driver = if driver.is_empty() {
                    "[none]".into()
                } else {
                    driver
                };
                let class = names.class(i.class);
                format!(
                    "{start}If {}, Class={class}, Driver={driver}, {speed}M",
                    i.number
                )
            })
            .collect();
        if rows.is_empty() {
            rows.push(format!("{start}{speed}M"));
        }
        let (vendor, product) = d.ids();
        for row in rows {
            say!(page, "{row}");
            if verbose {
                let maker = names.vendor(vendor).unwrap_or("");
                let model = names.product(vendor, product).unwrap_or("");
                say!(
                    page,
                    "        ID {vendor:04x}:{product:04x} {maker} {model}"
                );
            }
        }
    }
}
