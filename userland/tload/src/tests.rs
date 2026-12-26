use super::*;

fn column(load: f64, scale: f64, rows: usize) -> String {
    let sample = Sample { load, scale };
    (1..=rows).map(|row| char::from(sample.mark(row, rows))).collect()
}

#[test]
fn the_scale_halves_until_the_load_fits() {
    assert_eq!(fit(30., 1.02, 10), 7.5);
    assert_eq!(fit(10., 2.74, 10), 2.5);
    assert_eq!(fit(24., 0.85, 24), 24.);
    assert_eq!(fit(20., 0.5, 10), 10.);
}

#[test]
fn a_tick_stands_at_each_unit_rounded_up() {
    assert_eq!(column(2.74, 2.5, 10), "**=*=* - -");
    assert_eq!(column(1.58, 3.125, 9), "***=  - -");
    assert_eq!(column(0.3, 3.25, 10), "   -  -  -");
}

#[test]
fn a_column_fits_a_screen_of_another_height() {
    assert_eq!(Sample::new(0.5, None, 40).scale, 40.);
    assert_eq!(Sample::new(0.5, None, 10), Sample { load: 0.5, scale: 10. });
    assert_eq!(Sample::new(0.5, Some(40.), 10).scale, 10.);
}

#[test]
fn a_column_keeps_its_scale_and_the_averages_wrap() {
    let samples = [Sample { load: 0.5, scale: 4. }, Sample { load: 1.5, scale: 2. }];
    let lines = draw(&samples, [1.5, 0.25, 0.1], 5, 9);
    let text: Vec<_> = lines.iter().map(|l| String::from_utf8_lossy(l).into_owned()).collect();
    assert_eq!(text, [" 1.50, 0.", "25, 0.10 ", " *       ", "*=       ", "**       "]);
}
