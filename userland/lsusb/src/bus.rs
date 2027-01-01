//! The devices on the buses, from /sys/bus/usb/devices, or from the text
//! inventory of a Breenix that has no such list yet (inventory.rs).
use crate::{
    inventory,
    names::Names,
    page::{say, shown, Page},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// An interface that the active configuration has.
pub struct Interface {
    pub number: u8,
    pub class: u8,
    pub driver: Vec<u8>,
}

/// Lanes that a device receives on and sends on.
pub type Lanes = (u32, u32);

#[derive(Default)]
pub struct Device {
    pub bus: u32,
    pub number: u32,
    /// The kernel's name, such as `usb1` or `1-2.1`. An older Breenix has none.
    pub name: String,
    /// The number of the port on the hub above.
    pub port: u32,
    /// Megabits a second, as the system writes it.
    pub speed: Vec<u8>,
    /// The device descriptor and the configurations after it.
    pub descriptors: Vec<u8>,
    /// The manufacturer, product, and serial number strings.
    pub strings: [Vec<u8>; 3],
    pub interfaces: Vec<Interface>,
    pub ports: u32,
    pub lanes: Lanes,
    /// The driver of the controller that a root hub belongs to.
    pub controller: Vec<u8>,
    /// The device's file below /dev.
    pub node: PathBuf,
}

/// Text of an attribute file without the newline at its end.
fn attribute(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let mut text = fs::read(dir.join(name)).ok()?;
    if text.last() == Some(&b'\n') {
        text.pop();
    }
    Some(text)
}

fn number(dir: &Path, name: &str) -> Option<u32> {
    std::str::from_utf8(&attribute(dir, name)?)
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn hex(dir: &Path, name: &str) -> Option<u8> {
    u8::from_str_radix(std::str::from_utf8(&attribute(dir, name)?).ok()?.trim(), 16).ok()
}

fn driver(dir: &Path) -> Vec<u8> {
    fs::read_link(dir.join("driver"))
        .ok()
        .and_then(|p| Some(p.file_name()?.as_encoded_bytes().to_vec()))
        .unwrap_or_default()
}

/// Every device that sysfs describes, in the order of bus and device number.
pub fn sysfs(root: &Path) -> io::Result<Vec<Device>> {
    let top = root.join("sys/bus/usb/devices");
    let mut devices: Vec<Device> = Vec::new();
    let mut interfaces = Vec::new();
    for entry in fs::read_dir(&top)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let dir = entry.path();
        if let Some((device, _)) = name.split_once(':') {
            if let (Some(number), Some(class)) =
                (hex(&dir, "bInterfaceNumber"), hex(&dir, "bInterfaceClass"))
            {
                let driver = driver(&dir);
                interfaces.push((
                    device.to_owned(),
                    Interface {
                        number,
                        class,
                        driver,
                    },
                ));
            }
            continue;
        }
        let (Some(bus), Some(num)) = (number(&dir, "busnum"), number(&dir, "devnum")) else {
            continue;
        };
        // A device can leave between the listing and this read.
        let Ok(descriptors) = fs::read(dir.join("descriptors")) else {
            continue;
        };
        if crate::descriptors::split(&descriptors).is_none() {
            continue;
        }
        let text = |file| attribute(&dir, file).unwrap_or_default();
        devices.push(Device {
            bus,
            number: num,
            port: name
                .rsplit(['-', '.'])
                .next()
                .and_then(|p| p.parse().ok())
                .unwrap_or(1),
            speed: text("speed"),
            descriptors,
            strings: [text("manufacturer"), text("product"), text("serial")],
            interfaces: Vec::new(),
            ports: number(&dir, "maxchild").unwrap_or(0),
            lanes: (
                number(&dir, "rx_lanes").unwrap_or(1),
                number(&dir, "tx_lanes").unwrap_or(1),
            ),
            controller: fs::canonicalize(&dir)
                .ok()
                .and_then(|d| Some(driver(d.parent()?)))
                .unwrap_or_default(),
            node: root.join(format!("dev/bus/usb/{bus:03}/{num:03}")),
            name,
        });
    }
    for (name, interface) in interfaces {
        // The interfaces of usb1 are named 1-0:1.0.
        let owner = match name.strip_suffix("-0") {
            Some(bus) => format!("usb{bus}"),
            None => name,
        };
        if let Some(d) = devices.iter_mut().find(|d| d.name == owner) {
            d.interfaces.push(interface);
        }
    }
    for d in &mut devices {
        d.interfaces.sort_by_key(|i| i.number);
    }
    devices.sort_by_key(|d| (d.bus, d.number));
    Ok(devices)
}

/// The devices of the system below `root`, and whether they come from sysfs.
pub fn read(root: &Path) -> io::Result<(Vec<Device>, bool)> {
    if root.join("sys/bus/usb/devices").is_dir() {
        return Ok((sysfs(root)?, true));
    }
    Ok((inventory::devices(root)?, false))
}

impl Device {
    /// Vendor and product.
    pub fn ids(&self) -> (u16, u16) {
        let word = |i| {
            let bytes = self.descriptors.get(i..i + 2).unwrap_or(&[0, 0]);
            u16::from_le_bytes([bytes[0], bytes[1]])
        };
        (word(8), word(10))
    }

    pub fn release(&self) -> u16 {
        self.descriptors
            .get(2..4)
            .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
    }

    /// Whole megabits a second. 0 is an unknown speed.
    pub fn megabits(&self) -> u32 {
        let whole = self.speed.split(|b| *b == b'.').next().unwrap_or_default();
        std::str::from_utf8(whole)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    }

    pub fn speed_name(&self) -> &'static str {
        match self.megabits() {
            1 => "Low Speed (1Mbps)",
            12 => "Full Speed (12Mbps)",
            480 => "High Speed (480Mbps)",
            5000 => "SuperSpeed (5Gbps)",
            10000 => "SuperSpeed+ (10Gbps)",
            20000 => "SuperSpeed++ (20Gbps)",
            _ => "Unknown",
        }
    }

    /// Vendor and product names, where the list has no name the device's own.
    pub fn title(&self, names: &Names) -> [Vec<u8>; 2] {
        let (vendor, product) = self.ids();
        let listed = [names.vendor(vendor), names.product(vendor, product)];
        let own = |i: usize| shown(&self.strings[i]);
        [0, 1].map(|i| listed[i].map_or_else(|| own(i), |name| name.into()))
    }

    /// `ID 1d6b:0002 Vendor Product`. Both spaces stay when a name is empty.
    pub fn id_line(&self, names: &Names) -> Vec<u8> {
        let (vendor, product) = self.ids();
        let [maker, model] = self.title(names);
        let mut line = format!("ID {vendor:04x}:{product:04x} ").into_bytes();
        line.extend(maker);
        line.push(b' ');
        line.extend(model);
        line.push(b'\n');
        line
    }

    /// The end of a tree line: the speed, and the lanes when there are more.
    fn speed_text(&self) -> String {
        let speed = String::from_utf8_lossy(&self.speed);
        match self.lanes {
            (rx, tx) if rx == tx && rx > 1 => format!("{speed}M/x{rx}"),
            (rx, tx) if rx != tx => format!("{speed}M/Tx{tx}+Rx{rx}"),
            _ => format!("{speed}M"),
        }
    }
}

/// The hierarchy of `lsusb -t`. `verbose` adds the IDs, then the paths.
pub fn tree(page: &mut Page, devices: &[Device], names: &Names, verbose: usize) {
    for root in devices.iter().filter(|d| d.name.starts_with("usb")) {
        say!(
            page,
            "/:  Bus {:03}.Port {:03}: Dev {:03}, Class=root_hub, Driver={}/{}p, {}",
            root.bus,
            root.port,
            root.number,
            String::from_utf8_lossy(&root.controller),
            root.ports,
            root.speed_text()
        );
        details(page, root, names, verbose, 4);
        branch(page, devices, &format!("{}-", root.bus), names, verbose, 4);
    }
    // An older Breenix does not show the controller's own ports as a device.
    let headed = |bus| {
        let mut roots = devices.iter().filter(|d| d.name.starts_with("usb"));
        roots.any(|d| d.bus == bus)
    };
    let mut buses: Vec<u32> = devices.iter().map(|d| d.bus).collect();
    buses.sort_unstable();
    buses.dedup();
    for bus in buses.into_iter().filter(|bus| !headed(*bus)) {
        say!(page, "/:  Bus {bus:03}");
        branch(page, devices, &format!("{bus}-"), names, verbose, 4);
    }
}

fn details(page: &mut Page, d: &Device, names: &Names, verbose: usize, indent: usize) {
    if verbose > 0 {
        page.out.resize(page.out.len() + indent, b' ');
        // The tree has only names from the list, not the device's strings.
        let (vendor, product) = d.ids();
        say!(
            page,
            "ID {vendor:04x}:{product:04x} {} {}",
            names.vendor(vendor).unwrap_or(""),
            names.product(vendor, product).unwrap_or("")
        );
    }
    if verbose > 1 {
        say!(
            page,
            "{:indent$}/sys/bus/usb/devices/{}  /dev/bus/usb/{:03}/{:03}",
            "",
            d.name,
            d.bus,
            d.number
        );
    }
}

/// The devices whose names are `above` and one more port number.
fn branch(
    page: &mut Page,
    devices: &[Device],
    above: &str,
    names: &Names,
    verbose: usize,
    indent: usize,
) {
    let mut here: Vec<&Device> = devices
        .iter()
        .filter(|d| {
            d.name
                .strip_prefix(above)
                .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    here.sort_by_key(|d| d.port);
    for d in here {
        let start = format!(
            "{:indent$}|__ Port {:03}: Dev {:03}, ",
            "", d.port, d.number
        );
        let speed = d.speed_text();
        if d.interfaces.is_empty() {
            say!(page, "{start}{speed}");
            details(page, d, names, verbose, indent + 4);
        }
        for i in &d.interfaces {
            let driver = match &i.driver[..] {
                b"" => "[none]".into(),
                b"hub" => format!("hub/{}p", d.ports),
                name => String::from_utf8_lossy(name).into_owned(),
            };
            let class = names.class(i.class);
            say!(
                page,
                "{start}If {}, Class={class}, Driver={driver}, {speed}",
                i.number
            );
            details(page, d, names, verbose, indent + 4);
        }
        branch(
            page,
            devices,
            &format!("{}.", d.name),
            names,
            verbose,
            indent + 4,
        );
    }
}
