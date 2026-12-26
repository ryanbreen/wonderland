use super::*;

/// The figures are those of lsclocks 2.42.4 in a time namespace that moves the boottime clock.
#[test]
fn a_relative_time_leaves_out_what_is_zero() {
    let cases = [
        ([86400, 923_980_452], "1d 923980452ns"),
        ([86401, 925_524_535], "1d  1s 925524535ns"),
        ([90000, 927_254_368], "1d  1h 927254368ns"),
        ([59, 931_103_285], "59s 931103285ns"),
        ([172_860, 933_569_702], "2d  1m 933569702ns"),
        ([31_557_600, 934_913_660], "1y 934913660ns"),
        ([31_557_599, 936_278_243], "365d  5h 59m 59s 936278243ns"),
        ([31_644_010, 825_263_667], "1y   1d 10s 825263667ns"),
        ([34_236_000, 826_731_292], "1y  31d 826731292ns"),
        ([61_097, 277_000], "16h 58m 17s    277000ns"),
        ([0, 9_784_252], "9784252ns"),
        ([1_798_284_613, 0], "56y 359d 11h 30m 13s"),
    ];
    for (time, shown) in cases {
        assert_eq!(relative(time), shown, "{time:?}");
    }
}

#[test]
fn a_namespace_moves_two_clocks() {
    let offsets = "monotonic           5 500000000\nboottime           -3  25000000\n";
    let of = |name: &str| offset(offsets, OsStr::new(name));
    assert_eq!(of("monotonic").as_deref(), Some("5"));
    assert_eq!(of("boottime").as_deref(), Some("-3"));
    assert_eq!(of("tai"), None);
}

#[test]
fn a_time_is_shown_in_utc_and_a_resolution_in_its_unit() {
    assert_eq!(iso([1_798_284_576, 852_600_678]), "2026-12-26T11:29:36.852600678+00:00");
    assert_eq!(number([61060, 5]), "61060.000000005");
    let shown = [[0, 1], [0, 1000], [0, 4_000_000], [1, 0]].map(resolution);
    assert_eq!(shown, ["1ns", "1us", "4ms", "1s"]);
}
