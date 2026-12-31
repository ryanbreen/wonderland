//! The names of the file formats: a format is a layout, and a processor if it has one.
use crate::{Elf, Layout};

#[derive(Clone, Copy)]
pub struct Target {
    pub name: &'static str,
    pub layout: Layout,
    /// e_machine, or zero for a format that holds the files of any processor.
    pub machine: u16,
}
const fn target(name: &'static str, wide: bool, little: bool, machine: u16) -> Target {
    let layout = Layout { wide, little };
    Target {
        name,
        layout,
        machine,
    }
}
/// The format of 64 bits and low bytes first that names no processor.
pub const GENERIC: Target = target("elf64-little", true, true, 0);
pub const ALL: [Target; 14] = [
    target("elf64-littleaarch64", true, true, 183),
    target("elf64-bigaarch64", true, false, 183),
    target("elf32-littleaarch64", false, true, 183),
    target("elf32-bigaarch64", false, false, 183),
    target("elf32-littlearm", false, true, 40),
    target("elf32-bigarm", false, false, 40),
    target("elf64-x86-64", true, true, 62),
    target("elf32-x86-64", false, true, 62),
    target("elf32-i386", false, true, 3),
    target("elf32-iamcu", false, true, 6),
    GENERIC,
    target("elf64-big", true, false, 0),
    target("elf32-little", false, true, 0),
    target("elf32-big", false, false, 0),
];

pub fn named(name: &[u8]) -> Option<Target> {
    ALL.into_iter().find(|t| t.name.as_bytes() == name)
}
/// The machine that a name of `objdump -m` means, and whether it has 64 bits.
pub fn machine(name: &[u8]) -> Option<(u16, bool)> {
    let name = name.to_ascii_lowercase();
    let more = [
        "armv2", "armv2a", "armv3", "armv3m", "armv5", "xscale", "ep9312", "iwmmxt", "iwmmxt2",
    ];
    Some(match &name[..] {
        b"aarch64" | b"aarch64:ilp32" | b"aarch64:llp64" | b"aarch64:armv8-r" => (183, true),
        b"i386" | b"i386:intel" | b"i8086" => (3, false),
        b"iamcu" | b"iamcu:intel" => (6, false),
        b"i386:x86-64" | b"i386:x86-64:intel" | b"i386:x64-32" | b"i386:x64-32:intel" => (62, true),
        name if ARM.iter().chain(&more).any(|a| a.as_bytes() == name) => (40, false),
        _ => return None,
    })
}
/// The format of a file.
pub fn of(e: &Elf) -> Target {
    if e.is_raw() {
        return Target {
            name: "binary",
            layout: e.layout,
            machine: 0,
        };
    }
    let find = |machine| {
        ALL.into_iter()
            .find(|t| t.machine == machine && t.layout == e.layout)
    };
    find(e.machine).or_else(|| find(0)).unwrap_or(GENERIC)
}
/// Whether a name means any processor's files of a layout.
pub fn generic(name: &[u8], layout: Layout) -> bool {
    named(name).is_some_and(|t| t.machine == 0 && t.layout == layout)
}
/// The machine that a file has in another format, if the file can take that format. One for
/// the files of any processor changes only the class, and the machine stays unless it has no
/// files of that class.
pub fn converted(e: &Elf, to: Target) -> Option<u16> {
    let held = |t: Target| t.machine == e.machine && t.layout == to.layout;
    match (e.machine, to.machine) {
        (from, 0) if e.layout == to.layout || ALL.into_iter().any(held) => Some(from),
        (_, 0) => Some(0),
        (0 | 3, 62) | (0 | 62, 3) => Some(to.machine),
        (from, machine) => (from == 0 || from == machine).then_some(machine),
    }
}

/// Tag_CPU_arch of the Arm build attributes, from zero (ABI addenda, "Build Attributes").
const ARM: [&str; 23] = [
    "arm",
    "armv4",
    "armv4t",
    "armv5t",
    "armv5te",
    "armv5tej",
    "armv6",
    "armv6kz",
    "armv6t2",
    "armv6k",
    "armv7",
    "armv6-m",
    "armv6s-m",
    "armv7e-m",
    "armv8-a",
    "armv8-r",
    "armv8-m.base",
    "armv8-m.main",
    "armv8.1-a",
    "armv8.2-a",
    "armv8.3-a",
    "armv8.1-m.main",
    "armv9-a",
];
/// The name of the processor that a file is for.
pub fn architecture(e: &Elf) -> &'static str {
    match (e.machine, e.layout.wide) {
        (183, true) => "aarch64",
        (183, false) => "aarch64:ilp32",
        (62, true) => "i386:x86-64",
        (62, false) => "i386:x64-32",
        (3, _) => "i386",
        (6, _) => "iamcu",
        (40, _) => crate::attributes::read(e)
            .iter()
            .find(|a| a.tag == 6)
            .and_then(|a| ARM.get(a.number as usize))
            .copied()
            .unwrap_or("arm"),
        _ => "UNKNOWN!",
    }
}
/// Whether objcopy can mark an imported file as one for a processor by this name.
pub fn takes(machine: u16, name: &[u8]) -> bool {
    match machine {
        3 | 6 => matches!(name, b"i386" | b"iamcu"),
        62 => matches!(name, b"i386" | b"i386:x86-64" | b"x86-64" | b"i386:x64-32"),
        40 => name.starts_with(b"arm"),
        _ => name.starts_with(b"aarch64"),
    }
}

/// The list that --info writes: each format, its byte orders, and its processors.
pub fn info() -> String {
    let mut text = String::new();
    let processors = |machine| match machine {
        183 => "  aarch64\n",
        40 => "  arm\n",
        3 | 62 => "  i386\n",
        6 => "  iamcu\n",
        _ => "  aarch64\n  arm\n  i386\n  iamcu\n",
    };
    for t in ALL {
        let order = if t.layout.little { "little" } else { "big" };
        text += &format!(
            "{}\n (header {order} endian, data {order} endian)\n{}",
            t.name,
            processors(t.machine)
        );
    }
    let order = " (header endianness unknown, data endianness unknown)\n";
    text + "binary\n" + order + processors(0)
}

#[test]
fn a_file_of_another_processor_has_a_generic_format() {
    let mut b = vec![0; 52];
    b[..7].copy_from_slice(b"\x7fELF\x01\x02\x01");
    let l = Layout::of(&b).unwrap();
    l.put_word(&mut b, 20, 1);
    l.put_half(&mut b, 18, 8);
    l.put_half(&mut b, 40, 52);
    assert_eq!(of(&Elf::parse(&b).unwrap()).name, "elf32-big");
    l.put_half(&mut b, 18, 40);
    assert_eq!(of(&Elf::parse(&b).unwrap()).name, "elf32-bigarm");
}
