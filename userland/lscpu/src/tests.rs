use super::*;

/// lscpu(1) reads the system before it checks columns. bcapture's records
/// of the pinned reference (util-linux 2.41.5, the missing-root cases in
/// suite/golden/ORACLE) answer `lscpu -s no-such-root` with -e=BOGUS,
/// -p=BOGUS, and -C=BOGUS by failing to read the root, not with the unknown
/// column. lscpu names the file it reads in the reference's words.
#[test]
fn reading_the_root_fails_before_an_unknown_column() {
    let missing = concat!(env!("CARGO_MANIFEST_DIR"), "/no-such-root");
    for columns in ["-e=BOGUS", "-p=BOGUS", "-C=BOGUS"] {
        let argv = ["lscpu", "-s", missing, columns].map(OsString::from);
        let error = run(argv.into_iter(), &mut bu_diag::Reports::default()).unwrap_err();
        assert_eq!(
            error,
            OsString::from(format!(
                "failed to determine number of CPUs: {missing}/proc/cpuinfo: No such file or directory"
            )),
            "{columns}"
        );
    }
}

/// A machine with processors 0 and 1 on line and 2 and 3 off line, as Breenix lists it on
/// x86-64: only the first two can be asked for their place. The others then show as the
/// original shows processor 3 of the suite's fixture `arm`.
#[test]
fn only_processors_on_line_are_asked() {
    let root = std::env::temp_dir().join(format!("lscpu-offline-{}", std::process::id()));
    let cpu = root.join("sys/devices/system/cpu");
    std::fs::create_dir_all(&cpu).unwrap();
    std::fs::create_dir(root.join("proc")).unwrap();
    for (name, text) in [
        ("possible", "0-3\n"),
        ("present", "0-3\n"),
        ("online", "0-1\n"),
    ] {
        std::fs::write(cpu.join(name), text).unwrap();
    }
    std::fs::write(
        root.join("proc/cpuinfo"),
        "processor\t: 0\n\nprocessor\t: 1\n",
    )
    .unwrap();
    let mut machine = Machine::read(&root).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(machine.online(), [0, 1]);
    for id in machine.online() {
        machine.place(id, id as i64, 0);
    }
    machine.unplaced = false;
    machine.regroup();
    let options = Options {
        columns: Some(OsStr::new("CPU,SOCKET,CORE,ONLINE")),
        every: false,
        raw: true,
        json: false,
        hex: false,
        bytes: false,
        physical: false,
    };
    let cpus: Vec<&Cpu> = machine.cpus.iter().collect();
    let mut text = Vec::new();
    extended(&machine, &cpus, false, &options)
        .unwrap()
        .print(&mut text, Format::Raw, true)
        .unwrap();
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "CPU SOCKET CORE ONLINE\n0 0 0 yes\n1 0 1 yes\n2 - - no\n3 - - no\n"
    );
}

fn summary(data: &[u8], native: bool, live: &Live) -> String {
    let options = Options {
        columns: None,
        every: false,
        raw: false,
        json: false,
        hex: false,
        bytes: false,
        physical: false,
    };
    let mut out = Vec::new();
    let machine = Machine::from_cpuinfo(data, native);
    summarize(&machine, live, false, &options)
        .print(&mut out, None)
        .unwrap();
    String::from_utf8(out).unwrap()
}

fn field(text: &str, name: &str) -> String {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'));
    line.unwrap_or("absent").trim().to_owned()
}

/// A server with two sockets must not pass for one with a single socket.
#[test]
fn an_unknown_socket_is_not_counted() {
    let count = |data: &[u8], native| {
        let text = summary(data, native, &Live::default());
        ["Core(s) per socket", "Socket(s)"].map(|name| field(&text, name))
    };
    let rows = b"processor\t: 0\ncore id\t\t: 0\n\nprocessor\t: 1\ncore id\t\t: 1\n";
    assert_eq!(count(rows, true), ["-", "-"]);
    assert_eq!(count(rows, false), ["2", "1"]);
    let placed = b"processor\t: 0\nphysical id\t: 0\n\nprocessor\t: 1\nphysical id\t: 0\n";
    assert_eq!(count(placed, true), ["2", "1"]);
}

/// What the original prints on an Arm machine whose firmware describes two
/// sockets, with and without a description of the topology.
#[test]
fn an_arm_package_can_be_a_cluster() {
    let mut data = Vec::new();
    for cpu in 0..4 {
        data.extend(format!("processor: {cpu}\nCPU implementer: 0x41\nCPU variant: 0x3\nCPU part: 0xd0c\nCPU revision: 1\nphysical id: {}\n\n", cpu / 2).bytes());
    }
    let sockets = |clustered| {
        let firmware = firmware::Firmware {
            sockets: 2,
            name: b"Test CPU @ 3.0GHz".to_vec(),
            ..Default::default()
        };
        let live = Live {
            firmware: Some(firmware),
            clustered,
            modes: Some("64-bit"),
            ..Live::default()
        };
        let text = summary(&data, false, &live);
        assert_eq!(field(&text, "Model name"), "Neoverse-N1");
        assert_eq!(field(&text, "Stepping"), "r3p1");
        assert_eq!(field(&text, "BIOS Model name"), "Test CPU @ 3.0GHz");
        assert_eq!(field(&text, "CPU op-mode(s)"), "64-bit");
        [
            "Core(s) per cluster",
            "Core(s) per socket",
            "Socket(s)",
            "Cluster(s)",
        ]
        .map(|name| field(&text, name))
    };
    assert_eq!(sockets(true), ["2", "absent", "2", "2"]);
    assert_eq!(sockets(false), ["absent", "2", "2", "absent"]);
}

/// A mitigation's first colon is a semicolon, and the rest go.
#[test]
fn a_mitigation_reads_as_one_phrase() {
    assert_eq!(
        weakness(b"Mitigation: PTE Inversion; VMX: EPT"),
        b"Mitigation; PTE Inversion; VMX EPT"
    );
    assert_eq!(
        weakness(b"KVM: Mitigation: Split huge pages"),
        b"KVM: Mitigation: Split huge pages"
    );
}

/// A root whose name is not UTF-8 comes back in the diagnostic unchanged.
#[test]
fn a_missing_root_keeps_its_bytes() {
    let missing = OsStr::from_bytes(b"no-such-\xff-root");
    let argv = [
        OsStr::new("lscpu"),
        OsStr::new("-s"),
        missing,
        OsStr::new("-e=BOGUS"),
    ]
    .map(OsString::from);
    let error = run(argv.into_iter(), &mut bu_diag::Reports::default()).unwrap_err();
    assert_eq!(
        error.as_bytes(),
        b"failed to determine number of CPUs: no-such-\xff-root/proc/cpuinfo: No such file or directory"
    );
}
