//! lsusb(8): the USB devices of the system, one line each, as a tree, or
//! with every descriptor decoded.
#![forbid(unsafe_code)]
mod audio;
mod bos;
mod bus;
mod class;
mod control;
mod descriptors;
mod hid;
mod hub;
mod inventory;
mod names;
mod page;
#[cfg(test)]
mod tests;
mod video;

use bu_opt::{Arg::Flag, Spec};
use bus::Device;
use control::Control;
use descriptors::View;
use names::Names;
use page::Page;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Usage: lsusb [-v] [-t] [-s [BUS:][DEVICE]] [-d VENDOR:[PRODUCT]] [-D FILE]
List USB devices by bus and address.
  -v, --verbose            show descriptors, or add IDs to the tree; twice
                           with -t, add the paths of each device
  -s [BUS:][DEVICE]        only this bus and device number, in decimal
  -d VENDOR:[PRODUCT]      only these IDs, in hexadecimal
  -D FILE                  show the descriptors of the device at FILE, such
                           as /dev/bus/usb/001/002
  -t, --tree               show devices below the ports that they are on
  -h, --help               print this help
  -V, --version            print the version
";

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics("lsusb");
    let args: Vec<_> = argv.skip(1).collect();
    let table = [
        Spec::new("tree", Some('t'), Flag),
        Spec::new("version", Some('V'), Flag),
        Spec::new("verbose", Some('v'), Flag),
        Spec::new("help", Some('h'), Flag),
        Spec::short_value("where", 's'),
        Spec::short_value("ids", 'd'),
        Spec::short_value("file", 'D'),
    ];
    let flags = match bu_opt::parse_native(&table, &args, false, |_| false) {
        Ok(p) => p,
        Err(msg) => {
            let line = [b"lsusb: " as &[u8], msg.as_encoded_bytes(), b"\n"].concat();
            let _ = std::io::stderr().lock().write_all(&line);
            return ExitCode::FAILURE;
        }
    };
    let has = |name| flags.options.iter().any(|o| o.name == name);
    // The last of several wins, as in the original.
    let value = |name| {
        let option = flags.options.iter().rfind(|o| o.name == name)?;
        Some(option.value?.to_string_lossy().into_owned())
    };
    if has("version") {
        return diag.report_version(env!("CARGO_PKG_VERSION"), 0);
    }
    if has("help") {
        return diag.report_help(HELP, 0);
    }
    if !flags.operands.is_empty() {
        return diag.error("unexpected operand", 1);
    }
    let mut wanted = Filter::default();
    if let Some(place) = value("where") {
        let (bus, number) = place.split_once(':').unwrap_or(("", &place));
        wanted.bus = part(bus, 10);
        wanted.number = part(number, 10);
    }
    if let Some(ids) = value("ids") {
        let Some((vendor, product)) = ids.split_once(':') else {
            return diag.error("-d needs VENDOR:[PRODUCT]", 1);
        };
        wanted.vendor = part(vendor, 16);
        wanted.product = part(product, 16);
    }
    let root = match env::var_os("BREENIX_BUS_ROOT") {
        Some(root) => PathBuf::from(root),
        None if cfg!(target_os = "macos") => return diag.error("not supported on macOS", 1),
        None if cfg!(target_os = "freebsd") => return diag.error("not supported on FreeBSD", 1),
        None => "/".into(),
    };
    let verbose = flags.options.iter().filter(|o| o.name == "verbose").count();
    let names = Names::read(&root);
    let mut status = 0;
    let result = bu_diag::stdout(|out| {
        let (devices, from_sysfs) = bus::read(&root)?;
        let mut page = Page::default();
        if has("tree") {
            if from_sysfs {
                bus::tree(&mut page, &devices, &names, verbose);
            } else {
                inventory::tree(&mut page, &devices, &names, verbose > 0);
            }
            return out.write_all(&page.out);
        }
        // Breenix describes its devices in files and has no requests.
        let open = |d: &Device| {
            let control = Control::open(&d.node);
            if from_sysfs && !control.is_open() {
                descriptors::warn("Couldn't open device, some information will be missing");
            }
            control
        };
        if let Some(file) = value("file") {
            let Some(device) = at(Path::new(&file), &devices) else {
                descriptors::warn(&format!("Cannot open {file}"));
                status = 1;
                return Ok(());
            };
            page.out.extend_from_slice(b"Device: ");
            page.out.extend_from_slice(&device.id_line(&names));
            return out.write_all(&dump(page, &names, open(device), device).out);
        }
        // An empty list exits 1, as with usbutils 018. An empty tree does not.
        status = 1;
        for device in devices.iter().filter(|d| wanted.takes(d)) {
            status = 0;
            let mut page = Page::default();
            if verbose > 0 {
                page.out.push(b'\n');
            }
            let place = format!("Bus {:03} Device {:03}: ", device.bus, device.number);
            page.out.extend_from_slice(place.as_bytes());
            page.out.extend_from_slice(&device.id_line(&names));
            if verbose > 0 {
                page = dump(page, &names, open(device), device);
            }
            out.write_all(&page.out)?;
        }
        Ok(())
    });
    diag.finish(result, status)
}

/// `page` with everything about `device` added.
fn dump(page: Page, names: &Names, control: Control, device: &Device) -> Page {
    let mut view = View {
        page,
        names,
        control,
        device,
    };
    view.dump();
    view.page
}

/// The device whose node is the file at `path`, through any links.
fn at<'a>(path: &Path, devices: &'a [Device]) -> Option<&'a Device> {
    let real = fs::canonicalize(path).ok()?;
    devices
        .iter()
        .find(|d| fs::canonicalize(&d.node).is_ok_and(|node| node == real))
}

/// Which devices to list. A part that is absent takes any value.
#[derive(Default)]
struct Filter {
    bus: Option<u64>,
    number: Option<u64>,
    vendor: Option<u64>,
    product: Option<u64>,
}

impl Filter {
    fn takes(&self, d: &Device) -> bool {
        let (vendor, product) = d.ids();
        let same = |wanted: Option<u64>, found: u64| wanted.is_none_or(|w| w == found);
        same(self.bus, d.bus.into())
            && same(self.number, d.number.into())
            && same(self.vendor, vendor.into())
            && same(self.product, product.into())
    }
}

/// A number as strtol(3) reads it: what follows the digits does not count,
/// no digits are 0, and a negative number is no choice, as an empty one is.
fn part(text: &str, radix: u32) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    let text = text.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let digits = match digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        Some(rest) if radix == 16 => rest,
        _ => digits,
    };
    let value = digits
        .chars()
        .map_while(|c| c.to_digit(radix))
        .fold(0, |v: u64, d| {
            v.saturating_mul(radix.into()).saturating_add(d.into())
        });
    (!negative || value == 0).then_some(value)
}

#[cfg(test)]
mod numbers {
    use super::part;

    // Each beside usbutils 018.
    #[test]
    fn numbers_read_as_the_original_reads_them() {
        for (text, radix, value) in [
            ("", 10, None),
            ("2", 10, Some(2)),
            ("001", 10, Some(1)),
            (" 2x", 10, Some(2)),
            ("+1", 10, Some(1)),
            ("-1", 10, None),
            ("x", 10, Some(0)),
            ("0x1", 10, Some(0)),
            ("0x46D", 16, Some(0x46d)),
            ("046d", 16, Some(0x46d)),
            ("zz", 16, Some(0)),
        ] {
            assert_eq!(part(text, radix), value, "{text:?}");
        }
    }
}
