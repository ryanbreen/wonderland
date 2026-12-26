//! Smaller device classes: communications (CDC 1.2 and its subclasses),
//! smart card readers (CCID 1.1), and firmware updates (DFU 1.1).
use crate::{
    descriptors::{word, View},
    page::{hex_list, say, Bits, Fields, Page},
};

/// A CDC functional descriptor, by its subtype at offset 2.
pub fn communications(view: &mut View, d: &[u8]) {
    let page = &mut view.page;
    let kind = d.get(2).copied().unwrap_or(0xff);
    let (name, fits) = match kind {
        0 => ("Header", d.len() == 5),
        1 => ("Call Management", d.len() == 5),
        2 => ("ACM", d.len() == 4),
        6 => ("Union", d.len() >= 5),
        7 => ("Country Selection", d.len() >= 6 && d.len() % 2 == 0),
        8 => ("Telephone Operations", d.len() == 4),
        0x0a => ("Network Channel Terminal", d.len() == 7),
        0x0f => ("Ethernet", d.len() == 13),
        0x11 => ("WHCM version", d.len() == 5),
        0x12 => ("MDLM", d.len() == 21),
        0x13 => ("MDLM detail", d.len() >= 5),
        0x14 => ("Device Management", d.len() == 7),
        0x15 => ("OBEX", d.len() == 5),
        0x16 => ("Command Set", d.len() == 22),
        0x1a => ("NCM", d.len() == 6),
        0x1b => ("MBIM", d.len() == 12),
        0x1c => ("MBIM Extended", d.len() == 8),
        _ => return page.raw(6, "UNRECOGNIZED CDC: ", d),
    };
    if !fits {
        return page.raw(6, &format!("INVALID CDC ({name}): "), d);
    }
    let capabilities = |page: &mut Page, value: u8, bits: &Bits| {
        page.hex(8, 21, "bmCapabilities", 2, value.into());
        page.bits(10, value.into(), bits);
    };
    let network = |page: &mut Page, value: u8, bits: &Bits| {
        page.hex(8, 22, "bmNetworkCapabilities", 2, value.into());
        page.bits(10, value.into(), bits);
    };
    let heading = match kind {
        7 | 0x0a => name.to_owned(),
        8 => "CDC Telephone operations".to_owned(),
        0x11 => "CDC WHCM".to_owned(),
        _ => format!("CDC {name}"),
    };
    say!(page, "      {heading}:");
    match kind {
        0 => page.bcd(8, 25, "bcdCDC", word(d, 3)),
        1 => {
            capabilities(
                page,
                d[3],
                &[(0, "call management"), (1, "use DataInterface")],
            );
            page.num(8, "bDataInterface", d[4]);
        }
        2 => capabilities(
            page,
            d[3],
            &[
                (3, "connection notifications"),
                (2, "sends break"),
                (1, "line coding and serial state"),
                (0, "get/set/clear comm features"),
            ],
        ),
        6 => {
            page.num(8, "bMasterInterface", d[3]);
            let more: String = d[5..].iter().map(|n| format!("{n} ")).collect();
            say!(page, "        bSlaveInterface     {:5} {more}", d[4]);
        }
        7 => {
            text(view, 28, "iCountryCodeRelDate", d[3]);
            for code in d[4..].chunks_exact(2) {
                view.page
                    .hex(8, 22, "wCountryCode", 4, word(code, 0).into());
            }
        }
        8 => capabilities(
            page,
            d[3],
            &[
                (2, "computer centric mode"),
                (1, "standalone mode"),
                (0, "simple mode"),
            ],
        ),
        0x0a => {
            page.wide(8, 27, "bEntityId", d[3].into());
            text(view, 27, "iName", d[4]);
            view.page.wide(8, 27, "bChannelIndex", d[5].into());
            view.page.wide(8, 27, "bPhysicalInterface", d[6].into());
        }
        0x0f => {
            text(view, 34, "iMacAddress", d[3]);
            let page = &mut view.page;
            let statistics = u32::from_le_bytes([d[4], d[5], d[6], d[7]]);
            page.hex(8, 24, "bmEthernetStatistics", 8, statistics.into());
            page.wide(8, 34, "wMaxSegmentSize", word(d, 8).into());
            page.hex(8, 28, "wNumberMCFilters", 4, word(d, 10).into());
            page.wide(8, 34, "bNumberPowerFilters", d[12].into());
        }
        0x11 | 0x15 => page.bcd(8, 25, "bcdVersion", word(d, 3)),
        0x12 => {
            page.bcd(8, 25, "bcdCDC", word(d, 3));
            say!(
                page,
                "        bGUID               {}",
                Fields(&d[5..]).guid().unwrap_or_default()
            );
        }
        0x13 => {
            say!(page, "        bGuidDescriptorType  {:02x}", d[3]);
            say!(page, "        bDetailData         {}", hex_list(&d[4..]));
        }
        0x14 => {
            page.bcd(8, 25, "bcdVersion", word(d, 3));
            say!(page, "        wMaxCommand          {}", word(d, 5));
        }
        0x16 => {
            page.bcd(8, 25, "bcdVersion", word(d, 3));
            text(view, 25, "iCommandSet", d[5]);
            let guid = Fields(&d[6..]).guid().unwrap_or_default();
            say!(view.page, "        bGUID                {guid}");
        }
        0x1a => {
            page.bcd(8, 25, "bcdNcmVersion", word(d, 3));
            let bits = [
                (5, "8-byte ntb input size"),
                (4, "crc mode"),
                (3, "max datagram size"),
                (2, "encapsulated commands"),
                (1, "net address"),
                (0, "packet filter"),
            ];
            network(page, d[5], &bits);
        }
        0x1b => {
            page.bcd(8, 25, "bcdMBIMVersion", word(d, 3));
            say!(page, "        wMaxControlMessage   {}", word(d, 5));
            say!(page, "        bNumberFilters       {}", d[7]);
            say!(page, "        bMaxFilterSize       {}", d[8]);
            say!(page, "        wMaxSegmentSize      {}", word(d, 9));
            network(
                page,
                d[11],
                &[(5, "8-byte ntb input size"), (3, "max datagram size")],
            );
        }
        _ => {
            page.bcd(8, 37, "bcdMBIMExtendedVersion", word(d, 3));
            page.wide(8, 37, "bMaxOutstandingCommandMessages", d[5].into());
            page.wide(8, 37, "wMTU", word(d, 6).into());
        }
    }
}

/// A string that these descriptors must have: 0 shows as unknown.
fn text(view: &mut View, width: usize, label: &str, index: u8) {
    if index == 0 && view.control.is_open() {
        return view.page.string(8, width, label, 0, b"(??)");
    }
    view.text(8, width, label, index);
}

/// `label  7  5.0V 3.0V`: a value, then the word of each bit.
fn set(value: u32, words: &[&str]) -> String {
    let on = words
        .iter()
        .enumerate()
        .filter(|(i, _)| value >> i & 1 != 0);
    on.map(|(_, w)| format!(" {w}")).collect()
}

/// CCID 1.1 table 5.1-1.
pub fn smart_card(page: &mut Page, d: &[u8]) {
    if d.len() < 54 {
        return page.too_short();
    }
    let long = |i: usize| u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
    say!(page, "      ChipCard Interface Descriptor:");
    page.num(8, "bLength", d[0]);
    page.num(8, "bDescriptorType", d[1]);
    page.bcd(8, 25, "bcdCCID", word(d, 2));
    page.num(8, "nMaxSlotIndex", d[4]);
    say!(
        page,
        "        bVoltageSupport     {:5} {} ",
        d[5],
        set(d[5].into(), &["5.0V", "3.0V", "1.8V"])
    );
    let protocols = long(6);
    let odd = if protocols & !3 != 0 {
        " (Invalid values detected)"
    } else {
        ""
    };
    say!(
        page,
        "        dwProtocols         {protocols:5} {}{odd}",
        set(protocols, &["T=0", "T=1"])
    );
    page.num(8, "dwDefaultClock", long(10));
    page.num(8, "dwMaxiumumClock", long(14));
    page.num(8, "bNumClockSupported", d[18]);
    page.named(8, "dwDataRate", long(19), "bps");
    page.named(8, "dwMaxDataRate", long(23), "bps");
    page.num(8, "bNumDataRatesSupp.", d[27]);
    page.num(8, "dwMaxIFSD", long(28));
    let sync = long(32);
    say!(
        page,
        "        dwSyncProtocols  {sync:08X} {}",
        set(sync, &["2-wire", "3-wire", "I2C"])
    );
    let mechanical = long(36);
    let motions = set(mechanical, &["accept", "eject", "capture", "lock"]);
    say!(page, "        dwMechanical     {mechanical:08X} {motions}");
    features(page, long(40));
    page.num(8, "dwMaxCCIDMsgLen", long(44));
    for (label, value) in [("bClassGetResponse", d[48]), ("bClassEnvelope", d[49])] {
        let shown = if value == 0xff {
            "echo".to_owned()
        } else {
            format!("  {value:02x}")
        };
        say!(page, "        {label:21}{shown}");
    }
    match word(d, 50) {
        0 => say!(page, "        wlcdLayout           none"),
        size => say!(
            page,
            "        wlcdLayout           {} cols {} lines",
            size & 0xff,
            size >> 8
        ),
    }
    let pin = set(d[52].into(), &["verification", "modification"]);
    say!(page, "        bPINSupport         {:5} {pin}", d[52]);
    page.num(8, "bMaxCCIDBusySlots", d[53]);
}

fn features(page: &mut Page, f: u32) {
    say!(page, "        dwFeatures       {f:08X}");
    let automatic = [
        (1, "Auto configuration based on ATR"),
        (2, "Auto activation on insert"),
        (3, "Auto voltage selection"),
        (4, "Auto clock change"),
        (5, "Auto baud rate change"),
    ];
    page.bits(10, f.into(), &automatic);
    match f >> 6 & 3 {
        1 => say!(page, "          Auto parameter negotiation made by CCID"),
        2 => say!(page, "          Auto PPS made by CCID"),
        3 => say!(page, "        WARNING: conflicting negotiation features"),
        _ => {}
    }
    let protocol = [
        (8, "CCID can set ICC in clock stop mode"),
        (9, "NAD value other than 0x00 accepted (T=1)"),
        (10, "Auto IFSD exchange (T=1)"),
    ];
    page.bits(10, f.into(), &protocol);
    match f >> 16 & 7 {
        0 => say!(page, "          Character level exchange"),
        1 => say!(page, "          TPDU level exchange"),
        2 => say!(page, "          Short APDU level exchange"),
        4 => say!(page, "          Short and extended APDU level exchange"),
        _ => say!(page, "        WARNING: conflicting exchange levels"),
    }
    page.bits(
        10,
        f.into(),
        &[(20, "USB wakeup on ICC insertion and removal")],
    );
}

/// DFU 1.1 table 4.2. Version 1.0 has no release number.
pub fn firmware(page: &mut Page, d: &[u8]) {
    if d.len() < 7 {
        page.too_short();
        return page.unrecognized(6, d);
    }
    say!(page, "      Device Firmware Upgrade Interface Descriptor:");
    page.wide(8, 37, "bLength", d[0].into());
    page.wide(8, 37, "bDescriptorType", d[1].into());
    page.wide(8, 37, "bmAttributes", d[2].into());
    if d[2] & 0xf0 != 0 {
        say!(page, "          (unknown attributes!)");
    }
    let pick = |bit: u8, on, off| if d[2] >> bit & 1 != 0 { on } else { off };
    say!(
        page,
        "          {}",
        pick(3, "Will Detach", "Will Not Detach")
    );
    say!(
        page,
        "          Manifestation {}",
        pick(2, "Tolerant", "Intolerant")
    );
    say!(
        page,
        "          Upload {}",
        pick(1, "Supported", "Unsupported")
    );
    say!(
        page,
        "          Download {}",
        pick(0, "Supported", "Unsupported")
    );
    page.named_wide(8, 37, "wDetachTimeout", word(d, 3).into(), "milliseconds");
    page.named_wide(8, 37, "wTransferSize", word(d, 5).into(), "bytes");
    if d.len() >= 9 {
        page.bcd(8, 36, "bcdDFUVersion", word(d, 7));
    }
}
