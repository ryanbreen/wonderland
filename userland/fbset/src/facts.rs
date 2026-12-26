//! What a frame buffer device is, for -i. The names are those that Debian's
//! fbset 2.1 prints for each number.
use bu_sys::console::frame::Facts;
use std::fmt::Write;

const VISUALS: [&str; 6] = [
    "MONO01",
    "MONO10",
    "TRUECOLOR",
    "PSEUDOCOLOR",
    "DIRECTCOLOR",
    "STATIC PSEUDOCOLOR",
];

const TEXTS: [&str; 5] = [
    "Monochrome text",
    "CGA/EGA/VGA Color text",
    "S3 MMIO fasttext",
    "MGA Millennium I step 16 text",
    "MGA step 8 text",
];
const PLANES: [&str; 3] = [
    "VGA 16 colors in 4 planes",
    "VGA 16 colors in 1 plane",
    "VGA 256 colors in 4 planes",
];

/// The accelerators, each run of numbers with the first one.
const ACCELERATORS: &[(u32, &[&str])] = &[
    (
        0,
        &[
            "No",
            "Atari Blitter",
            "Amiga Blitter",
            "S3 Trio64",
            "NCR 77C32BLT",
            "S3 ViRGE",
            "ATI Mach64GX",
            "DEC 21030 TGA",
            "ATI Mach64CT",
            "ATI Mach64VT",
            "ATI Mach64GT",
            "Sun Creator/Creator3D",
            "Sun cg6",
            "Sun leo/zx",
            "IMS Twin Turbo",
            "3Dlabs Permedia 2",
            "Matrox MGA2064W (Millennium)",
            "Matrox MGA1064SG (Mystique)",
            "Matrox MGA2164W (Millennium II)",
            "Matrox MGA2164W (Millennium II AGP)",
            "Matrox G100 (Productiva G100)",
            "Matrox G200 (Millennium, Mystique)",
            "Sun cg14",
            "Sun bw2",
            "Sun cg3",
            "Sun tcx",
            "Matrox G400",
            "nVidia RIVA 128",
            "nVidia RIVA TNT",
            "nVidia RIVA TNT2",
            "C&T 6555x",
            "3Dfx Banshee",
            "ATI Rage128 family",
            "CyberPro 2000",
            "CyberPro 2010",
            "CyberPro 5000",
            "SiS 300/630/540",
            "3Dlabs Permedia 3",
            "ATI Radeon family",
            "Intel 810/815",
            "SiS 315/650/740",
            "SiS 330 (Xabre)",
            "Intel 830M/845G/85x/865G",
            "nVidia Arch 10",
            "nVidia Arch 20",
            "nVidia Arch 30",
            "nVidia Arch 40",
            "XGI Volari V3XT, V5, V8",
            "XGI Volari Z7",
            "TI OMAP16xx",
            "Trident TGUI",
            "Trident 3DImage",
            "Trident Blade3D",
            "Trident BladeXP",
        ],
    ),
    (
        90,
        &[
            "NeoMagic NM2070",
            "NeoMagic NM2090",
            "NeoMagic NM2093",
            "NeoMagic NM2097",
            "NeoMagic NM2160",
            "NeoMagic NM2200",
            "NeoMagic NM2230",
            "NeoMagic NM2360",
            "NeoMagic NM2380",
            "PXA3xx",
        ],
    ),
    (
        128,
        &[
            "S3 Savage4",
            "S3 Savage3D",
            "S3 Savage3D-MV",
            "S3 Savage2000",
            "S3 Savage/MX-MV",
            "S3 Savage/MX",
            "S3 Savage/IX-MV",
            "S3 Savage/IX",
            "S3 ProSavage PM133",
            "S3 ProSavage KM133",
            "S3 Twister",
            "S3 TwisterK",
            "S3 Supersavage",
            "S3 ProSavage DDR",
            "S3 ProSavage DDR-K",
        ],
    ),
    (160, &["PKUnity-v3 Unigfx"]),
];

/// The name that `detail` has in `names`, or that it is an unknown `what`.
fn kind_of(names: &[&str], detail: u32, what: &str) -> String {
    match names.get(detail as usize) {
        Some(name) => name.to_string(),
        None => format!("Unknown {what} ({detail})"),
    }
}

fn address(n: u64) -> String {
    match n {
        0 => "0".to_owned(),
        n => format!("{n:#x}"),
    }
}

pub fn text(facts: &Facts) -> String {
    let mut out = "Frame buffer device information:\n".to_owned();
    let mut line = |name: &str, value: String| {
        let _ = writeln!(out, "    {name:<12}: {value}");
    };
    // The name is the driver's, and no control character goes to a terminal.
    let name = String::from_utf8_lossy(&facts.name);
    line("Name", name.replace(|c: char| c.is_control(), "?"));
    line("Address", address(facts.memory.0));
    line("Size", facts.memory.1.to_string());
    let (kind, detail) = (facts.kind, facts.kind_detail);
    match kind {
        0 => line("Type", "PACKED PIXELS".to_owned()),
        1 => line("Type", "PLANES".to_owned()),
        2 => line(
            "Type",
            format!("INTERLEAVED PLANES ({detail} bytes interleave)"),
        ),
        3 => line("Type", kind_of(&TEXTS, detail, "text")),
        4 => line("Type", kind_of(&PLANES, detail, "VGA mode")),
        _ => {
            line("Type", format!("{kind} (UNKNOWN)"));
            line("Type_aux", detail.to_string());
        }
    }
    let visual = VISUALS.get(facts.visual as usize);
    let visual = visual.map(|name| name.to_string());
    line(
        "Visual",
        visual.unwrap_or_else(|| format!("{} (UNKNOWN)", facts.visual)),
    );
    for (name, step) in ["XPanStep", "YPanStep", "YWrapStep"]
        .iter()
        .zip(facts.steps)
    {
        line(name, step.to_string());
    }
    line("LineLength", facts.line.to_string());
    if facts.registers.1 != 0 {
        line("MMIO Address", address(facts.registers.0));
        line("MMIO Size", facts.registers.1.to_string());
    }
    let number = facts.accelerator;
    let mut runs = ACCELERATORS.iter();
    let name = runs.find_map(|(first, names)| {
        let place = number.checked_sub(*first)?;
        names.get(place as usize)
    });
    line(
        "Accelerator",
        name.map_or_else(|| format!("Unknown ({number})"), |name| name.to_string()),
    );
    out
}
