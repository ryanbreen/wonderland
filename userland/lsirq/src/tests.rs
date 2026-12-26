use super::{
    top::{Page, Processors},
    *,
};

// As the kernel writes it, where the processor with number 2 is off, and a row may have fewer
// counters than there are processors. The expected pages are those of irqtop 2.42.4 over the same
// tables, but for the numbers of the processors, which it counts from 0.
const FIRST: &[u8] = b"            CPU0       CPU1       CPU3       
   0:         44          0          0   IO-APIC    2-edge      timer
  16:       2000       1000          7   IO-APIC   16-fasteoi   ehci_hcd:usb1,  nvidia \"x\"
1000:          5          6          7
 LOC:     999999     888888     777777   Local timer interrupts
 ERR:         12
";
const SECOND: &[u8] = b"            CPU0       CPU1       CPU3       
   0:         54          0          0   IO-APIC    2-edge      timer
  16:       2003       1000          7   IO-APIC   16-fasteoi   ehci_hcd:usb1,  nvidia \"x\"
1000:          5          6          7
 LOC:     999999     888888     777777   Local timer interrupts
 ERR:         14
";

fn choice(sort: Key) -> Choice {
    Choice { keys: vec![Key::Irq, Key::Total, Key::Delta, Key::Name], sort, threshold: 0, soft: false, cpus: None }
}

fn page(processors: Processors, width: Option<usize>, sort: Key) -> String {
    let choice = choice(sort);
    let first = Reading::parse(FIRST, false, None).unwrap();
    let mut second = Reading::parse(SECOND, false, None).unwrap();
    second.since(&first);
    second.sort(sort);
    let page = Page { choice: &choice, processors, title: "host | now".into(), width };
    let (lines, heading) = page.lines(&second, Format::Table).unwrap();
    assert!(lines[heading.unwrap()].trim_ascii_start().starts_with(b"IRQ"));
    String::from_utf8(lines.join(&b'\n')).unwrap()
}

#[test]
fn a_page_tells_the_share_of_each_processor_and_what_is_new() {
    let wide = page(Processors::Auto, None, Key::Total);
    let expected = [
        "irqtop | total: 2669760 delta: 15 | host | now",
        "",
        "         cpu0 cpu1 cpu3",
        "  %irq:  37.5 33.3 29.1",
        "%delta: 100.0  0.0  0.0",
        "",
        " IRQ   TOTAL DELTA NAME                                        ",
        " LOC 2666664     0 Local timer interrupts                      ",
        "  16    3010     3 IO-APIC 16-fasteoi ehci_hcd:usb1, nvidia \"x\"",
        "   0      54    10 IO-APIC 2-edge timer                        ",
        "1000      18     0                                             ",
        " ERR      14     2                                             ",
        "",
    ];
    assert_eq!(wide, expected.join("\n"));
    let order = |sort| {
        let page = page(Processors::Never, Some(9), sort);
        page.lines().skip(3).map(|line| line[..4].trim_start().to_owned()).filter(|id| !id.is_empty()).collect::<Vec<_>>()
    };
    assert_eq!(order(Key::Delta), ["0", "16", "ERR", "1000", "LOC"]);
    assert_eq!(order(Key::Name), ["1000", "ERR", "16", "0", "LOC"]);
    // Nothing is wider than the terminal but the first line, and the processors need room.
    assert!(page(Processors::Always, Some(20), Key::Total).lines().skip(1).all(|line| line.len() <= 20));
    assert!(!page(Processors::Auto, Some(20), Key::Total).contains("%irq"));
}

#[test]
fn a_processor_that_goes_off_takes_nothing_back() {
    let read = |text: &str| Reading::parse(text.as_bytes(), false, None).unwrap();
    let new = |now: &Reading| {
        let rows = now.rows.iter().map(|row| row.delta).collect::<Vec<_>>();
        (rows, now.cpus.iter().map(|cpu| cpu.delta).collect::<Vec<_>>())
    };
    let all = read("CPU0 CPU1 CPU2\n 1: 10 900 5\n 2: 7 7 7\n 3: 50 0 0\n");
    let mut without = read("CPU0 CPU2\n 1: 12 8\n 3: 4 0\n");
    without.since(&all);
    assert_eq!(new(&without), (vec![5, 4], vec![6, 3]));
    let mut again = read("CPU0 CPU1 CPU2\n 1: 13 950 8\n 2: 9 9 9\n 3: 4 0 0\n");
    again.since(&without);
    assert_eq!(new(&again), (vec![1, 0, 0], vec![1, 0, 0]));
}

#[test]
fn a_page_of_json_has_the_title_above_it() {
    let choice = choice(Key::Total);
    let reading = Reading::parse(b" CPU0\n ERR: 3\n", false, None).unwrap();
    let page = Page { choice: &choice, processors: Processors::Always, title: "host | now".into(), width: Some(4) };
    let (lines, _) = page.lines(&reading, Format::Json).unwrap();
    let expected = "irqtop | total: 3 delta: 0 | host | now\n\n{\n   \"interrupts\": [\n      {\n         \"irq\": \"ERR\",\n         \"total\": 3,\n         \"delta\": 0,\n         \"name\": null\n      }\n   ]\n}\n\n";
    assert_eq!(String::from_utf8(lines.join(&b'\n')).unwrap(), expected);
}

#[test]
fn processors_go_by_their_numbers() {
    let list = |text| cpu_list(text);
    assert_eq!(list("0,2-5,0-7:2"), Some(vec![(0, 0, 1), (2, 5, 1), (0, 7, 2)]));
    for bad in ["", "x", "1-0", "0-3:0", "+1", "1,", "-1"] {
        assert_eq!(list(bad), None, "{bad}");
    }
    let total = |text| {
        let reading = Reading::parse(FIRST, false, list(text).as_ref()).unwrap();
        (reading.rows[3].total, reading.cpus.len())
    };
    assert_eq!(total("3"), (777_777, 1));
    assert_eq!(total("2"), (0, 0));
    assert_eq!(total("0-4:3"), (999_999 + 777_777, 2));
}

#[test]
fn what_is_not_a_table_is_not_read() {
    assert_eq!(Reading::parse(b"", false, None), None);
    assert_eq!(Reading::parse(b"hello\n", false, None), None);
    assert_eq!(delay(OsStr::new("0.5")), Some(Duration::from_millis(500)));
    assert_eq!(delay(OsStr::new("0")), Some(Duration::MAX));
    for bad in ["", "x", "1x", "-1", "inf", "nan"] {
        assert_eq!(delay(OsStr::new(bad)), None, "{bad}");
    }
}
