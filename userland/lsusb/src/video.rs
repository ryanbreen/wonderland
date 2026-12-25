//! Video devices: the UVC 1.5 class descriptors, sections 3.7 to 3.10, and
//! the payload formats of its companion documents.
use crate::{
    descriptors::{address, View},
    page::{hex_list, say, Bits, Fields, Page},
};

/// One descriptor being read. A field that is missing ends it.
struct Reader<'a, 'b> {
    page: &'a mut Page,
    fields: Fields<'b>,
    /// The column where decimal values end.
    width: usize,
}

impl Reader<'_, '_> {
    fn num(&mut self, label: &str, size: usize) -> Option<u32> {
        let value = self.fields.int(size)? as u32;
        self.page.wide(8, self.width, label, value);
        Some(value)
    }

    fn nums(&mut self, fields: &[(&str, usize)]) -> Option<()> {
        for (label, size) in fields {
            self.num(label, *size)?;
        }
        Some(())
    }

    /// `label( 0)` and up, one field each.
    fn list(&mut self, label: &str, size: usize, count: u32) -> Option<()> {
        (0..count).try_for_each(|i| self.num(&format!("{label}({i:2})"), size).map(drop))
    }

    fn hex(&mut self, column: usize, label: &str, size: usize) -> Option<u32> {
        let value = self.fields.int(size)?;
        self.page.hex(8, column, label, 2 * size, value);
        Some(value as u32)
    }

    /// A size, then that many bytes of named controls.
    fn controls(&mut self, column: usize, label: &str, size: u32, names: &Bits) -> Option<()> {
        let bytes = self.fields.take(size as usize)?;
        let value = bytes.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b));
        self.page.hex(8, column, label, 8, value);
        self.page.bits(10, value, names);
        Some(())
    }

    fn guid(&mut self, column: usize, label: &str) -> Option<()> {
        let guid = self.fields.guid()?;
        say!(self.page, "        {label:column$}{guid}");
        Some(())
    }
}

/// The three first fields, the body, and what the body left over. A warning
/// about a short descriptor comes ahead of its fields.
fn whole<'v, F>(view: &mut View<'v>, width: usize, name: &str, d: &[u8], body: F)
where
    F: FnOnce(&mut View<'v>, &mut Reader) -> Option<()>,
{
    view.page.wide(8, width, "bLength", d[0].into());
    view.page.wide(8, width, "bDescriptorType", d[1].into());
    view.page
        .named_wide(8, width, "bDescriptorSubtype", d[2].into(), name);
    let mut page = Page::default();
    let mut reader = Reader {
        page: &mut page,
        fields: Fields(&d[3..]),
        width,
    };
    let complete = body(view, &mut reader).is_some();
    let rest = reader.fields.0;
    if !complete {
        view.page.too_short();
    }
    view.page.out.append(&mut page.out);
    if complete {
        view.page.junk(8, rest);
    }
}

const CAMERA: &Bits = &[
    (0, "Scanning Mode"),
    (1, "Auto-Exposure Mode"),
    (2, "Auto-Exposure Priority"),
    (3, "Exposure Time (Absolute)"),
    (4, "Exposure Time (Relative)"),
    (5, "Focus (Absolute)"),
    (6, "Focus (Relative)"),
    (7, "Iris (Absolute)"),
    (8, "Iris (Relative)"),
    (9, "Zoom (Absolute)"),
    (10, "Zoom (Relative)"),
    (11, "PanTilt (Absolute)"),
    (12, "PanTilt (Relative)"),
    (13, "Roll (Absolute)"),
    (14, "Roll (Relative)"),
    (15, "Reserved"),
    (16, "Reserved"),
    (17, "Focus, Auto"),
    (18, "Privacy"),
    (19, "Focus, Simple"),
    (20, "Window"),
    (21, "Region of Interest"),
];

const PROCESSING: &Bits = &[
    (0, "Brightness"),
    (1, "Contrast"),
    (2, "Hue"),
    (3, "Saturation"),
    (4, "Sharpness"),
    (5, "Gamma"),
    (6, "White Balance Temperature"),
    (7, "White Balance Component"),
    (8, "Backlight Compensation"),
    (9, "Gain"),
    (10, "Power Line Frequency"),
    (11, "Hue, Auto"),
    (12, "White Balance Temperature, Auto"),
    (13, "White Balance Component, Auto"),
    (14, "Digital Multiplier"),
    (15, "Digital Multiplier Limit"),
    (16, "Analog Video Standard"),
    (17, "Analog Video Lock Status"),
    (18, "Contrast, Auto"),
];

const ENCODING: &Bits = &[
    (0, "Select Layer"),
    (1, "Profile and Toolset"),
    (2, "Video Resolution"),
    (3, "Minimum Frame Interval"),
    (4, "Slice Mode"),
    (5, "Rate Control Mode"),
    (6, "Average Bit Rate"),
    (7, "CPB Size"),
    (8, "Peak Bit Rate"),
    (9, "Quantization Parameter"),
    (10, "Synchronization and Long-Term Reference Frame"),
    (11, "Long-Term Buffer"),
    (12, "Picture Long-Term Reference"),
    (13, "LTR Validation"),
    (14, "Level IDC"),
    (15, "SEI Message"),
    (16, "QP Range"),
    (17, "Priority ID"),
    (18, "Start or Stop Layer/View"),
    (19, "Error Resiliency"),
];

const STANDARDS: &Bits = &[
    (0, "None"),
    (1, "NTSC - 525/60"),
    (2, "PAL - 625/50"),
    (3, "SECAM - 625/50"),
    (4, "NTSC - 625/50"),
    (5, "PAL - 525/60"),
];

/// Names for the controls that a protocol has. The last ones came with UVC
/// 1.5, which is protocol 1.
fn known(names: &'static Bits, protocol: u8, before: usize) -> &'static Bits {
    if protocol == 0 {
        &names[..before]
    } else {
        names
    }
}

pub fn control(view: &mut View, protocol: u8, d: &[u8]) {
    if d.len() < 4 {
        return view.page.unrecognized(6, d);
    }
    say!(view.page, "      VideoControl Interface Descriptor:");
    let name = match d[2] {
        1 => "(HEADER)",
        2 => "(INPUT_TERMINAL)",
        3 => "(OUTPUT_TERMINAL)",
        4 => "(SELECTOR_UNIT)",
        5 => "(PROCESSING_UNIT)",
        6 => "(EXTENSION_UNIT)",
        7 => "(ENCODING UNIT)",
        _ => "(unknown)",
    };
    whole(view, 25, name, d, |view, r| {
        match d[2] {
            1 => {
                r.page.bcd(8, 25, "bcdUVC", r.fields.u16()?);
                r.hex(19, "wTotalLength", 2)?;
                let clock = f64::from(r.fields.u32()?) / 1e6;
                say!(r.page, "        dwClockFrequency    {clock:12.6}MHz");
                let count = r.num("bInCollection", 1)?;
                r.list("baInterfaceNr", 1, count)?;
            }
            2 | 3 => terminal(view, r, d, protocol)?,
            4 => {
                r.num("bUnitID", 1)?;
                let count = r.num("bNrInPins", 1)?;
                r.list("baSource", 1, count)?;
                string(view, r, "iSelector")?;
            }
            5 => {
                r.nums(&[("bUnitID", 1), ("bSourceID", 1), ("wMaxMultiplier", 2)])?;
                let size = r.num("bControlSize", 1)?;
                r.controls(15, "bmControls", size, known(PROCESSING, protocol, 18))?;
                string(view, r, "iProcessing")?;
                let standards = r.hex(21, "bmVideoStandards", 1)?;
                r.page.bits(10, standards.into(), STANDARDS);
            }
            6 => {
                r.num("bUnitID", 1)?;
                r.guid(26, "guidExtensionCode")?;
                r.num("bNumControls", 1)?;
                let count = r.num("bNrInPins", 1)?;
                r.list("baSourceID", 1, count)?;
                for i in 0..r.num("bControlSize", 1)? {
                    r.hex(21, &format!("bmControls({i:2})"), 1)?;
                }
                string(view, r, "iExtension")?;
            }
            7 => {
                r.nums(&[("bUnitID", 1), ("bSourceID", 1)])?;
                string(view, r, "iEncoding")?;
                let size = r.num("bControlSize", 1)?;
                r.controls(24, "bmControls", size, ENCODING)?;
                r.controls(24, "bmControlsRuntime", size, ENCODING)?;
            }
            _ => {
                say!(
                    r.page,
                    "        Invalid desc subtype:{}",
                    hex_list(r.fields.0)
                );
                r.fields.0 = &[];
            }
        }
        Some(())
    });
}

fn string(view: &mut View, r: &mut Reader, label: &str) -> Option<()> {
    let index = r.fields.u8()?;
    r.page
        .string(8, 25, label, index, view.control.string(index));
    Some(())
}

fn terminal(view: &mut View, r: &mut Reader, d: &[u8], protocol: u8) -> Option<()> {
    r.num("bTerminalID", 1)?;
    let kind = r.fields.u16()?;
    say!(
        r.page,
        "        wTerminalType      0x{kind:04x} {}",
        terminal_name(kind)
    );
    r.num("bAssocTerminal", 1)?;
    if d[2] == 3 {
        r.num("bSourceID", 1)?;
    }
    string(view, r, "iTerminal")?;
    if d[2] == 2 && kind == 0x201 {
        r.width = 31;
        r.nums(&[
            ("wObjectiveFocalLengthMin", 2),
            ("wObjectiveFocalLengthMax", 2),
            ("wOcularFocalLength", 2),
        ])?;
        let size = r.num("bControlSize", 1)?;
        r.controls(21, "bmControls", size, known(CAMERA, protocol, 19))?;
    }
    Some(())
}

fn terminal_name(kind: u16) -> &'static str {
    match kind {
        0x100 => "USB Vendor Specific",
        0x101 => "USB Streaming",
        0x200 => "Input Vendor Specific",
        0x201 => "Camera Sensor",
        0x202 | 0x302 => "Sequential Media",
        0x300 => "Output Vendor Specific",
        0x301 => "Generic Display",
        0x400 => "External Vendor Specific",
        0x401 => "Composite Video",
        0x402 => "S-Video",
        0x403 => "Component Video",
        _ => "",
    }
}

pub fn streaming(view: &mut View, d: &[u8]) {
    if d.len() < 4 {
        return view.page.unrecognized(6, d);
    }
    say!(view.page, "      VideoStreaming Interface Descriptor:");
    let name = match d[2] {
        1 => "(INPUT_HEADER)",
        2 => "(OUTPUT_HEADER)",
        3 => "(STILL_IMAGE_FRAME)",
        4 => "(FORMAT_UNCOMPRESSED)",
        5 => "(FRAME_UNCOMPRESSED)",
        6 => "(FORMAT_MJPEG)",
        7 => "(FRAME_MJPEG)",
        0x0a => "(FORMAT_MPEG2TS)",
        0x0d => "(COLORFORMAT)",
        0x10 => "(FORMAT_FRAME_BASED)",
        0x11 => "(FRAME_FRAME_BASED)",
        0x12 => "(FORMAT_STREAM_BASED)",
        kind => {
            // The rest of this descriptor shares the line of its subtype.
            view.page.wide(8, 37, "bLength", d[0].into());
            view.page.wide(8, 37, "bDescriptorType", d[1].into());
            let rest = hex_list(&d[3..]);
            say!(
                view.page,
                "        {:32}{kind:5}         Invalid desc subtype:{rest}",
                "bDescriptorSubtype"
            );
            return;
        }
    };
    whole(view, 37, name, d, |_, r| match d[2] {
        1 | 2 => header(r, d[2] == 1),
        3 => {
            endpoint_address(r, 33)?;
            for i in 0..r.num("bNumImageSizePatterns", 1)? {
                r.num(&format!("wWidth({i:2})"), 2)?;
                r.num(&format!("wHeight({i:2})"), 2)?;
            }
            let count = r.num("bNumCompressionPatterns", 1)?;
            r.list("bCompression", 1, count)
        }
        4 | 6 | 0x10 => format(r, d[2]),
        5 | 7 => {
            frame(r)?;
            r.nums(&[
                ("dwMaxVideoFrameBufferSize", 4),
                ("dwDefaultFrameInterval", 4),
            ])?;
            let count = r.num("bFrameIntervalType", 1)?;
            intervals(r, count)
        }
        0x11 => {
            frame(r)?;
            r.num("dwDefaultFrameInterval", 4)?;
            let count = r.num("bFrameIntervalType", 1)?;
            r.num("dwBytesPerLine", 4)?;
            intervals(r, count)
        }
        0x0a => {
            r.nums(&[
                ("bFormatIndex", 1),
                ("bDataOffset", 1),
                ("bPacketLength", 1),
                ("bStrideLength", 1),
            ])?;
            if !r.fields.0.is_empty() {
                r.guid(38, "guidStrideFormat")?;
            }
            Some(())
        }
        0x0d => colors(r),
        _ => {
            r.num("bFormatIndex", 1)?;
            r.guid(38, "guidFormat")?;
            r.num("dwPacketLength", 4).map(drop)
        }
    });
}

fn endpoint_address(r: &mut Reader, column: usize) -> Option<()> {
    let endpoint = r.fields.u8()?;
    say!(
        r.page,
        "        {:column$}0x{endpoint:02x}  {}",
        "bEndpointAddress",
        address(endpoint)
    );
    Some(())
}

fn header(r: &mut Reader, input: bool) -> Option<()> {
    let column = if input {
        31
    } else {
        r.width = 33;
        27
    };
    let formats = r.num("bNumFormats", 1)?;
    r.hex(column, "wTotalLength", 2)?;
    endpoint_address(r, column + 2)?;
    if input {
        r.num("bmInfo", 1)?;
    }
    r.num("bTerminalLink", 1)?;
    if input {
        r.nums(&[
            ("bStillCaptureMethod", 1),
            ("bTriggerSupport", 1),
            ("bTriggerUsage", 1),
        ])?;
    }
    let size = r.num("bControlSize", 1)? as usize;
    for i in 0..formats {
        // The first byte holds every control that UVC defines.
        let controls = r.fields.take(size)?;
        let first = controls.first().copied().unwrap_or(0);
        r.page
            .wide(8, r.width, &format!("bmaControls({i:2})"), first.into());
    }
    Some(())
}

fn format(r: &mut Reader, kind: u8) -> Option<()> {
    r.nums(&[("bFormatIndex", 1), ("bNumFrameDescriptors", 1)])?;
    if kind == 6 {
        let flags = r.num("bFlags", 1)?;
        say!(
            r.page,
            "          Fixed-size samples: {}",
            yes(flags & 1 != 0)
        );
    } else {
        r.guid(38, "guidFormat")?;
        r.num("bBitsPerPixel", 1)?;
    }
    r.nums(&[
        ("bDefaultFrameIndex", 1),
        ("bAspectRatioX", 1),
        ("bAspectRatioY", 1),
    ])?;
    let flags = r.hex(33, "bmInterlaceFlags", 1)?;
    say!(
        r.page,
        "          Interlaced stream or variable: {}",
        yes(flags & 1 != 0)
    );
    // Bit 1 set means one field in each frame, and for MJPEG usbutils 018
    // says the opposite of the other formats.
    let one = (flags & 2 != 0) != (kind == 6);
    say!(
        r.page,
        "          Fields per frame: {} fields",
        if one { 1 } else { 2 }
    );
    say!(r.page, "          Field 1 first: {}", yes(flags & 4 != 0));
    let pattern = [
        "Field 1 only",
        "Field 2 only",
        "Regular pattern of fields 1 and 2",
        "Random pattern of fields 1 and 2",
    ][(flags >> 4 & 3) as usize];
    say!(r.page, "          Field pattern: {pattern}");
    r.num("bCopyProtect", 1)?;
    if kind == 0x10 {
        r.width = 35;
        r.num("bVariableSize", 1)?;
    }
    Some(())
}

fn yes(on: bool) -> &'static str {
    if on {
        "Yes"
    } else {
        "No"
    }
}

fn frame(r: &mut Reader) -> Option<()> {
    r.num("bFrameIndex", 1)?;
    let abilities = r.hex(33, "bmCapabilities", 1)?;
    let still = if abilities & 1 != 0 {
        "supported"
    } else {
        "unsupported"
    };
    say!(r.page, "          Still image {still}");
    r.page
        .bits(10, abilities.into(), &[(1, "Fixed frame-rate")]);
    r.nums(&[
        ("wWidth", 2),
        ("wHeight", 2),
        ("dwMinBitRate", 4),
        ("dwMaxBitRate", 4),
    ])
}

/// A list of frame intervals, or a range of them when there is no count.
fn intervals(r: &mut Reader, count: u32) -> Option<()> {
    if count == 0 {
        return r.nums(&[
            ("dwMinFrameInterval", 4),
            ("dwMaxFrameInterval", 4),
            ("dwFrameIntervalStep", 4),
        ]);
    }
    r.list("dwFrameInterval", 4, count)
}

fn colors(r: &mut Reader) -> Option<()> {
    let primaries = [
        "Unspecified",
        "BT.709,sRGB",
        "BT.470-2 (M)",
        "BT.470-2 (B,G)",
        "SMPTE 170M",
        "SMPTE 240M",
    ];
    let transfer = [
        "Unspecified",
        "BT.709",
        "BT.470-2 (M)",
        "BT.470-2 (B,G)",
        "SMPTE 170M",
        "SMPTE 240M",
        "Linear",
        "sRGB",
    ];
    let matrix = [
        "Unspecified",
        "BT.709",
        "FCC",
        "BT.470-2 (B,G)",
        "SMPTE 170M (BT.601)",
        "SMPTE 240M",
    ];
    for (label, names) in [
        ("bColorPrimaries", &primaries[..]),
        ("bTransferCharacteristics", &transfer[..]),
        ("bMatrixCoefficients", &matrix[..]),
    ] {
        let value = r.fields.u8()?;
        let name = names.get(usize::from(value)).unwrap_or(&"Unknown");
        r.page
            .named_wide(8, 37, label, value.into(), &format!("({name})"));
    }
    Some(())
}

pub fn endpoint(page: &mut Page, d: &[u8]) {
    if d.len() < 5 {
        page.too_short();
    }
    say!(page, "        VideoControl Endpoint Descriptor:");
    page.num(10, "bLength", d[0]);
    page.num(10, "bDescriptorType", d[1]);
    if let Some(&kind) = d.get(2) {
        page.named(
            10,
            "bDescriptorSubtype",
            kind,
            if kind == 3 {
                "(EP_INTERRUPT)"
            } else {
                "(Invalid)"
            },
        );
    }
    if d.len() >= 5 {
        page.num(10, "wMaxTransferSize", u16::from_le_bytes([d[3], d[4]]));
    }
}
