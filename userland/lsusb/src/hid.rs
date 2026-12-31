//! Human interface devices: the HID descriptor (HID 1.11 section 6.2.1) and
//! the items of its reports (section 6.2.2).
use crate::{
    control::{libusb_name, Missing},
    descriptors::{word, View},
    page::{say, Page},
};

pub fn dump(view: &mut View, interface: u8, d: &[u8]) {
    let count = usize::from(d.get(5).copied().unwrap_or(0));
    if d.len() < 6 + 3 * count || d.len() < 6 {
        view.page.too_short();
        return view.page.unrecognized(8, d);
    }
    let page = &mut view.page;
    say!(page, "        HID Device Descriptor:");
    page.num(10, "bLength", d[0]);
    page.num(10, "bDescriptorType", d[1]);
    page.bcd(10, 25, "bcdHID", word(d, 2));
    let country = if d[4] == 0 {
        "Not supported"
    } else {
        "Unknown"
    };
    page.named(10, "bCountryCode", d[4], country);
    page.num(10, "bNumDescriptors", d[5]);
    let reports: Vec<&[u8]> = d[6..].chunks_exact(3).take(count).collect();
    for report in &reports {
        page.named(10, "bDescriptorType", report[0], "(null)");
        page.num(10, "wDescriptorLength", word(report, 1));
    }
    // An older Breenix has no control requests, and its files say so by themselves.
    if view.device.name.is_empty() {
        return;
    }
    for report in reports.iter().filter(|r| r[0] == 0x22) {
        let length = usize::from(word(report, 1));
        let bytes = match view.control.report(interface, length) {
            Ok(bytes) => bytes,
            Err(Missing::Unavailable) => {
                say!(view.page, "          Report Descriptors: ");
                say!(view.page, "            ** UNAVAILABLE **");
                continue;
            }
            Err(Missing::Failed(e)) => {
                let name = libusb_name(&e);
                say!(
                    view.page,
                    "          Warning: can't get report descriptor, {name}"
                );
                continue;
            }
        };
        if bytes.is_empty() {
            say!(
                view.page,
                "          Warning: can't get report descriptor, LIBUSB_SUCCESS / LIBUSB_TRANSFER_COMPLETED"
            );
            continue;
        }
        if bytes.len() < length {
            say!(view.page, "          Warning: incomplete report descriptor");
        }
        say!(
            view.page,
            "          Report Descriptor: (length is {})",
            bytes.len()
        );
        items(&mut view.page, &bytes);
    }
}

/// Each item: a byte with its size, type, and tag, then its value.
fn items(page: &mut Page, mut bytes: &[u8]) {
    while let Some((&head, rest)) = bytes.split_first() {
        let size = [0, 1, 2, 4][usize::from(head & 3)].min(rest.len());
        let (data, after) = rest.split_at(size);
        bytes = after;
        let value = data.iter().rev().fold(0, |v, b| v << 8 | u32::from(*b));
        let (kind, tag) = (head >> 2 & 3, head >> 4);
        let kinds = ["Main  ", "Global", "Local ", "reserved"][usize::from(kind)];
        let name = if (kind, tag) == (1, 0) {
            "Usage Page"
        } else {
            "(null)"
        };
        if data.is_empty() {
            say!(page, "            Item({kinds}): {name}, data=none");
        } else {
            let digits: String = data.iter().map(|b| format!(" 0x{b:02x}")).collect();
            say!(
                page,
                "            Item({kinds}): {name}, data= [{digits} ] {value}"
            );
        }
        let meaning = match (kind, tag) {
            (0, 8 | 9 | 11) => flags(value),
            (0, 10) => vec![collection(value).into()],
            (1, 5) => vec![format!("Unit Exponent: {}", value as u8 as i8)],
            (1, 6) => vec![unit(value)],
            (1, 0) | (2, 0..=2) => vec!["(null)".into()],
            _ => Vec::new(),
        };
        for line in meaning {
            say!(page, "                            {line}");
        }
    }
}

/// The two lines for an input, output, or feature item.
fn flags(value: u32) -> Vec<String> {
    let pick = |bit: u32, on, off| if value >> bit & 1 != 0 { on } else { off };
    vec![
        [
            pick(0, "Constant", "Data"),
            pick(1, "Variable", "Array"),
            pick(2, "Relative", "Absolute"),
            pick(3, "Wrap", "No_Wrap"),
            pick(4, "Non_Linear", "Linear"),
        ]
        .join(" "),
        [
            pick(5, "No_Preferred_State", "Preferred_State"),
            pick(6, "Null_State", "No_Null_Position"),
            pick(7, "Volatile", "Non_Volatile"),
            pick(8, "Buffered Bytes", "Bitfield"),
        ]
        .join(" "),
    ]
}

fn collection(value: u32) -> &'static str {
    match value {
        0 => "Physical",
        1 => "Application",
        2 => "Logical",
        3 => "Report",
        4 => "Named Array",
        5 => "Usage Switch",
        6 => "Usage Modifier",
        0x80..=0xff => "Vendor defined",
        _ => "Reserved for future use.",
    }
}

/// Four bits for the system, then four for the power of each base unit, from
/// -8 to 7.
fn unit(value: u32) -> String {
    let system = value & 15;
    let name = match system {
        0 => "None",
        1 => "SI Linear",
        2 => "SI Rotation",
        3 => "English Linear",
        4 => "English Rotation",
        15 => "Vendor defined",
        _ => "Reserved",
    };
    let bases = match system {
        0 => ["None"; 7],
        1 => [
            "Centimeter",
            "Gram",
            "Seconds",
            "Kelvin",
            "Ampere",
            "Candela",
            "None",
        ],
        2 => [
            "Radians", "Gram", "Seconds", "Kelvin", "Ampere", "Candela", "None",
        ],
        3 => [
            "Inch",
            "Slug",
            "Seconds",
            "Fahrenheit",
            "Ampere",
            "Candela",
            "None",
        ],
        4 => [
            "Degrees",
            "Slug",
            "Seconds",
            "Fahrenheit",
            "Ampere",
            "Candela",
            "None",
        ],
        _ => return format!("System: {name}, Unit: (unknown)"),
    };
    let powers: Vec<String> = bases
        .iter()
        .enumerate()
        .filter_map(|(i, base)| {
            let nibble = (value >> (4 * (i + 1)) & 15) as i32;
            let power = if nibble > 7 { nibble - 16 } else { nibble };
            match power {
                0 => None,
                1 => Some((*base).to_owned()),
                _ => Some(format!("{base}^{power}")),
            }
        })
        .collect();
    let powers = if powers.is_empty() {
        "(None)".into()
    } else {
        powers.join("*")
    };
    format!("System: {name}, Unit: {powers}")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Values that Debian's lsusb 018 printed for a mock keyboard.
    #[test]
    fn units_name_their_system_and_powers() {
        assert_eq!(unit(0), "System: None, Unit: (None)");
        assert_eq!(unit(0x11), "System: SI Linear, Unit: Centimeter");
        assert_eq!(
            unit(0xf014),
            "System: English Rotation, Unit: Degrees*Seconds^-1"
        );
        assert_eq!(unit(0x81), "System: SI Linear, Unit: Centimeter^-8");
        assert_eq!(
            unit(0x0403_0201),
            "System: SI Linear, Unit: Gram^2*Kelvin^3*Candela^4"
        );
        assert_eq!(unit(0x1f), "System: Vendor defined, Unit: (unknown)");
    }

    #[test]
    fn items_print_their_bytes_value_and_meaning() {
        let mut page = Page::default();
        items(
            &mut page,
            &[0x05, 1, 0xa1, 1, 0x81, 3, 0x55, 0xfe, 0xc0, 0x26, 0x3c],
        );
        assert_eq!(
            String::from_utf8(page.out).unwrap(),
            "            Item(Global): Usage Page, data= [ 0x01 ] 1
                            (null)
            Item(Main  ): (null), data= [ 0x01 ] 1
                            Application
            Item(Main  ): (null), data= [ 0x03 ] 3
                            Constant Variable Absolute No_Wrap Linear
                            Preferred_State No_Null_Position Non_Volatile Bitfield
            Item(Global): (null), data= [ 0xfe ] 254
                            Unit Exponent: -2
            Item(Main  ): (null), data=none
            Item(Global): (null), data= [ 0x3c ] 60
"
        );
    }
}
