//! The Binary Object Store: USB 3.2 section 9.6.2, the Billboard class 1.2.2,
//! and WebUSB. Offsets, codes, and bits are those of the specifications.
use crate::{
    audio,
    control::{DESCRIPTOR, DEVICE, VENDOR},
    descriptors::{warn, word, View},
    page::{say, shown, Fields},
};

#[derive(Default)]
pub struct Capabilities {
    pub superspeed_plus: bool,
}

/// WebUSB's identifier, 3408b638-09a9-47a0-8bfd-a0768815b665, as it is sent.
const WEBUSB: [u8; 16] = [
    0x38, 0xb6, 0x08, 0x34, 0xa9, 0x09, 0xa0, 0x47, 0x8b, 0xfd, 0xa0, 0x76, 0x88, 0x15, 0xb6, 0x65,
];

pub fn dump(view: &mut View) -> Capabilities {
    let mut found = Capabilities::default();
    if view.device.release() < 0x201 {
        return found;
    }
    let read = |n| view.control.read(DEVICE, DESCRIPTOR, 0xf00, 0, n);
    let Ok(head) = read(5) else {
        return found;
    };
    if head.len() < 5 || head[1] != 15 {
        return found;
    }
    let total = usize::from(word(&head, 2));
    let Ok(all) = (if total > 5 { read(total) } else { Ok(head) }) else {
        return found;
    };
    if all.len() < 5 {
        return found;
    }
    let page = &mut view.page;
    say!(page, "Binary Object Store Descriptor:");
    page.num(2, "bLength", all[0]);
    page.num(2, "bDescriptorType", all[1]);
    page.hex(2, 19, "wTotalLength", 4, word(&all, 2).into());
    page.num(2, "bNumDeviceCaps", all[4]);
    let mut rest = &all[5..];
    while let Some(d) = rest.first().and_then(|n| rest.get(..usize::from(*n))) {
        if d.len() < 3 {
            break;
        }
        rest = &rest[d.len()..];
        found.superspeed_plus |= d[1] == 16 && d[2] == 10;
        capability(view, d);
    }
    found
}

fn capability(view: &mut View, d: &[u8]) {
    let (name, shortest) = match (d[1], d[2]) {
        (16, 2) => ("USB 2.0 Extension Device Capability", 7),
        (16, 3) => ("SuperSpeed USB Device Capability", 10),
        (16, 4) => ("Container ID Device Capability", 20),
        (16, 5) => ("Platform Device Capability", 20),
        (16, 10) => ("SuperSpeedPlus USB Device Capability", 16),
        (16, 13) => ("Billboard Capability", 44),
        (16, 15) => ("Billboard Alternate Mode Capability", 8),
        (16, 16) => ("Configuration Summary Device Capability", 3),
        // The capability of wireless USB, which has no devices left, and what
        // is no capability.
        (16, 1) | (..=15 | 17.., _) => return,
        _ => return view.page.unrecognized(2, d),
    };
    let modes = if d[2] == 13 {
        d.get(4).map_or(0, |n| 4 * usize::from(*n))
    } else {
        0
    };
    if d.len() < shortest + modes || (d[2] == 15 && d.len() != 8) {
        return warn(&format!("  Bad {name} descriptor."));
    }
    let page = &mut view.page;
    say!(page, "  {name}:");
    let width = if matches!(d[2], 13 | 15 | 16) { 29 } else { 25 };
    page.wide(4, width, "bLength", d[0].into());
    page.wide(4, width, "bDescriptorType", d[1].into());
    page.wide(4, width, "bDevCapabilityType", d[2].into());
    match d[2] {
        2 => link_power(view, d),
        3 => superspeed(view, d),
        4 => {
            page.num(4, "bReserved", d[3]);
            say!(page, "    ContainerID             {}", identifier(d));
        }
        5 => platform(view, d),
        10 => superspeed_plus(view, d),
        13 => billboard(view, d),
        15 => {
            page.wide(4, 29, "bIndex", d[3].into());
            page.hex(4, 28, "dwAlternateModeVdo", 8, dword(d, 4).into());
        }
        _ => audio::summary(view, &d[3..]),
    }
}

fn dword(d: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])
}

/// The 16 bytes after the reserved byte.
fn identifier(d: &[u8]) -> String {
    Fields(&d[4..]).guid().unwrap_or_default()
}

fn link_power(view: &mut View, d: &[u8]) {
    let page = &mut view.page;
    let a = dword(d, 3);
    page.hex(4, 15, "bmAttributes", 8, a.into());
    let support = match a & 6 {
        0 | 4 => "(Missing must-be-set LPM bit!)",
        2 => "HIRD Link Power Management (LPM) Supported",
        _ => "BESL Link Power Management (LPM) Supported",
    };
    say!(page, "      {support}");
    // The two latencies of the LPM errata, as the reference prints them.
    if a & 6 == 6 && a & 8 != 0 {
        say!(page, "    BESL value    {:5} us ", a & 0xf00);
    }
    if a & 6 == 6 && a & 0x10 != 0 {
        say!(page, "    Deep BESL value    {:5} us ", a & 0xf000);
    }
}

fn superspeed(view: &mut View, d: &[u8]) {
    let page = &mut view.page;
    page.hex(4, 21, "bmAttributes", 2, d[3].into());
    page.bits(
        6,
        d[3].into(),
        &[(1, "Latency Tolerance Messages (LTM) Supported")],
    );
    let speeds = word(d, 4);
    page.hex(4, 19, "wSpeedsSupported", 4, speeds.into());
    let names = [
        "Low Speed (1Mbps)",
        "Full Speed (12Mbps)",
        "High Speed (480Mbps)",
        "SuperSpeed (5Gbps)",
    ];
    for (bit, name) in names.iter().enumerate() {
        if speeds >> bit & 1 != 0 {
            say!(page, "      Device can operate at {name}");
        }
    }
    say!(page, "    bFunctionalitySupport{:4}", d[6]);
    let lowest = names
        .get(usize::from(d[6]))
        .unwrap_or(&"at an unknown speed!");
    say!(
        page,
        "      Lowest fully-functional device speed is {lowest}"
    );
    say!(page, "    bU1DevExitLat       {:5} micro seconds", d[7]);
    say!(
        page,
        "    bU2DevExitLat       {:5} micro seconds",
        word(d, 8)
    );
}

fn superspeed_plus(view: &mut View, d: &[u8]) {
    let page = &mut view.page;
    let a = dword(d, 4);
    let count = (a & 0x1f) + 1;
    page.hex(4, 21, "bmAttributes", 8, a.into());
    say!(page, "      Sublink Speed Attribute count {count}");
    say!(page, "      Sublink Speed ID count {}", (a >> 5 & 15) + 1);
    let least = word(d, 8);
    page.hex(4, 24, "wFunctionalitySupport", 4, least.into());
    say!(
        page,
        "      Min functional Speed Attribute ID: {}",
        least & 15
    );
    say!(page, "      Min functional RX lanes: {}", least >> 8 & 15);
    say!(page, "      Min functional TX lanes: {}", least >> 12);
    for (i, attribute) in d[12..].chunks_exact(4).take(count as usize).enumerate() {
        let s = dword(attribute, 0);
        page.hex(4, 24, &format!("bmSublinkSpeedAttr[{i}]"), 8, s.into());
        say!(
            page,
            "      Speed Attribute ID: {} {}{} {} {} SuperSpeed{}",
            s & 15,
            s >> 16,
            [" b/s", "Kb/s", "Mb/s", "Gb/s"][(s >> 4 & 3) as usize],
            if s & 0x40 == 0 {
                "Symmetric"
            } else {
                "Asymmetric"
            },
            if s & 0x80 == 0 { "RX" } else { "TX" },
            if s & 0x4000 == 0 { "" } else { "Plus" }
        );
    }
}

fn platform(view: &mut View, d: &[u8]) {
    let page = &mut view.page;
    page.num(4, "bReserved", d[3]);
    say!(page, "    PlatformCapabilityUUID    {}", identifier(d));
    if d[4..20] != WEBUSB || d.len() < 24 {
        for (i, byte) in d[20..].iter().enumerate() {
            say!(page, "    CapabilityData[{i}]    0x{byte:02x}");
        }
        return;
    }
    let version = word(d, 20);
    say!(page, "      WebUSB:");
    say!(
        page,
        "        bcdVersion   {:2x}.{:02x}",
        version >> 8,
        version & 0xff
    );
    say!(page, "        bVendorCode  {:5}", d[22]);
    page.string(8, 18, "iLandingPage", d[23], b"");
    if d[23] == 0 {
        return;
    }
    // WebUSB 1.0 section 4: GET_URL is index 2, and the first byte of the
    // answer after its header is the scheme.
    let Ok(url) = view.control.read(VENDOR, d[22], d[23].into(), 2, 255) else {
        return;
    };
    if url.len() < 3 || url[1] != 3 {
        return;
    }
    let scheme = match url[2] {
        0 => "http://",
        1 => "https://",
        255 => "",
        _ => return warn("Bad URL scheme."),
    };
    page.out.pop();
    page.out.extend_from_slice(scheme.as_bytes());
    let end = url.len().min(usize::from(url[0]).max(3));
    page.out.extend(shown(&url[3..end]));
    page.out.push(b'\n');
}

fn billboard(view: &mut View, d: &[u8]) {
    view.text(4, 29, "iAdditionalInfoURL", d[3]);
    let page = &mut view.page;
    page.wide(4, 29, "bNumberOfAlternateModes", d[4].into());
    page.wide(4, 29, "bPreferredAlternateMode", d[5].into());
    let vconn = word(d, 6);
    let power = match vconn {
        0..=6 => ["1W", "1.5W", "2W", "3W", "4W", "5W", "6W"][usize::from(vconn)],
        _ if vconn & 0x8000 != 0 => "VCONN power not required",
        _ => "reserved",
    };
    page.named_wide(4, 29, "VCONN Power", vconn.into(), power);
    let state = &d[8..40];
    let digits: Vec<String> = state.iter().map(|b| format!("{b:02x}")).collect();
    say!(page, "    bmConfigured                {}", digits.join(" "));
    page.bcd(4, 29, "bcdVersion", word(d, 40));
    page.wide(4, 29, "bAdditionalFailureInfo", d[42].into());
    page.wide(4, 29, "bReserved", d[43].into());
    say!(page, "    Alternate Modes supported by Device Container:");
    for (i, mode) in d[44..].chunks_exact(4).take(d[4].into()).enumerate() {
        // Two bits a mode. The field has room for 128 modes.
        let result = state.get(i / 4).map_or(0, |b| b >> (2 * (i % 4)) & 3);
        let result = [
            "Unspecified Error",
            "Alternate Mode configuration not attempted",
            "Alternate Mode configuration attempted but unsuccessful",
            "Alternate Mode configuration successful",
        ][usize::from(result)];
        say!(view.page, "    Alternate Mode {i} : {result}");
        say!(
            view.page,
            "      {:28}0x{:04X}",
            format!("wSVID[{i}]"),
            word(mode, 0)
        );
        view.page
            .wide(6, 29, &format!("bAlternateMode[{i}]"), mode[2].into());
        view.text(6, 29, &format!("iAlternateModeString[{i}]"), mode[3]);
    }
}

#[cfg(test)]
mod tests {
    use super::WEBUSB;
    use crate::page::guid;

    #[test]
    fn webusb_has_the_identifier_of_its_specification() {
        assert_eq!(guid(&WEBUSB), "{3408b638-09a9-47a0-8bfd-a0768815b665}");
    }
}
