//! What the running machine's firmware and hypervisor say about it: the
//! processor sockets in the SMBIOS tables (DMTF DSP0134, 6.1.2, 7.2, and
//! 7.5), and the hypervisor CPUID names. Only the administrator may read the
//! tables.
use std::{fs, path::Path};

const TABLES: &str = "/sys/firmware/dmi/tables/DMI";
const PPTT: &str = "/sys/firmware/acpi/tables/PPTT";

#[derive(Debug, Default, PartialEq)]
pub struct Firmware {
    pub vendor: Vec<u8>,
    pub name: Vec<u8>,
    pub family: u16,
    pub sockets: usize,
    /// VirtualBox, by its maker's name.
    pub innotek: bool,
}

pub fn read() -> Option<Firmware> {
    Some(parse(&fs::read(TABLES).ok()?))
}

/// Whether ACPI describes the processors' topology, so that a package in
/// sysfs is a socket. An Arm kernel without it calls each cluster a package.
pub fn has_topology() -> bool {
    Path::new(PPTT).exists()
}

/// The first processor's record, and how many there are, up to a record that
/// makes no sense.
fn parse(mut data: &[u8]) -> Firmware {
    let mut found = Firmware::default();
    while let [kind, length, _, _, ..] = *data {
        let Some(formatted) = data.get(..length.into()).filter(|f| f.len() >= 4) else {
            break;
        };
        let rest = &data[length.into()..];
        // The strings end at an empty one. No strings at all is two zeros.
        let Some(end) = rest.windows(2).position(|pair| pair == [0, 0]) else {
            break;
        };
        let string = |offset: usize| {
            let index = formatted.get(offset).copied().unwrap_or(0);
            let mut strings = rest[..end].split(|&b| b == 0);
            usize::from(index)
                .checked_sub(1)
                .and_then(|n| strings.nth(n))
                .unwrap_or_default()
        };
        let word = |offset: usize| {
            formatted
                .get(offset..offset + 2)
                .map_or(0, |w| u16::from_le_bytes([w[0], w[1]]))
        };
        match kind {
            0 | 1 => found.innotek |= string(4) == b"innotek GmbH",
            4 => {
                found.sockets += 1;
                if found.sockets == 1 {
                    // 254 says that the number is too big for a byte.
                    found.family = match formatted.get(6) {
                        Some(254) => word(0x28),
                        family => family.copied().unwrap_or(0).into(),
                    };
                    found.vendor = string(7).to_vec();
                    let mhz = word(0x14).max(word(0x16));
                    let speed = format!(" CPU @ {}.{}GHz", mhz / 1000, mhz % 1000 / 100);
                    found.name = [string(0x10), b" ", string(0x22), speed.as_bytes()].concat();
                }
            }
            127 => break,
            _ => (),
        }
        data = &rest[end + 2..];
    }
    found
}

/// The hypervisor this system runs under, and whether it had to be changed
/// for it.
pub fn hypervisor(firmware: Option<&Firmware>) -> Option<(&'static str, &'static str)> {
    #[cfg(target_arch = "x86_64")]
    if let Some(vendor) = signature() {
        return Some((vendor, "full"));
    }
    firmware
        .is_some_and(|f| f.innotek)
        .then_some(("Innotek GmbH", "full"))
}

/// Leaf 1 of CPUID keeps the top bit of ECX for hypervisors, and leaf
/// 0x40000000 has the name of the one that sets it (the Linux kernel's
/// Documentation/virt/kvm/x86/cpuid.rst, and the Hypervisor Top Level
/// Functional Specification).
#[cfg(target_arch = "x86_64")]
fn signature() -> Option<&'static str> {
    use bu_sys::cpu::cpuid;
    if cpuid(1, 0).ecx >> 31 == 0 {
        return None;
    }
    let leaf = cpuid(0x4000_0000, 0);
    let name = [leaf.ebx, leaf.ecx, leaf.edx]
        .map(u32::to_le_bytes)
        .concat();
    match name.as_slice() {
        b"KVMKVMKVM\0\0\0" => Some("KVM"),
        b"Microsoft Hv" => Some("Microsoft"),
        b"VMwareVMware" => Some("VMware"),
        b"XenVMMXenVMM" => Some("Xen"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: u8, body: &[u8], strings: &[u8]) -> Vec<u8> {
        [&[kind, body.len() as u8 + 4, 0, 0], body, strings, b"\0"].concat()
    }

    /// The values of lscpu's run as root on tables made to DSP0134's layout.
    #[test]
    fn the_first_socket_names_the_processor() {
        let mut body = vec![0; 0x26];
        (body[2], body[3], body[12], body[30]) = (0xb3, 1, 2, 3);
        body[16..20].copy_from_slice(&[0xa0, 0x0f, 0x60, 0x09]);
        let cpu = record(4, &body, b"Maker\0Test 9000\0Part\0");
        let data = [
            record(1, &[1; 23], b"innotek GmbH\0"),
            cpu.clone(),
            cpu,
            record(127, &[], b"\0"),
        ]
        .concat();
        let expected = Firmware {
            vendor: b"Maker".to_vec(),
            name: b"Test 9000 Part CPU @ 4.0GHz".to_vec(),
            family: 179,
            sockets: 2,
            innotek: true,
        };
        assert_eq!(parse(&data), expected);
        // A record shorter than its header, and one cut short.
        assert_eq!(parse(&[4, 0, 0, 0, 0, 0]), Firmware::default());
        assert_eq!(parse(&data[45..80]), Firmware::default());
    }
}
