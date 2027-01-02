//! A hub and the state of its ports: USB 2.0 section 11.23 and 11.24, and
//! USB 3.2 section 10.15 and 10.16.
use crate::{
    control::{libusb_name, DESCRIPTOR, HUB, PORT, STATUS},
    descriptors::{warn, word, View},
    page::{hex_list, say},
};
use bu_diag::file_error;

/// Bits of wPortStatus and wPortChange, highest first, in the order that
/// usbutils prints them. A SuperSpeed port has a link state in bits 5 to 8.
const PORT_20: [(u8, &str); 11] = [
    (12, "indicator"),
    (11, "test"),
    (10, "highspeed"),
    (9, "lowspeed"),
    (8, "power"),
    (5, "L1"),
    (4, "RESET"),
    (3, "oc"),
    (2, "suspend"),
    (1, "enable"),
    (0, "connect"),
];
const CHANGE_20: [(u8, &str); 5] = [
    (4, "C_RESET"),
    (3, "C_OC"),
    (2, "C_SUSPEND"),
    (1, "C_ENABLE"),
    (0, "C_CONNECT"),
];
const PORT_30: [(u8, &str); 4] = [(4, "RESET"), (3, "oc"), (1, "enable"), (0, "connect")];
const CHANGE_30: [(u8, &str); 6] = [
    (7, "C_CONFIG_ERROR"),
    (6, "C_LINK_STATE"),
    (5, "C_BH_RESET"),
    (4, "C_RESET"),
    (3, "C_OC"),
    (0, "C_CONNECT"),
];
const LINK: [&str; 12] = [
    "U0",
    "U1",
    "U2",
    "suspend",
    "SS.disabled",
    "Rx.Detect",
    "SS.Inactive",
    "Polling",
    "Recovery",
    "Hot Reset",
    "Compliance",
    "Loopback",
];

fn names<'a>(value: u16, bits: &'a [(u8, &'a str)]) -> impl Iterator<Item = &'a str> + 'a {
    bits.iter()
        .filter(move |(bit, _)| value >> bit & 1 != 0)
        .map(|(_, name)| *name)
}

/// The words after a port's numbers.
fn port_words(status: u16, change: u16, superspeed: bool) -> String {
    let mut words: Vec<&str> = Vec::new();
    if superspeed {
        words.extend(names(change, &CHANGE_30));
        words.push(if status >> 10 & 7 == 0 {
            "5Gbps"
        } else {
            "Unknown Speed"
        });
        words.extend((status >> 9 & 1 != 0).then_some("power"));
        words.extend(LINK.get(usize::from(status >> 5 & 15)));
        words.extend(names(status, &PORT_30));
    } else {
        words.extend(names(change, &CHANGE_20));
        words.extend(names(status, &PORT_20));
    }
    words.iter().map(|w| format!(" {w}")).collect()
}

/// `extended` asks for the lanes, which a hub of USB 3.1 has when its Binary
/// Object Store says that it is SuperSpeedPlus.
pub fn dump(view: &mut View, superspeed_plus: bool) {
    let release = view.device.release();
    let superspeed = release >= 0x300;
    let extended = superspeed_plus && release >= 0x310;
    let kind = if superspeed { 0x2a00 } else { 0x2900 };
    let d = match view.control.read(HUB, DESCRIPTOR, kind, 0, 13) {
        Ok(d) if d.len() >= if superspeed { 12 } else { 9 } => d,
        Ok(_) => return warn("incomplete hub descriptor"),
        Err(e) => {
            return warn(&format!(
                "can't get hub descriptor, {} ({})",
                libusb_name(&e),
                file_error(&e)
            ));
        }
    };
    let page = &mut view.page;
    let c = word(&d, 3);
    say!(page, "Hub Descriptor:");
    say!(page, "  bLength             {:3}", d[0]);
    say!(page, "  bDescriptorType     {:3}", d[1]);
    say!(page, "  nNbrPorts           {:3}", d[2]);
    say!(page, "  wHubCharacteristic 0x{c:04x}");
    let switching = [
        "Ganged power switching",
        "Per-port power switching",
        "No power switching (usb 1.0)",
    ];
    say!(page, "    {}", switching[usize::from(c & 3).min(2)]);
    page.bits(4, c.into(), &[(2, "Compound device")]);
    let protection = [
        "Ganged overcurrent protection",
        "Per-port overcurrent protection",
        "No overcurrent protection",
    ];
    say!(page, "    {}", protection[usize::from(c >> 3 & 3).min(2)]);
    if !superspeed {
        // Only a hub with a transaction translator has a think time.
        if view.device.descriptors[6] > 0 {
            say!(page, "    TT think time {} FS bits", 8 * ((c >> 5 & 3) + 1));
        }
        page.bits(4, c.into(), &[(7, "Port indicators")]);
    }
    say!(page, "  bPwrOn2PwrGood      {:3} * 2 milli seconds", d[5]);
    // USB 3.2 table 10-3 counts in 4 mA.
    let unit = if superspeed { 4 } else { 1 };
    say!(
        page,
        "  bHubContrCurrent    {:3} milli Ampere",
        u32::from(d[6]) * unit
    );
    // One bit a port and one for the hub itself.
    let bytes = usize::from(d[2]) / 8 + 1;
    let masks = |bytes: &[u8]| hex_list(bytes).trim_start().replace(' ', " 0x");
    if superspeed {
        say!(page, "  bHubDecLat          0.{} micro seconds", d[7]);
        say!(page, "  wHubDelay         {:5} nano seconds", word(&d, 8));
        say!(
            page,
            "  DeviceRemovable    0x{}",
            masks(&d[10..d.len().min(10 + bytes)])
        );
    } else {
        let mask = &d[7..];
        let (removable, power) = mask.split_at(bytes.min(mask.len()));
        say!(page, "  DeviceRemovable    0x{}", masks(removable));
        say!(
            page,
            "  PortPwrCtrlMask    0x{}",
            masks(&power[..bytes.min(power.len())])
        );
    }
    say!(page, " Hub Port Status:");
    for port in 1..=u16::from(d[2]) {
        let (value, length) = if extended { (2, 8) } else { (0, 4) };
        let s = match view.control.read(PORT, STATUS, value, port, length) {
            Ok(s) if s.len() == length => s,
            Ok(_) => return,
            Err(e) => {
                let code = e.raw_os_error().unwrap_or(0);
                return warn(&format!(
                    "cannot read port {port} status, {} ({code})",
                    file_error(&e)
                ));
            }
        };
        let (status, change) = (word(&s, 0), word(&s, 2));
        let words = port_words(status, change, superspeed);
        say!(
            view.page,
            "   Port {port}: {change:04x}.{status:04x}{words}"
        );
        if extended && status & 1 != 0 {
            let (low, high) = (word(&s, 4), word(&s, 6));
            say!(view.page, "     Ext Status: {high:04x}.{low:04x}");
            for (side, shift) in [("RX", 0), ("TX", 4)] {
                let id = low >> shift & 15;
                let lanes = (low >> (8 + shift) & 15) + 1;
                say!(
                    view.page,
                    "       {side} Speed Attribute ID: {id} Lanes: {lanes}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::port_words;

    // Ports of mock hubs that Debian's lsusb 018 described.
    #[test]
    fn port_status_words_follow_the_speed_of_the_hub() {
        for (status, change, superspeed, words) in [
            (0x0303, 0, false, " lowspeed power enable connect"),
            (0x0103, 1, false, " C_CONNECT power enable connect"),
            (0x0100, 0, false, " power"),
            (
                0x0203,
                0x40,
                true,
                " C_LINK_STATE 5Gbps power U0 enable connect",
            ),
            (0x02a0, 0, true, " 5Gbps power Rx.Detect"),
            (0x0263, 8, true, " C_OC 5Gbps power suspend enable connect"),
            (0x038c, 0x1000, true, " 5Gbps power oc"),
            (0x0a03, 0, true, " Unknown Speed power U0 enable connect"),
        ] {
            assert_eq!(
                port_words(status, change, superspeed),
                words,
                "{status:04x}"
            );
        }
    }
}
