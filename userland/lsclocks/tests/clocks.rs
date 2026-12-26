//! The clocks of this machine, whose times no recorded output can hold.
use std::process::Command;

fn lsclocks(args: &[&str]) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lsclocks")).args(args).output().unwrap();
    (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
}

#[test]
fn a_clock_has_a_number_a_name_and_a_label() {
    let times = ["0", "realtime", "CLOCK_REALTIME"].map(|clock| lsclocks(&["-t", clock]).0);
    let seconds = times.map(|time| time.trim_end().split_once('.').unwrap().0.parse::<i64>().unwrap());
    assert!(seconds[0] > 1_700_000_000 && seconds[2] - seconds[0] <= 5, "{seconds:?}");
}

#[test]
fn a_process_has_a_clock_of_its_own() {
    let pid = std::process::id().to_string();
    let quiet = ["--no-discover-rtc", "--no-discover-dynamic", "-rno", "TYPE,ID,NAME,CLOCK", "-c", &pid];
    let (shown, error) = lsclocks(&quiet);
    if cfg!(target_os = "linux") {
        assert_eq!(shown.lines().last(), Some(format!("cpu  {pid} ").as_str()), "{error}");
        assert_eq!(shown.lines().count(), 10);
    } else {
        assert!(error.starts_with(&format!("lsclocks: Could not get CPU clock of process {pid}: ")), "{error}");
    }
}
