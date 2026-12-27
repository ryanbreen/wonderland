//! The line of a file in a long listing, as ls(1) has it.

/// The type and the rights.
pub fn mode(mode: u32) -> String {
    let mut text = String::from(match mode & 0o170000 {
        0o040000 => "d",
        0o120000 => "l",
        0o020000 => "c",
        0o060000 => "b",
        0o010000 => "p",
        0o140000 => "s",
        _ => "-",
    });
    for (shift, special, label) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        text.push(if mode & (4 << shift) != 0 { 'r' } else { '-' });
        text.push(if mode & (2 << shift) != 0 { 'w' } else { '-' });
        let runs = mode & (1 << shift) != 0;
        text.push(match (mode & special != 0, runs) {
            (true, true) => label,
            (true, false) => label.to_ascii_uppercase(),
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    text
}
/// The time of day for the last half year, and else the year.
pub fn date(time: i64, zone: &bu_time::Zone, now: i64) -> String {
    let recent = (0..15_778_476).contains(&(now - time));
    let date = if recent { "%b %e %H:%M" } else { "%b %e  %Y" };
    bu_utmp::date(zone, time, date)
}
/// All that stands in front of the name.
pub fn head(rights: u32, links: &str, owners: [&str; 2], size: &str, date: &str) -> String {
    let [user, group] = owners;
    let mode = mode(rights);
    format!("{mode} {links:>4} {user:<8} {group:<8} {size:>8} {date} ")
}
