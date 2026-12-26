//! The standard descriptors, USB 2.0 chapter 9 and USB 3.2 chapter 9, and
//! which decoder each class descriptor goes to. Type codes, field offsets,
//! and bits below are those of the wire layouts, all little endian.
use crate::{
    audio, bos,
    bus::Device,
    class,
    control::Control,
    hid, hub,
    names::Names,
    page::{say, Page},
    video,
};

/// Descriptor types: class-specific device, interface, and endpoint.
const CS_DEVICE: u8 = 0x21;
const CS_INTERFACE: u8 = 0x24;
const CS_ENDPOINT: u8 = 0x25;

/// One device on its way to the page.
pub struct View<'a> {
    pub page: Page,
    pub names: &'a Names,
    pub control: Control,
    pub device: &'a Device,
}

/// The class, subclass, and protocol of an interface, and its number.
#[derive(Clone, Copy)]
pub struct Function {
    pub class: u8,
    pub sub: u8,
    pub protocol: u8,
    pub number: u8,
}

pub fn word(d: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([d[i], d[i + 1]])
}

/// The device descriptor and what follows it.
pub fn split(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    raw.split_at_checked(18).filter(|(d, _)| d[..2] == [18, 1])
}

// Advance by wTotalLength before checking the children. A bad child
// invalidates this configuration but leaves the next boundary known.
fn configuration<'a>(rest: &mut &'a [u8]) -> Option<Vec<&'a [u8]>> {
    let bytes = std::mem::take(rest);
    let length = usize::from(*bytes.first()?);
    let config = bytes.get(..length)?;
    if length < 9 || config[1] != 2 {
        return None;
    }
    let total = usize::from(word(config, 2));
    let mut descriptors = bytes.get(length..total)?;
    *rest = &bytes[total..];
    let mut parts = vec![config];
    while !descriptors.is_empty() {
        let len = usize::from(descriptors[0]);
        let min = match descriptors.get(1)? {
            1 | 2 => return None,
            4 => 9,
            5 => 7,
            _ => 2,
        };
        if len < min {
            return None;
        }
        parts.push(descriptors.get(..len)?);
        descriptors = &descriptors[len..];
    }
    Some(parts)
}

impl View<'_> {
    /// A line with a string's number and text.
    pub fn text(&mut self, indent: usize, width: usize, label: &str, index: u8) {
        let text = self.control.string(index);
        self.page.string(indent, width, label, index, text);
    }

    /// Everything about a device below its line in the list.
    pub fn dump(&mut self) {
        let device = self.device;
        say!(self.page, "Negotiated speed: {}", device.speed_name());
        let Some((d, mut rest)) = split(&device.descriptors) else {
            return;
        };
        let mut bad = Vec::new();
        let mut configs = Vec::new();
        for index in 0..d[17] {
            match configuration(&mut rest) {
                Some(parts) => configs.push(parts),
                None => bad.push(index),
            }
            if rest.is_empty() {
                break;
            }
        }
        self.device(d);
        // USB On-The-Go describes the device, wherever its bytes are.
        if let Some(otg) = configs.iter().flatten().find(|d| d[1] == 9 && d.len() >= 3) {
            say!(self.page, "OTG Descriptor:");
            self.page.num(2, "bLength", otg[0]);
            self.page.num(2, "bDescriptorType", otg[1]);
            self.page.hex(2, 21, "bmAttributes", 2, otg[2].into());
            let powers = [
                (0, "SRP (Session Request Protocol)"),
                (1, "HNP (Host Negotiation Protocol)"),
            ];
            self.page.bits(4, otg[2].into(), &powers);
        }
        for parts in configs {
            self.configuration(&parts);
        }
        for index in bad {
            warn(&format!(
                "Couldn't get configuration descriptor {index}, some information will be missing"
            ));
        }
        if !self.control.is_open() {
            return;
        }
        let capabilities = bos::dump(self);
        if d[4] == 9 {
            hub::dump(self, capabilities.superspeed_plus);
        }
        self.qualifier();
        self.debug();
        self.status();
    }

    fn class_lines(&mut self, indent: usize, prefix: &str, codes: [u8; 3]) {
        let [class, sub, protocol] = codes;
        let names = self.names;
        self.page
            .named(indent, &format!("{prefix}Class"), class, names.class(class));
        self.page.named(
            indent,
            &format!("{prefix}SubClass"),
            sub,
            names.subclass(class, sub),
        );
        let name = names.protocol(class, sub, protocol);
        self.page
            .named(indent, &format!("{prefix}Protocol"), protocol, name);
    }

    fn device(&mut self, d: &[u8]) {
        let device = self.device;
        say!(self.page, "Device Descriptor:");
        self.page.num(2, "bLength", d[0]);
        self.page.num(2, "bDescriptorType", d[1]);
        self.page.bcd(2, 25, "bcdUSB", word(d, 2));
        self.class_lines(2, "bDevice", [d[4], d[5], d[6]]);
        self.page.num(2, "bMaxPacketSize0", d[7]);
        let title = device.title(self.names);
        for (i, label) in ["idVendor", "idProduct"].into_iter().enumerate() {
            let line = format!("  {label:19}0x{:04x} ", word(d, 8 + 2 * i));
            self.page.out.extend_from_slice(line.as_bytes());
            self.page.out.extend_from_slice(&title[i]);
            self.page.out.push(b'\n');
        }
        self.page.bcd(2, 25, "bcdDevice", word(d, 12));
        for (i, label) in ["iManufacturer", "iProduct", "iSerial"]
            .into_iter()
            .enumerate()
        {
            let text = if d[14 + i] == 0 {
                b""
            } else {
                &device.strings[i][..]
            };
            self.page.string(2, 25, label, d[14 + i], text);
        }
        self.page.num(2, "bNumConfigurations", d[17]);
    }

    fn configuration(&mut self, parts: &[&[u8]]) {
        let d = parts[0];
        say!(self.page, "  Configuration Descriptor:");
        self.page.num(4, "bLength", d[0]);
        self.page.num(4, "bDescriptorType", d[1]);
        self.page.hex(4, 19, "wTotalLength", 4, word(d, 2).into());
        self.page.num(4, "bNumInterfaces", d[4]);
        self.page.num(4, "bConfigurationValue", d[5]);
        self.text(4, 25, "iConfiguration", d[6]);
        self.page.hex(4, 21, "bmAttributes", 2, d[7].into());
        if d[7] & 0x80 == 0 {
            say!(self.page, "      (Missing must-be-set bit!)");
        }
        let power = if d[7] & 0x40 == 0 {
            "(Bus Powered)"
        } else {
            "Self Powered"
        };
        say!(self.page, "      {power}");
        self.page.bits(
            6,
            d[7].into(),
            &[(5, "Remote Wakeup"), (4, "Battery Powered")],
        );
        // USB 3.2 table 9-22 counts in 8 mA, USB 2.0 table 9-10 in 2 mA.
        let unit = if self.device.release() >= 0x300 { 8 } else { 2 };
        say!(
            self.page,
            "    MaxPower            {:5}mA",
            u32::from(d[8]) * unit
        );
        let mut function = None;
        let mut endpoint = None;
        for d in &parts[1..] {
            match (d[1], function) {
                (4, _) => {
                    endpoint = None;
                    function = Some(self.interface(d));
                }
                (5, _) => {
                    self.endpoint(d);
                    endpoint = Some(d[3]);
                }
                (9, _) => {}
                (0x0b, _) if d.len() >= 8 => self.association(d),
                (_, None) => self.page.unrecognized(4, d),
                (_, Some(function)) => match endpoint {
                    None => self.interface_extra(function, d),
                    Some(attributes) => self.endpoint_extra(function, attributes, d),
                },
            }
        }
    }

    fn association(&mut self, d: &[u8]) {
        say!(self.page, "    Interface Association:");
        self.page.num(6, "bLength", d[0]);
        self.page.num(6, "bDescriptorType", d[1]);
        self.page.num(6, "bFirstInterface", d[2]);
        self.page.num(6, "bInterfaceCount", d[3]);
        self.class_lines(6, "bFunction", [d[4], d[5], d[6]]);
        self.text(6, 25, "iFunction", d[7]);
    }

    fn interface(&mut self, d: &[u8]) -> Function {
        say!(self.page, "    Interface Descriptor:");
        self.page.num(6, "bLength", d[0]);
        self.page.num(6, "bDescriptorType", d[1]);
        self.page.num(6, "bInterfaceNumber", d[2]);
        self.page.num(6, "bAlternateSetting", d[3]);
        self.page.num(6, "bNumEndpoints", d[4]);
        self.class_lines(6, "bInterface", [d[5], d[6], d[7]]);
        self.text(6, 25, "iInterface", d[8]);
        Function {
            class: d[5],
            sub: d[6],
            protocol: d[7],
            number: d[2],
        }
    }

    fn interface_extra(&mut self, f: Function, d: &[u8]) {
        match (d[1], f.class, f.sub) {
            (CS_INTERFACE, 1, 1) => audio::control(self, f.protocol, d),
            (CS_INTERFACE, 1, 2) => audio::streaming(self, f.protocol, d),
            (CS_INTERFACE, 1, 3) => audio::midi(self, d),
            (CS_INTERFACE, 2, _) => class::communications(self, d),
            (CS_INTERFACE, 14, 1) => video::control(self, f.protocol, d),
            (CS_INTERFACE, 14, 2) => video::streaming(self, d),
            (CS_DEVICE, 3, _) => hid::dump(self, f.number, d),
            (CS_DEVICE, 11, _) => class::smart_card(&mut self.page, d),
            (CS_DEVICE, 0xfe, 1) => class::firmware(&mut self.page, d),
            _ => self.page.unrecognized(6, d),
        }
    }

    fn endpoint(&mut self, d: &[u8]) {
        let page = &mut self.page;
        let flags = usize::from(d[3]);
        let transfer = ["Control", "Isochronous", "Bulk", "Interrupt"][flags & 3];
        let sync = ["None", "Asynchronous", "Adaptive", "Synchronous"][(flags >> 2) & 3];
        let usage = ["Data", "Feedback", "Implicit feedback Data", "(reserved)"][(flags >> 4) & 3];
        let packet = word(d, 4);
        let times = ["1x", "2x", "3x", "(??)"][usize::from(packet >> 11 & 3)];
        say!(page, "      Endpoint Descriptor:");
        page.num(8, "bLength", d[0]);
        page.num(8, "bDescriptorType", d[1]);
        say!(
            page,
            "        bEndpointAddress     0x{:02x}  {}",
            d[2],
            address(d[2])
        );
        page.num(8, "bmAttributes", d[3]);
        say!(page, "          Transfer Type            {transfer}");
        say!(page, "          Synch Type               {sync}");
        say!(page, "          Usage Type               {usage}");
        say!(
            page,
            "        wMaxPacketSize     0x{packet:04x}  {times} {} bytes",
            packet & 0x7ff
        );
        page.num(8, "bInterval", d[6]);
        // Audio 1.0 table 4-20 adds two fields.
        if d.len() >= 9 {
            page.num(8, "bRefresh", d[7]);
            page.num(8, "bSynchAddress", d[8]);
        }
    }

    fn endpoint_extra(&mut self, f: Function, attributes: u8, d: &[u8]) {
        match (d[1], f.class, f.sub) {
            (0x30, ..) if d.len() >= 6 => {
                // USB 3.2 table 9-26
                self.page.num(8, "bMaxBurst", d[2]);
                match attributes & 3 {
                    2 if d[3] & 0x1f != 0 => {
                        say!(self.page, "        MaxStreams{:15}", 1_u64 << (d[3] & 0x1f));
                    }
                    1 if d[3] & 3 != 0 => self.page.num(8, "Mult", d[3] & 3),
                    _ => {}
                }
            }
            (CS_INTERFACE, 2, _) => class::communications(self, d),
            // USB Attached SCSI names the use of each pipe.
            (CS_INTERFACE, 8, _) if d.len() == 4 => {
                let pipe = match d[2] {
                    1 => "Command pipe",
                    2 => "Status pipe",
                    3 => "Data-in pipe",
                    4 => "Data-out pipe",
                    _ => "Reserved",
                };
                say!(self.page, "        {pipe} (0x{:02x})", d[2]);
            }
            (CS_INTERFACE, ..) => self.page.raw(8, "INTERFACE CLASS: ", d),
            (CS_ENDPOINT, 1, 2) => audio::endpoint(self, f.protocol, d),
            (CS_ENDPOINT, 1, 3) => audio::midi_endpoint(&mut self.page, d),
            (CS_ENDPOINT, 14, 1) => video::endpoint(&mut self.page, d),
            // usbutils 018 prints nothing for the endpoints of other classes.
            (CS_ENDPOINT, ..) => {}
            (CS_DEVICE, 11, _) => class::smart_card(&mut self.page, d),
            (CS_DEVICE, ..) => self.page.raw(8, "DEVICE CLASS: ", d),
            _ => self.page.unrecognized(8, d),
        }
    }

    /// What a high-speed device would be at its other speed, table 9-9.
    fn qualifier(&mut self) {
        if self.device.release() != 0x200 {
            return;
        }
        let Some(d) = self.descriptor(6, 10, "device qualifier") else {
            return;
        };
        say!(self.page, "Device Qualifier (for other device speed):");
        self.page.num(2, "bLength", d[0]);
        self.page.num(2, "bDescriptorType", d[1]);
        self.page.bcd(2, 25, "bcdUSB", word(&d, 2));
        self.class_lines(2, "bDevice", [d[4], d[5], d[6]]);
        self.page.num(2, "bMaxPacketSize0", d[7]);
        self.page.num(2, "bNumConfigurations", d[8]);
    }

    fn debug(&mut self) {
        let Some(d) = self.descriptor(10, 4, "debug descriptor") else {
            return;
        };
        say!(self.page, "Debug descriptor:");
        self.page.num(2, "bLength", d[0]);
        self.page.num(2, "bDescriptorType", d[1]);
        self.page.hex(2, 21, "bDebugInEndpoint", 2, d[2].into());
        self.page.hex(2, 21, "bDebugOutEndpoint", 2, d[3].into());
    }

    /// A whole descriptor that few devices have. A stall means there is none.
    fn descriptor(&mut self, kind: u8, length: usize, what: &str) -> Option<Vec<u8>> {
        use crate::control::{DESCRIPTOR, DEVICE};
        match self
            .control
            .read(DEVICE, DESCRIPTOR, u16::from(kind) << 8, 0, length)
        {
            Ok(d) => (d.len() == length && d[1] == kind).then_some(d),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::BrokenPipe {
                    warn(&format!("can't get {what}: {}", bu_diag::Reason::text(&e)));
                }
                None
            }
        }
    }

    /// GET_STATUS, USB 2.0 figure 9-4 and USB 3.2 figure 9-4.
    fn status(&mut self) {
        use crate::control::{DEVICE, STATUS};
        let status = match self.control.read(DEVICE, STATUS, 0, 0, 2) {
            Ok(s) if s.len() == 2 => word(&s, 0),
            Ok(_) => return,
            Err(e) => {
                let code = e.raw_os_error().unwrap_or(0);
                return warn(&format!(
                    "cannot read device status, {} ({code})",
                    bu_diag::Reason::text(&e)
                ));
            }
        };
        say!(self.page, "Device Status:     0x{status:04x}");
        let power = if status & 1 == 0 {
            "(Bus Powered)"
        } else {
            "Self Powered"
        };
        say!(self.page, "  {power}");
        self.page
            .bits(2, status.into(), &[(1, "Remote Wakeup Enabled")]);
        if self.device.release() >= 0x300 {
            let links = [
                (2, "U1 Enabled"),
                (3, "U2 Enabled"),
                (4, "Latency Tolerance Messaging (LTM) Enabled"),
            ];
            self.page.bits(2, status.into(), &links);
        } else if status & 0x40 != 0 {
            say!(self.page, "  Debug Mode");
        }
    }
}

/// `EP 1 IN` for an endpoint address.
pub fn address(a: u8) -> String {
    format!("EP {} {}", a & 15, if a & 0x80 == 0 { "OUT" } else { "IN" })
}

/// A line on standard error that leaves the exit status alone.
pub fn warn(text: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{text}");
}
