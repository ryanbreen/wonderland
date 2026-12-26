//! Audio devices: the class descriptors of USB Audio 1.0, 2.0, and 3.0, and
//! of MIDI 1.0. A table says what a descriptor holds, and one function walks
//! it. The offsets, codes, and bits are those of the specifications; the
//! words are those of usbutils.
use crate::{
    descriptors::{word, View},
    page::{hex_list, say, Bits, Fields},
};

/// One field, or an array of them.
struct Field {
    name: &'static str,
    size: usize,
    show: Show,
    count: Count,
}

enum Show {
    Decimal,
    Hex,
    Release,
    String,
    /// A decimal or hexadecimal value and its name.
    Named(fn(u64) -> &'static str),
    HexNamed(fn(u64) -> &'static str),
    Unit(&'static str),
    /// Set bits by name.
    Bits(&'static Bits),
    /// Two bits for each control, which may be readable and writable.
    Controls(&'static [&'static str]),
}

enum Count {
    One,
    /// As many as an earlier field of the table says.
    By(&'static str),
    /// All that is left but for this many bytes.
    AllBut(usize),
    /// The same, of fields as wide as `bControlSize` says.
    WideAllBut(usize),
}

const fn one(name: &'static str, size: usize, show: Show) -> Field {
    Field {
        name,
        size,
        show,
        count: Count::One,
    }
}

const fn num(name: &'static str) -> Field {
    one(name, 1, Show::Decimal)
}

const fn hex(name: &'static str, size: usize) -> Field {
    one(name, size, Show::Hex)
}

const fn text(name: &'static str) -> Field {
    one(name, 1, Show::String)
}

const fn controls(name: &'static str, size: usize, names: &'static [&'static str]) -> Field {
    one(name, size, Show::Controls(names))
}

const fn array(name: &'static str, size: usize, show: Show, count: Count) -> Field {
    Field {
        name,
        size,
        show,
        count,
    }
}

const PINS: Field = num("bNrInPins");
const SOURCES: Field = array("baSourceID", 1, Show::Decimal, Count::By("bNrInPins"));
const CHANNELS: Field = num("bNrChannels");
const LAYOUT_1: Field = one("wChannelConfig", 2, Show::Bits(CHANNELS_1));
const LAYOUT_2: Field = one("bmChannelConfig", 4, Show::Bits(CHANNELS_2));
const CHANNEL_NAMES: Field = text("iChannelNames");
const TERMINAL: Field = one("wTerminalType", 2, Show::HexNamed(terminal));

const CHANNELS_1: &Bits = &[
    (0, "Left Front (L)"),
    (1, "Right Front (R)"),
    (2, "Center Front (C)"),
    (3, "Low Frequency Enhancement (LFE)"),
    (4, "Left Surround (LS)"),
    (5, "Right Surround (RS)"),
    (6, "Left of Center (LC)"),
    (7, "Right of Center (RC)"),
    (8, "Surround (S)"),
    (9, "Side Left (SL)"),
    (10, "Side Right (SR)"),
    (11, "Top (T)"),
];

const CHANNELS_2: &Bits = &[
    (0, "Front Left (FL)"),
    (1, "Front Right (FR)"),
    (2, "Front Center (FC)"),
    (3, "Low Frequency Effects (LFE)"),
    (4, "Back Left (BL)"),
    (5, "Back Right (BR)"),
    (6, "Front Left of Center (FLC)"),
    (7, "Front Right of Center (FRC)"),
    (8, "Back Center (BC)"),
    (9, "Side Left (SL)"),
    (10, "Side Right (SR)"),
    (11, "Top Center (TC)"),
    (12, "Top Front Left (TFL)"),
    (13, "Top Front Center (TFC)"),
    (14, "Top Front Right (TFR)"),
    (15, "Top Back Left (TBL)"),
    (16, "Top Back Center (TBC)"),
    (17, "Top Back Right (TBR)"),
    (18, "Top Front Left of Center (TFLC)"),
    (19, "Top Front Right of Center (TFRC)"),
    (20, "Left Low Frequency Effects (LLFE)"),
    (21, "Right Low Frequency Effects (RLFE)"),
    (22, "Top Side Left (TSL)"),
    (23, "Top Side Right (TSR)"),
    (24, "Bottom Center (BC)"),
    (25, "Back Left of Center (BLC)"),
    (26, "Back Right of Center (BRC)"),
];

const FEATURES_1: &Bits = &[
    (0, "Mute Control"),
    (1, "Volume Control"),
    (2, "Bass Control"),
    (3, "Mid Control"),
    (4, "Treble Control"),
    (5, "Graphic Equalizer Control"),
    (6, "Automatic Gain Control"),
    (7, "Delay Control"),
    (8, "Bass Boost Control"),
    (9, "Loudness Control"),
    (10, "Input gain Control"),
    (11, "Input gain pad Control"),
    (12, "Phase inverter Control"),
];

const FEATURES_2: &[&str] = &[
    "Mute",
    "Volume",
    "Bass",
    "Mid",
    "Treble",
    "Graphic Equalizer",
    "Automatic Gain",
    "Delay",
    "Bass Boost",
    "Loudness",
    "Input gain",
    "Input gain pad",
    "Phase inverter",
];

const FORMATS: &Bits = &[
    (0, "PCM"),
    (1, "PCM8"),
    (2, "IEEE_FLOAT"),
    (3, "ALAW"),
    (4, "MULAW"),
];

const ALGORITHMS: &Bits = &[
    (0, "Algorithm Undefined."),
    (1, "Beam Forming."),
    (2, "Acoustic Echo Cancellation."),
    (3, "Active Noise Cancellation."),
    (4, "Blind Source Separation."),
    (5, "Noise Suppression/Reduction."),
];

/// Terminal types, from the document of that name.
fn terminal(kind: u64) -> &'static str {
    let names: &[&str] = match kind >> 8 {
        1 => &["USB Undefined", "USB Streaming"],
        2 => &[
            "Input Undefined",
            "Microphone",
            "Desktop Microphone",
            "Personal Microphone",
            "Omni-directional Microphone",
            "Microphone Array",
            "Processing Microphone Array",
        ],
        3 => &[
            "Output Undefined",
            "Speaker",
            "Headphones",
            "Head Mounted Display Audio",
            "Desktop Speaker",
            "Room Speaker",
            "Communication Speaker",
            "Low Frequency Effects Speaker",
        ],
        4 => &[
            "Bidirectional Undefined",
            "Handset",
            "Headset",
            "Speakerphone, no echo reduction",
            "Echo-suppressing speakerphone",
            "Echo-canceling speakerphone",
        ],
        5 => &[
            "Telephony Undefined",
            "Phone line",
            "Telephone",
            "Down Line Phone",
        ],
        6 => &[
            "External Undefined",
            "Analog Connector",
            "Digital Audio Interface",
            "Line Connector",
            "Legacy Audio Connector",
            "SPDIF interface",
            "1394 DA stream",
            "1394 DV stream soundtrack",
        ],
        7 => &[
            "Embedded Undefined",
            "Level Calibration Noise Source",
            "Equalization Noise",
            "CD Player",
            "DAT",
            "DCC",
            "MiniDisc",
            "Analog Tape",
            "Phonograph",
            "VCR Audio",
            "Video Disc Audio",
            "DVD Audio",
            "TV Tuner Audio",
            "Satellite Receiver Audio",
            "Cable Tuner Audio",
            "DSS Audio",
            "Radio Receiver",
            "Radio Transmitter",
            "Multitrack Recorder",
            "Synthesizer",
        ],
        _ => &[],
    };
    if kind == 0x1ff {
        return "USB Vendor Specific";
    }
    names.get(kind as usize & 0xff).copied().unwrap_or("(null)")
}

fn format_tag(tag: u64) -> &'static str {
    let names: &[&str] = match tag >> 12 {
        0 => &[
            "TYPE_I_UNDEFINED",
            "PCM",
            "PCM8",
            "IEEE_FLOAT",
            "ALAW",
            "MULAW",
        ],
        1 => &["TYPE_II_UNDEFINED", "MPEG", "AC-3"],
        2 => &[
            "TYPE_III_UNDEFINED",
            "IEC1937_AC-3",
            "IEC1937_MPEG-1_Layer1",
            "IEC1937_MPEG-Layer2/3/NOEXT",
            "IEC1937_MPEG-2_EXT",
            "IEC1937_MPEG-2_Layer1_LS",
            "IEC1937_MPEG-2_Layer2/3_LS",
        ],
        _ => &[],
    };
    names
        .get(tag as usize & 0xfff)
        .copied()
        .unwrap_or("undefined")
}

fn process_1(kind: u64) -> &'static str {
    let names = [
        "Undefined",
        "Up/Down-mix",
        "Dolby Prologic",
        "3D Stereo Extender",
        "Reverberation",
        "Chorus",
        "Dyn Range Comp",
    ];
    names.get(kind as usize).copied().unwrap_or("")
}

fn process_2(kind: u64) -> &'static str {
    let names = [
        "Undefined",
        "Up/Down-mix",
        "Dolby Prologic",
        "Stereo Extender",
    ];
    names.get(kind as usize).copied().unwrap_or("")
}

fn process_3(kind: u64) -> &'static str {
    let names = [
        "Undefined",
        "Up/Down-mix",
        "Stereo Extender",
        "Multi-Function",
    ];
    names.get(kind as usize).copied().unwrap_or("")
}

fn clock_2(attributes: u64) -> &'static str {
    [
        "External clock ",
        "Internal fixed clock ",
        "Internal variable clock ",
        "Internal programmable clock ",
        "External clock (synchronized to SOF)",
        "Internal fixed clock (synchronized to SOF)",
        "Internal variable clock (synchronized to SOF)",
        "Internal programmable clock (synchronized to SOF)",
    ][attributes as usize & 7]
}

fn clock_3(attributes: u64) -> &'static str {
    [
        "External clock (asynchronous)",
        "Internal clock (asynchronous)",
        "External clock (synchronized to SOF)",
        "Internal clock (synchronized to SOF)",
    ][attributes as usize & 3]
}

fn lock_delay(unit: u64) -> &'static str {
    ["Undefined", "Milliseconds", "Decoded PCM samples"]
        .get(unit as usize)
        .copied()
        .unwrap_or("")
}

/// The fields of a unit or terminal, by the version of the class and the
/// kind of descriptor.
fn control_table(protocol: u8, kind: &str) -> &'static [Field] {
    use Count::{AllBut, By, WideAllBut};
    use Show::{Bits, Controls, Decimal, Hex, HexNamed, Named, Release};
    match (protocol, kind) {
        (0x20, "HEADER") => {
            const {
                &[
                    one("bcdADC", 2, Release),
                    num("bCategory"),
                    hex("wTotalLength", 2),
                    controls("bmControls", 1, &["Latency control"]),
                ]
            }
        }
        (0x30, "HEADER") => {
            const {
                &[
                    num("bCategory"),
                    hex("wTotalLength", 2),
                    controls("bmControls", 4, &["Latency control"]),
                ]
            }
        }
        (_, "HEADER") => {
            const {
                &[
                    one("bcdADC", 2, Release),
                    hex("wTotalLength", 2),
                    num("bInCollection"),
                    array("baInterfaceNr", 1, Decimal, AllBut(0)),
                ]
            }
        }
        (0x20, "INPUT_TERMINAL") => {
            const {
                &[
                    num("bTerminalID"),
                    TERMINAL,
                    num("bAssocTerminal"),
                    num("bCSourceID"),
                    CHANNELS,
                    LAYOUT_2,
                    CHANNEL_NAMES,
                    controls(
                        "bmControls",
                        2,
                        &[
                            "Copy Protect",
                            "Connector",
                            "Overload",
                            "Cluster",
                            "Underflow",
                            "Overflow",
                        ],
                    ),
                    text("iTerminal"),
                ]
            }
        }
        (0x30, "INPUT_TERMINAL") => {
            const {
                &[
                    num("bTerminalID"),
                    TERMINAL,
                    num("bAssocTerminal"),
                    num("bCSourceID"),
                    controls(
                        "bmControls",
                        4,
                        &["Insertion", "Overload", "Underflow", "Overflow"],
                    ),
                    hex("wClusterDescrID", 2),
                    hex("wExTerminalDescrID", 2),
                    hex("wConnectorsDescrID", 2),
                    hex("wTerminalDescrStr", 2),
                ]
            }
        }
        (_, "INPUT_TERMINAL") => {
            const {
                &[
                    num("bTerminalID"),
                    TERMINAL,
                    num("bAssocTerminal"),
                    CHANNELS,
                    LAYOUT_1,
                    CHANNEL_NAMES,
                    text("iTerminal"),
                ]
            }
        }
        (0x20, "OUTPUT_TERMINAL") => {
            const {
                &[
                    num("bTerminalID"),
                    TERMINAL,
                    num("bAssocTerminal"),
                    num("bSourceID"),
                    num("bCSourceID"),
                    controls(
                        "bmControls",
                        2,
                        &[
                            "Copy Protect",
                            "Connector",
                            "Overload",
                            "Underflow",
                            "Overflow",
                        ],
                    ),
                    text("iTerminal"),
                ]
            }
        }
        (0x30, "OUTPUT_TERMINAL") => {
            const {
                &[
                    num("bTerminalID"),
                    TERMINAL,
                    num("bAssocTerminal"),
                    num("bSourceID"),
                    num("bCSourceID"),
                    controls(
                        "bmControls",
                        4,
                        &["Insertion", "Overload", "Underflow", "Overflow"],
                    ),
                    hex("wExTerminalDescrID", 2),
                    hex("wConnectorsDescrID", 2),
                    hex("wTerminalDescrStr", 2),
                ]
            }
        }
        (_, "OUTPUT_TERMINAL") => {
            const {
                &[
                    num("bTerminalID"),
                    TERMINAL,
                    num("bAssocTerminal"),
                    num("bSourceID"),
                    text("iTerminal"),
                ]
            }
        }
        (0x20, "MIXER_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    PINS,
                    SOURCES,
                    CHANNELS,
                    LAYOUT_2,
                    CHANNEL_NAMES,
                    array("bmMixerControls", 1, Hex, AllBut(2)),
                    controls("bmControls", 1, &["Cluster", "Underflow", "Overflow"]),
                    text("iMixer"),
                ]
            }
        }
        (0x30, "MIXER_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    PINS,
                    SOURCES,
                    hex("wClusterDescrID", 2),
                    array("bmMixerControls", 1, Hex, AllBut(6)),
                    controls("bmControls", 4, &["Underflow", "Overflow"]),
                    hex("wMixerDescrStr", 2),
                ]
            }
        }
        (_, "MIXER_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    PINS,
                    SOURCES,
                    CHANNELS,
                    LAYOUT_1,
                    CHANNEL_NAMES,
                    array("bmControls", 1, Hex, AllBut(1)),
                    text("iMixer"),
                ]
            }
        }
        (0x20, "SELECTOR_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    PINS,
                    SOURCES,
                    controls("bmControls", 1, &["Selector"]),
                    text("iSelector"),
                ]
            }
        }
        (0x30, "SELECTOR_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    PINS,
                    SOURCES,
                    controls("bmControls", 4, &["Selector"]),
                    hex("wSelectorDescrStr", 2),
                ]
            }
        }
        (_, "SELECTOR_UNIT") => const { &[num("bUnitID"), PINS, SOURCES, text("iSelector")] },
        (0x20, "FEATURE_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    num("bSourceID"),
                    array("bmaControls", 4, Controls(FEATURES_2), AllBut(1)),
                    text("iFeature"),
                ]
            }
        }
        (0x30, "FEATURE_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    num("bSourceID"),
                    array("bmaControls", 4, Controls(FEATURES_2), AllBut(2)),
                    hex("wFeatureDescrStr", 2),
                ]
            }
        }
        (_, "FEATURE_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    num("bSourceID"),
                    num("bControlSize"),
                    array("bmaControls", 0, Bits(FEATURES_1), WideAllBut(1)),
                    text("iFeature"),
                ]
            }
        }
        (0x30, "EFFECT_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    hex("wEffectType", 2),
                    num("bSourceID"),
                    array("bmaControls", 4, Hex, AllBut(2)),
                    hex("wEffectsDescrStr", 2),
                ]
            }
        }
        (_, "EFFECT_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    hex("wEffectType", 2),
                    num("bSourceID"),
                    array("bmaControls", 4, Hex, AllBut(1)),
                    text("iEffects"),
                ]
            }
        }
        (0x20, "PROCESSING_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    one("wProcessType", 2, HexNamed(process_2)),
                    PINS,
                    SOURCES,
                    CHANNELS,
                    LAYOUT_2,
                    CHANNEL_NAMES,
                    hex("bmControls", 2),
                    text("iProcessing"),
                ]
            }
        }
        (0x30, "PROCESSING_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    one("wProcessType", 2, HexNamed(process_3)),
                    PINS,
                    SOURCES,
                    hex("wProcessingDescrStr", 2),
                ]
            }
        }
        (_, "PROCESSING_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    one("wProcessType", 2, HexNamed(process_1)),
                    PINS,
                    SOURCES,
                    CHANNELS,
                    LAYOUT_1,
                    CHANNEL_NAMES,
                    num("bControlSize"),
                    array("bmControls", 1, Hex, By("bControlSize")),
                    text("iProcessing"),
                ]
            }
        }
        (0x20, "EXTENSION_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    hex("wExtensionCode", 2),
                    PINS,
                    SOURCES,
                    CHANNELS,
                    LAYOUT_2,
                    CHANNEL_NAMES,
                    controls(
                        "bmControls",
                        1,
                        &["Enable", "Cluster", "Underflow", "Overflow"],
                    ),
                    text("iExtension"),
                ]
            }
        }
        (0x30, "EXTENSION_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    hex("wExtensionCode", 2),
                    PINS,
                    SOURCES,
                    hex("wExtensionDescrStr", 2),
                    controls("bmControls", 4, &["Underflow", "Overflow"]),
                    hex("wClusterDescrID", 2),
                ]
            }
        }
        (_, "EXTENSION_UNIT") => {
            const {
                &[
                    num("bUnitID"),
                    hex("wExtensionCode", 2),
                    PINS,
                    SOURCES,
                    CHANNELS,
                    LAYOUT_1,
                    CHANNEL_NAMES,
                    num("bControlSize"),
                    array("bmControls", 1, Hex, By("bControlSize")),
                    text("iExtension"),
                ]
            }
        }
        (0x30, "CLOCK_SOURCE") => {
            const {
                &[
                    num("bClockID"),
                    one("bmAttributes", 1, Named(clock_3)),
                    controls("bmControls", 4, &["Clock Frequency", "Clock Validity"]),
                    num("bReferenceTerminal"),
                    hex("wClockSourceStr", 2),
                ]
            }
        }
        (_, "CLOCK_SOURCE") => {
            const {
                &[
                    num("bClockID"),
                    one("bmAttributes", 1, Named(clock_2)),
                    controls("bmControls", 1, &["Clock Frequency", "Clock Validity"]),
                    num("bAssocTerminal"),
                    text("iClockSource"),
                ]
            }
        }
        (0x30, "CLOCK_SELECTOR") => {
            const {
                &[
                    num("bClockID"),
                    PINS,
                    array("baCSourceID", 1, Decimal, By("bNrInPins")),
                    controls("bmControls", 4, &["Clock Selector"]),
                    hex("wCSelectorDescrStr", 2),
                ]
            }
        }
        (_, "CLOCK_SELECTOR") => {
            const {
                &[
                    num("bClockID"),
                    PINS,
                    array("baCSourceID", 1, Decimal, By("bNrInPins")),
                    controls("bmControls", 1, &["Clock Selector"]),
                    text("iClockSelector"),
                ]
            }
        }
        (0x30, "CLOCK_MULTIPLIER") => {
            const {
                &[
                    num("bClockID"),
                    num("bCSourceID"),
                    controls("bmControls", 4, &["Clock Numerator", "Clock Denominator"]),
                    hex("wCMultiplierDescrStr", 2),
                ]
            }
        }
        (_, "CLOCK_MULTIPLIER") => {
            const {
                &[
                    num("bClockID"),
                    num("bCSourceID"),
                    controls("bmControls", 1, &["Clock Numerator", "Clock Denominator"]),
                    text("iClockMultiplier"),
                ]
            }
        }
        // A unit that converts rates has two clocks and no controls.
        (0x30, "SAMPLING_RATE_CONVERTER") => {
            const {
                &[
                    num("bUnitID"),
                    num("bSourceID"),
                    num("bCSourceInID"),
                    num("bCSourceOutID"),
                    hex("wSRCDescrStr", 2),
                ]
            }
        }
        (_, "SAMPLING_RATE_CONVERTER") => {
            const {
                &[
                    num("bUnitID"),
                    num("bSourceID"),
                    num("bCSourceInID"),
                    num("bCSourceOutID"),
                    text("iSRC"),
                ]
            }
        }
        // Only audio 3.0 has power domains.
        _ => {
            const {
                &[
                    num("bPowerDomainID"),
                    hex("waRecoveryTime(1)", 2),
                    hex("waRecoveryTime(2)", 2),
                    num("bNrEntities"),
                    array("baEntityID", 1, Decimal, By("bNrEntities")),
                    hex("wPDomainDescrStr", 2),
                ]
            }
        }
    }
}

/// What follows the common part of a processing unit, by its type.
fn process_table(protocol: u8, process: u16) -> &'static [Field] {
    use Count::By;
    match (protocol, process) {
        (0x20, 1 | 2) => {
            const {
                &[
                    num("bNrModes"),
                    array("daModes", 4, Show::Hex, By("bNrModes")),
                ]
            }
        }
        (0x30, 1) => {
            const {
                &[
                    controls("bmControls", 4, &["Mode Select", "Underflow", "Overflow"]),
                    num("bNrModes"),
                    array("waClusterDescrID", 2, Show::Hex, By("bNrModes")),
                ]
            }
        }
        (0x30, 2) => {
            const {
                &[controls(
                    "bmControls",
                    4,
                    &["Width", "Underflow", "Overflow"],
                )]
            }
        }
        (0x30, 3) => {
            const {
                &[
                    controls("bmControls", 4, &["Underflow", "Overflow"]),
                    hex("wClusterDescrID", 2),
                    one("bmAlgorithms", 4, Show::Bits(ALGORITHMS)),
                ]
            }
        }
        (0x20 | 0x30, _) => const { &[] },
        (_, 1 | 2) => {
            const {
                &[
                    num("bNrModes"),
                    array("waModes", 2, Show::Hex, By("bNrModes")),
                ]
            }
        }
        _ => const { &[] },
    }
}

const STREAM_1: &[Field] = &[
    num("bTerminalLink"),
    one("bDelay", 1, Show::Unit("frames")),
    one("wFormatTag", 2, Show::HexNamed(format_tag)),
];

const STREAM_2: &[Field] = &[
    num("bTerminalLink"),
    controls(
        "bmControls",
        1,
        &["Active Alternate Setting", "Valid Alternate Setting"],
    ),
    num("bFormatType"),
    one("bmFormats", 4, Show::Bits(FORMATS)),
    CHANNELS,
    LAYOUT_2,
    CHANNEL_NAMES,
];

const STREAM_3: &[Field] = &[
    num("bTerminalLink"),
    controls(
        "bmControls",
        4,
        &[
            "Active Alternate Setting",
            "Valid Alternate Setting",
            "Audio Data Format Control",
        ],
    ),
    hex("wClusterDescrID", 2),
    hex("bmFormats", 8),
    num("bSubslotSize"),
    num("bBitResolution"),
    hex("bmAuxProtocols", 2),
    num("bControlSize"),
];

const LOCK_DELAY_UNITS: Field = one("bLockDelayUnits", 1, Show::Named(lock_delay));
const LOCK_DELAY: Field = hex("wLockDelay", 2);
const ENDPOINT_CONTROLS: &[&str] = &["Pitch", "Data Overrun", "Data Underrun"];

const ENDPOINT_1: &[Field] = &[
    one(
        "bmAttributes",
        1,
        Show::Bits(&[
            (0, "Sampling Frequency"),
            (1, "Pitch"),
            (2, "Audio Data Format Control"),
            (7, "MaxPacketsOnly"),
        ]),
    ),
    LOCK_DELAY_UNITS,
    LOCK_DELAY,
];

const ENDPOINT_2: &[Field] = &[
    one("bmAttributes", 1, Show::Bits(&[(7, "MaxPacketsOnly")])),
    controls("bmControls", 1, ENDPOINT_CONTROLS),
    LOCK_DELAY_UNITS,
    LOCK_DELAY,
];

const ENDPOINT_3: &[Field] = &[
    controls("bmControls", 4, ENDPOINT_CONTROLS),
    LOCK_DELAY_UNITS,
    LOCK_DELAY,
];

const SUMMARY: &[Field] = &[
    one("bcdVersion", 2, Show::Release),
    num("bClass"),
    num("bSubClass"),
    num("bProtocol"),
    num("bConfigurationCount"),
    array(
        "bConfigurationIndex",
        1,
        Show::Decimal,
        Count::By("bConfigurationCount"),
    ),
];

/// Print the fields of a table until the bytes run out, and return whether
/// they lasted.
fn table(
    view: &mut View,
    indent: usize,
    least: usize,
    fields: &[Field],
    bytes: &mut Fields,
) -> bool {
    // The longest name, with a space and up to six characters after it.
    let digits = |f: &Field| match f.show {
        Show::Decimal | Show::Release | Show::String | Show::Named(_) | Show::Unit(_) => 5,
        _ => (2 + 2 * f.size).clamp(4, 6),
    };
    let long = |f: &Field| {
        let index = if matches!(f.count, Count::One) { 0 } else { 3 };
        f.name.len() + index + 1 + digits(f)
    };
    let width = fields.iter().map(long).max().unwrap_or(0).max(least);
    let mut seen: Vec<(&str, usize)> = Vec::new();
    for field in fields {
        let value_of = |name| seen.iter().find(|(n, _)| *n == name).map_or(0, |(_, v)| *v);
        let left = |keep: usize, size: usize| {
            bytes
                .0
                .len()
                .saturating_sub(keep)
                .checked_div(size)
                .unwrap_or(0)
        };
        let (count, size) = match field.count {
            Count::One => (1, field.size),
            Count::By(name) => (value_of(name), field.size),
            Count::AllBut(keep) => (left(keep, field.size), field.size),
            Count::WideAllBut(keep) => {
                let size = value_of("bControlSize");
                (left(keep, size), size)
            }
        };
        for i in 0..count {
            let name = if matches!(field.count, Count::One) {
                field.name.to_owned()
            } else {
                format!("{}({i})", field.name)
            };
            // No field is wider than eight bytes but a strange control size.
            let Some(value) = bytes.int(size) else {
                return false;
            };
            seen.push((field.name, value as usize));
            show(view, indent, width, &name, size, &field.show, value);
        }
    }
    true
}

fn show(
    view: &mut View,
    indent: usize,
    width: usize,
    name: &str,
    size: usize,
    how: &Show,
    value: u64,
) {
    let column = width - (2 + 2 * size).min(6);
    let page = &mut view.page;
    let inner = indent + 2;
    match how {
        Show::Decimal => page.wide(indent, width, name, value as u32),
        Show::Hex => page.hex(indent, column, name, 2 * size, value),
        Show::Release => page.bcd(indent, width, name, value as u16),
        Show::String => view.text(indent, width, name, value as u8),
        Show::Unit(unit) => page.named_wide(indent, width, name, value as u32, unit),
        Show::Named(names) => match names(value) {
            "" => page.wide(indent, width, name, value as u32),
            meaning => page.named_wide(indent, width, name, value as u32, meaning),
        },
        Show::HexNamed(names) => {
            page.hex(indent, column, name, 2 * size, value);
            if !names(value).is_empty() {
                page.out.pop();
                say!(page, " {}", names(value));
            }
        }
        Show::Bits(names) => {
            page.hex(indent, column, name, 2 * size, value);
            page.bits(inner, value, names);
        }
        Show::Controls(names) => {
            page.hex(indent, column, name, 2 * size, value);
            for (i, control) in names.iter().enumerate() {
                let access = match value >> (2 * i) & 3 {
                    0 => continue,
                    1 => "read-only",
                    2 => "ILLEGAL VALUE (0b10)",
                    _ => "read/write",
                };
                say!(page, "{:inner$}{control} Control ({access})", "");
            }
        }
    }
}

/// A warning when bytes are missing or left over.
fn end(view: &mut View, indent: usize, complete: bool, rest: &[u8]) {
    let page = &mut view.page;
    let outer = indent - 2;
    if !complete {
        say!(
            page,
            "{:outer$}Warning: Length insufficient for descriptor type.",
            ""
        );
        let bytes: String = rest.iter().map(|b| format!("{b:02x} ")).collect();
        say!(page, "{bytes}");
    } else if !rest.is_empty() {
        say!(
            page,
            "{:outer$}Warning: Junk at end of descriptor ({} bytes):",
            "",
            rest.len()
        );
        say!(page, "{:indent$}{} ", "", hex_list(rest).trim_start());
    }
}

/// The Configuration Summary capability of a device's object store.
pub fn summary(view: &mut View, d: &[u8]) {
    let mut bytes = Fields(d);
    let complete = table(view, 4, 29, SUMMARY, &mut bytes);
    end(view, 4, complete, bytes.0);
}

fn head(view: &mut View, what: &str, d: &[u8], name: &str) {
    say!(view.page, "      {what} Interface Descriptor:");
    view.page.num(8, "bLength", d[0]);
    view.page.num(8, "bDescriptorType", d[1]);
    view.page
        .named(8, "bDescriptorSubtype", d[2], &format!("({name})"));
}

/// A descriptor of the interface that holds the terminals and units.
pub fn control(view: &mut View, protocol: u8, d: &[u8]) {
    if d.len() < 3 {
        return view.page.unrecognized(6, d);
    }
    // Audio 3.0 put the extended terminal at 4 and moved the rest up.
    let name = match (protocol, d[2]) {
        (_, 1) => "HEADER",
        (_, 2) => "INPUT_TERMINAL",
        (_, 3) => "OUTPUT_TERMINAL",
        (0x30, 5) | (0..=0x2f | 0x31.., 4) => "MIXER_UNIT",
        (0x30, 6) | (0..=0x2f | 0x31.., 5) => "SELECTOR_UNIT",
        (0x30, 7) | (0..=0x2f | 0x31.., 6) => "FEATURE_UNIT",
        (0x30, 8) | (0x20, 7) => "EFFECT_UNIT",
        (0x30, 9) | (0x20, 8) | (0..=0x1f | 0x21..=0x2f | 0x31.., 7) => "PROCESSING_UNIT",
        (0x30, 10) | (0x20, 9) | (0..=0x1f | 0x21..=0x2f | 0x31.., 8) => "EXTENSION_UNIT",
        (0x30, 11) | (0x20, 10) => "CLOCK_SOURCE",
        (0x30, 12) | (0x20, 11) => "CLOCK_SELECTOR",
        (0x30, 13) | (0x20, 12) => "CLOCK_MULTIPLIER",
        (0x30, 14) | (0x20, 13) => "SAMPLING_RATE_CONVERTER",
        (0x30, 16) => "POWER_DOMAIN",
        _ => "unknown",
    };
    head(view, "AudioControl", d, name);
    if name == "unknown" {
        return view.page.raw(8, "Invalid desc subtype:", &d[3..]);
    }
    let mut bytes = Fields(&d[3..]);
    let mut complete = table(view, 8, 25, control_table(protocol, name), &mut bytes);
    if complete && name == "PROCESSING_UNIT" {
        complete = table(view, 8, 25, process_table(protocol, word(d, 4)), &mut bytes);
    }
    end(view, 8, complete, bytes.0);
}

/// A descriptor of an interface that carries sound.
pub fn streaming(view: &mut View, protocol: u8, d: &[u8]) {
    if d.len() < 3 {
        return view.page.unrecognized(6, d);
    }
    match d[2] {
        1 => {
            head(view, "AudioStreaming", d, "AS_GENERAL");
            let fields = match protocol {
                0x20 => STREAM_2,
                0x30 => STREAM_3,
                _ => STREAM_1,
            };
            let mut bytes = Fields(&d[3..]);
            let complete = table(view, 8, 25, fields, &mut bytes);
            end(view, 8, complete, bytes.0);
        }
        2 => {
            head(view, "AudioStreaming", d, "FORMAT_TYPE");
            // Audio 3.0 has the format in its general descriptor.
            if protocol != 0x30 {
                format_type(view, protocol, d);
            }
        }
        3 => {
            head(view, "AudioStreaming", d, "FORMAT_SPECIFIC");
            format_specific(view, d);
        }
        kind => {
            say!(view.page, "      AudioStreaming Interface Descriptor:");
            view.page.num(8, "bLength", d[0]);
            view.page.num(8, "bDescriptorType", d[1]);
            let rest = hex_list(&d[3..]);
            say!(
                view.page,
                "        {:20}{kind:5}         Invalid desc subtype:{rest}",
                "bDescriptorSubtype"
            );
        }
    }
}

fn format_type(view: &mut View, protocol: u8, d: &[u8]) {
    let page = &mut view.page;
    let Some(&kind) = d.get(3) else {
        return page.too_short();
    };
    let two = protocol == 0x20;
    let name = match kind {
        1 => "(FORMAT_TYPE_I)",
        2 => "(FORMAT_TYPE_II)",
        3 => "(FORMAT_TYPE_III)",
        4 if two => "(FORMAT_TYPE_IV)",
        _ => "(unknown)",
    };
    page.named(8, "bFormatType", kind, name);
    let labels: &[(&str, usize)] = match (kind, two) {
        (1 | 3, false) => &[
            ("bNrChannels", 1),
            ("bSubframeSize", 1),
            ("bBitResolution", 1),
        ],
        (2, false) => &[("wMaxBitRate", 2), ("wSamplesPerFrame", 2)],
        (1 | 3, true) => &[("bSubslotSize", 1), ("bBitResolution", 1)],
        (2, true) => &[("wMaxBitRate", 2), ("wSlotsPerFrame", 2)],
        (4, true) => {
            page.num(8, "bFormatType", kind);
            return page.junk(8, &d[4..]);
        }
        _ => return page.raw(8, "Invalid desc format type:", &d[4..]),
    };
    let mut bytes = Fields(&d[4..]);
    let mut read = || {
        for (label, size) in labels {
            page.num(8, label, bytes.int(*size)? as u32);
        }
        if two {
            return Some(());
        }
        let count = bytes.u8()?;
        page.named(
            8,
            "bSamFreqType",
            count,
            if count == 0 { "Continuous" } else { "Discrete" },
        );
        if count == 0 {
            page.num(8, "tLowerSamFreq", bytes.int(3)? as u32);
            page.num(8, "tUpperSamFreq", bytes.int(3)? as u32);
        }
        for i in 0..count {
            page.num(8, &format!("tSamFreq[{i:2}]"), bytes.int(3)? as u32);
        }
        Some(())
    };
    match read() {
        Some(()) => page.junk(8, bytes.0),
        None => page.too_short(),
    }
}

fn format_specific(view: &mut View, d: &[u8]) {
    let page = &mut view.page;
    let mut bytes = Fields(&d[3..]);
    let Some(tag) = bytes.u16() else {
        return page.too_short();
    };
    page.named(8, "wFormatTag", tag, format_tag(tag.into()));
    // Audio Data Formats 1.0 tables A-3 and A-4.
    let read = |page: &mut crate::page::Page, bytes: &mut Fields| {
        let features = if tag == 0x1001 {
            let abilities = bytes.u16()?;
            page.hex(8, 19, "bmMPEGCapabilities", 4, abilities.into());
            page.bits(
                10,
                abilities.into(),
                &[
                    (0, "Layer I"),
                    (1, "Layer II"),
                    (2, "Layer III"),
                    (3, "MPEG-1 only"),
                    (4, "MPEG-1 dual-channel"),
                    (5, "MPEG-2 second stereo"),
                    (6, "MPEG-2 7.1 channel augmentation"),
                    (7, "Adaptive multi-channel prediction"),
                ],
            );
            let languages = [
                "Not supported",
                "Supported at Fs",
                "Reserved",
                "Supported at Fs and 1/2Fs",
            ][usize::from(abilities >> 8 & 3)];
            say!(page, "          MPEG-2 multilingual support: {languages}");
            let features = bytes.u8()?;
            page.hex(8, 21, "bmMPEGFeatures", 2, features.into());
            features
        } else {
            page.hex(8, 15, "bmBSID", 8, bytes.u32()?.into());
            let features = bytes.u8()?;
            page.hex(8, 21, "bmAC3Features", 2, features.into());
            let modes = [
                (0, "RF mode"),
                (1, "Line mode"),
                (2, "Custom0 mode"),
                (3, "Custom1 mode"),
            ];
            page.bits(10, features.into(), &modes);
            features
        };
        let range = [
            "not supported",
            "supported but not scalable",
            "scalable, common boost and cut scaling value",
            "scalable, separate boost and cut scaling value",
        ][usize::from(features >> 4 & 3)];
        say!(page, "          Internal Dynamic Range Control: {range}");
        Some(())
    };
    if !matches!(tag, 0x1001 | 0x1002) {
        say!(page, "(unknown)");
        return page.raw(8, "Invalid desc format type:", bytes.0);
    }
    match read(page, &mut bytes) {
        Some(()) => page.junk(8, bytes.0),
        None => page.too_short(),
    }
}

/// The class descriptor of an endpoint that carries sound.
pub fn endpoint(view: &mut View, protocol: u8, d: &[u8]) {
    if d.len() < 3 {
        return view.page.unrecognized(8, d);
    }
    say!(view.page, "        AudioStreaming Endpoint Descriptor:");
    view.page.num(10, "bLength", d[0]);
    view.page.num(10, "bDescriptorType", d[1]);
    let name = if d[2] == 1 {
        "(EP_GENERAL)"
    } else {
        "(invalid)"
    };
    view.page.named(10, "bDescriptorSubtype", d[2], name);
    let fields = match protocol {
        0x20 => ENDPOINT_2,
        0x30 => ENDPOINT_3,
        _ => ENDPOINT_1,
    };
    let mut bytes = Fields(&d[3..]);
    let complete = table(view, 10, 25, fields, &mut bytes);
    end(view, 10, complete, bytes.0);
}

/// MIDI 1.0 sections 6.1.2: jacks and elements.
pub fn midi(view: &mut View, d: &[u8]) {
    if d.len() < 3 {
        return view.page.unrecognized(6, d);
    }
    let name = match d[2] {
        1 => "(HEADER)",
        2 => "(MIDI_IN_JACK)",
        3 => "(MIDI_OUT_JACK)",
        4 => "(ELEMENT)",
        _ => "",
    };
    say!(view.page, "      MIDIStreaming Interface Descriptor:");
    view.page.num(8, "bLength", d[0]);
    view.page.num(8, "bDescriptorType", d[1]);
    view.page.named(8, "bDescriptorSubtype", d[2], name);
    let mut bytes = Fields(&d[3..]);
    if name.is_empty() {
        return view.page.raw(8, "Invalid desc subtype: ", bytes.0);
    }
    match midi_fields(view, d[2], &mut bytes) {
        Some(()) => view.page.junk(8, bytes.0),
        None => view.page.too_short(),
    }
}

fn midi_fields(view: &mut View, kind: u8, bytes: &mut Fields) -> Option<()> {
    let page = &mut view.page;
    if kind == 1 {
        page.bcd(8, 25, "bcdADC", bytes.u16()?);
        page.hex(8, 19, "wTotalLength", 4, bytes.int(2)?);
        return Some(());
    }
    if kind == 4 {
        page.num(8, "bElementID", bytes.u8()?);
    } else {
        let jack = bytes.u8()?;
        let name = ["Undefined", "Embedded", "External"].get(usize::from(jack));
        page.named(8, "bJackType", jack, name.unwrap_or(&"Invalid"));
        page.num(8, "bJackID", bytes.u8()?);
    }
    if kind != 2 {
        let pins = bytes.u8()?;
        page.num(8, "bNrInputPins", pins);
        for i in 0..pins {
            page.num(8, &format!("baSourceID({i:2})"), bytes.u8()?);
            page.num(8, &format!("BaSourcePin({i:2})"), bytes.u8()?);
        }
    }
    if kind != 4 {
        view.text(8, 25, "iJack", bytes.u8()?);
        return Some(());
    }
    for label in ["bNrOutputPins", "bInTerminalLink", "bOutTerminalLink"] {
        page.num(8, label, bytes.u8()?);
    }
    let size = bytes.u8()?;
    page.num(8, "bElCapsSize", size);
    let abilities = bytes.int(size.into())?;
    page.hex(8, 15, "bmElementCaps", 8, abilities);
    let names = [
        (0, "Undefined"),
        (1, "MIDI Clock"),
        (2, "MTC (MIDI Time Code)"),
        (3, "MMC (MIDI Machine Control)"),
        (4, "GM1 (General MIDI v.1)"),
        (5, "GM2 (General MIDI v.2)"),
        (6, "GS MIDI Extension"),
        (7, "XG MIDI Extension"),
        (8, "EFX"),
        (9, "MIDI Patch Bay"),
        (10, "DLS1 (Downloadable Sounds Level 1)"),
        (11, "DLS2 (Downloadable Sounds Level 2)"),
    ];
    page.bits(10, abilities, &names);
    view.text(8, 25, "iElement", bytes.u8()?);
    Some(())
}

/// The jacks behind an endpoint.
pub fn midi_endpoint(page: &mut crate::page::Page, d: &[u8]) {
    let Some((&[length, kind, sub, count], jacks)) = d.split_first_chunk() else {
        page.too_short();
        return page.unrecognized(8, d);
    };
    if jacks.len() < usize::from(count) {
        page.too_short();
    }
    say!(page, "        MIDIStreaming Endpoint Descriptor:");
    page.num(10, "bLength", length);
    page.num(10, "bDescriptorType", kind);
    page.named(
        10,
        "bDescriptorSubtype",
        sub,
        if sub == 2 { "(GENERAL)" } else { "(Invalid)" },
    );
    page.num(10, "bNumEmbMIDIJack", count);
    for (i, jack) in jacks.iter().take(count.into()).enumerate() {
        page.num(10, &format!("baAssocJackID({i:2})"), *jack);
    }
}
