use super::*;
use bu_proc::Proc;
#[test]
fn memory_columns() {
    let p = Proc::new(concat!(env!("CARGO_MANIFEST_DIR"), "/fixture"));
    let m = p.meminfo().unwrap();
    let wide = report(
        &m,
        &Options {
            wide: true,
            total: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        wide.lines()
            .nth(1)
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
        ["Mem:", "8192", "3072", "4096", "37", "20", "108", "5120"]
    );
    assert_eq!(
        wide.lines()
            .last()
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
        ["Total:", "9216", "3328", "4864"]
    );
    let narrow = report(&m, &Options::default()).unwrap();
    assert!(narrow.contains("         128        5120"));
}

/// What Debian's free printed for these totals, in KiB.
#[test]
fn human_sizes_take_three_places() {
    let size = |kib: i64, si| {
        let options = Options {
            human: true,
            si,
            ..Default::default()
        };
        options.size(kib)
    };
    for (kib, want) in [
        (999, "999Ki"),
        (1000, "1.0Mi"),
        (10188, "9.9Mi"),
        (10239, "9Mi"),
        (102348, "99Mi"),
        (1048572, "1.0Gi"),
        (16777212, "15Gi"),
        (-1, "-1Ki"),
        (-99, "-99Ki"),
        (-100, "0Mi"),
    ] {
        assert_eq!(size(kib, false), want, "{kib}");
    }
    for (kib, want) in [(1, "1.0K"), (10291, "10M"), (102400, "104M")] {
        assert_eq!(size(kib, true), want, "{kib}");
    }
}
