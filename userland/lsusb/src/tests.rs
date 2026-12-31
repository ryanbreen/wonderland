//! Devices that answer from a table: the hub and the disk of a mock bus, and
//! what Debian's lsusb 018 printed for the same answers (suite/README.md).
use crate::{bus::Device, control::Control, descriptors::View, names::Names, page::Page};
use std::collections::HashMap;

fn bytes(hex: &str) -> Vec<u8> {
    let digit = |b: u8| (b as char).to_digit(16).unwrap() as u8;
    hex.as_bytes()
        .chunks(2)
        .map(|p| digit(p[0]) << 4 | digit(p[1]))
        .collect()
}

/// The listing from the object store on, for a device with these answers.
/// An answer is six bytes of a request, a space, and what comes back.
fn after_configurations(speed: &str, descriptors: &str, answers: &str) -> String {
    let table: HashMap<[u8; 6], Vec<u8>> = answers
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .map(|(request, answer)| (bytes(request).try_into().unwrap(), bytes(answer)))
        .collect();
    let device = Device {
        speed: speed.into(),
        descriptors: bytes(descriptors),
        ..Device::default()
    };
    let mut view = View {
        page: Page::default(),
        names: &Names::default(),
        control: Control::table(table),
        device: &device,
    };
    view.dump();
    let text = String::from_utf8(view.page.out).unwrap();
    text[text.find("Binary Object Store").unwrap()..].to_owned()
}

#[test]
fn a_hub_shows_its_object_store_ports_and_status() {
    let descriptors = "\
        1201100209000140e305100626920102000109022900010100e03209040000010900010007058103\
        01000c0904000101090002000705810301000c";
    let answers = "
        800000000000 0100
        a00600290000 092904e900326400ff
        800600060000 0a060002090000400100
        8006000f0000 050f0c000107100202000000
        a30000000100 03050000
        a30000000200 03010100
        a30000000300 00010000
        a30000000400 07010000
    ";
    assert_eq!(
        after_configurations("480", descriptors, answers),
        "\
Binary Object Store Descriptor:
  bLength                 5
  bDescriptorType        15
  wTotalLength       0x000c
  bNumDeviceCaps          1
  USB 2.0 Extension Device Capability:
    bLength                 7
    bDescriptorType        16
    bDevCapabilityType      2
    bmAttributes   0x00000002
      HIRD Link Power Management (LPM) Supported
Hub Descriptor:
  bLength               9
  bDescriptorType      41
  nNbrPorts             4
  wHubCharacteristic 0x00e9
    Per-port power switching
    Per-port overcurrent protection
    TT think time 32 FS bits
    Port indicators
  bPwrOn2PwrGood       50 * 2 milli seconds
  bHubContrCurrent    100 milli Ampere
  DeviceRemovable    0x00
  PortPwrCtrlMask    0xff
 Hub Port Status:
   Port 1: 0000.0503 highspeed power enable connect
   Port 2: 0001.0103 C_CONNECT power enable connect
   Port 3: 0000.0100 power
   Port 4: 0000.0107 power suspend enable connect
Device Status:     0x0001
  Self Powered
"
    );
}

#[test]
fn a_device_cannot_write_control_characters() {
    // Strings from sysfs, from a request, and in the address of a web page.
    let answers = "
        800600030000 04030904
        800604030904 0a0341001b000a009b00
        8006000f0000 050f1d000118100500 38b60834a909a0478bfda0768815b665 00010101
        c00101000200 090301611b0a07c29b
    ";
    let table = answers
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .map(|(request, answer)| {
            let answer = answer.replace(' ', "");
            (bytes(request).try_into().unwrap(), bytes(&answer))
        })
        .collect();
    let device = Device {
        speed: "480".into(),
        descriptors: bytes("120110020000004034127856000101020301090209000001040032"),
        strings: [
            b"Maker\x1b[2K".to_vec(),
            b"Disk\nBus 001 Device 009: ID \xc2\x9b\x9b\x7f".to_vec(),
            "s\u{e9}rie\x07".into(),
        ],
        ..Device::default()
    };
    let names = Names::default();
    let line = "ID 1234:5678 Maker?[2K Disk?Bus 001 Device 009: ID ???\n";
    assert_eq!(device.id_line(&names), line.as_bytes());
    let mut view = View {
        page: Page::default(),
        names: &names,
        control: Control::table(table),
        device: &device,
    };
    view.dump();
    let text = String::from_utf8(view.page.out).unwrap();
    assert!(
        !text.chars().any(|c| c.is_control() && c != '\n'),
        "{text:?}"
    );
    for end in [
        "0x1234 Maker?[2K\n",
        " 1 Maker?[2K\n",
        "0x5678 Disk?Bus 001 Device 009: ID ???\n",
        " 3 s\u{e9}rie?\n",
        " 4 A???\n",
        " 1 https://a????\n",
    ] {
        assert!(text.contains(end), "{end:?} in {text}");
    }
}

#[test]
fn a_superspeed_device_shows_its_capabilities_and_links() {
    let descriptors = "\
        12010003000000094c17aa5500010203010109027900010100c00009040000020806500007058102\
        00040006300f0000000705020200040006300f000000090400010408066200070581020004000630\
        0f050000042403000705020200040006300f050000042404000705830200040006300f0500000424\
        02000705040200040006300000000004240100";
    let answers = "
        800000000000 0d00
        8006000f0000 050f3e00040710021ef401000a1003000e00010aff071410040030eef35c94d5a5a7a10b6e8c1f0e2d3c14100a00010000000011000030400a00b0400a00
    ";
    assert_eq!(
        after_configurations("5000", descriptors, answers),
        "\
Binary Object Store Descriptor:
  bLength                 5
  bDescriptorType        15
  wTotalLength       0x003e
  bNumDeviceCaps          4
  USB 2.0 Extension Device Capability:
    bLength                 7
    bDescriptorType        16
    bDevCapabilityType      2
    bmAttributes   0x0001f41e
      BESL Link Power Management (LPM) Supported
    BESL value     1024 us 
    Deep BESL value    61440 us 
  SuperSpeed USB Device Capability:
    bLength                10
    bDescriptorType        16
    bDevCapabilityType      3
    bmAttributes         0x00
    wSpeedsSupported   0x000e
      Device can operate at Full Speed (12Mbps)
      Device can operate at High Speed (480Mbps)
      Device can operate at SuperSpeed (5Gbps)
    bFunctionalitySupport   1
      Lowest fully-functional device speed is Full Speed (12Mbps)
    bU1DevExitLat          10 micro seconds
    bU2DevExitLat        2047 micro seconds
  Container ID Device Capability:
    bLength                20
    bDescriptorType        16
    bDevCapabilityType      4
    bReserved               0
    ContainerID             {5cf3ee30-d594-a7a5-a10b-6e8c1f0e2d3c}
  SuperSpeedPlus USB Device Capability:
    bLength                20
    bDescriptorType        16
    bDevCapabilityType     10
    bmAttributes         0x00000001
      Sublink Speed Attribute count 2
      Sublink Speed ID count 1
    wFunctionalitySupport   0x1100
      Min functional Speed Attribute ID: 0
      Min functional RX lanes: 1
      Min functional TX lanes: 1
    bmSublinkSpeedAttr[0]   0x000a4030
      Speed Attribute ID: 0 10Gb/s Symmetric RX SuperSpeedPlus
    bmSublinkSpeedAttr[1]   0x000a40b0
      Speed Attribute ID: 0 10Gb/s Symmetric TX SuperSpeedPlus
Device Status:     0x000d
  Self Powered
  U1 Enabled
  U2 Enabled
"
    );
}

#[test]
fn a_bus_without_a_root_hub_has_a_heading() {
    let device = |name: &str, port, number| Device {
        bus: 1,
        number,
        port,
        name: name.into(),
        speed: "12".into(),
        ..Device::default()
    };
    let devices = [device("1-2", 2, 1), device("1-2.4", 4, 2)];
    let mut page = Page::default();
    crate::bus::tree(&mut page, &devices, &Names::default(), 0);
    let expected = "\
/:  Bus 001
    |__ Port 002: Dev 001, 12M
        |__ Port 004: Dev 002, 12M
";
    assert_eq!(String::from_utf8(page.out).unwrap(), expected);
}
