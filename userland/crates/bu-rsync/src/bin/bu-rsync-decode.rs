//! Says what is in recordings of `reference/relay.py`: `bu-rsync-decode [-q] FILE...`
use bu_rsync::explain::explain;
use bu_rsync::record::Recording;

fn main() {
    let mut quiet = false;
    let mut bad = false;
    for name in std::env::args_os().skip(1) {
        if name == "-q" {
            quiet = true;
            continue;
        }
        let shown = std::path::Path::new(&name).display();
        let bytes = match std::fs::read(&name) {
            Ok(bytes) => bytes,
            Err(e) => {
                bu_sys::eprintln!("bu-rsync-decode: {shown}: {e}");
                bad = true;
                continue;
            }
        };
        let recording = match Recording::read(&bytes) {
            Ok(recording) => recording,
            Err(e) => {
                bu_sys::eprintln!("bu-rsync-decode: {shown}: {e}");
                bad = true;
                continue;
            }
        };
        let it = explain(&recording);
        let args: Vec<_> = recording.args.iter().map(|arg| String::from_utf8_lossy(arg)).collect();
        let proven = it.sent.iter().filter(|sent| sent.proven == Some(true)).count();
        let wrong = it.sent.iter().filter(|sent| sent.proven == Some(false)).count();
        if !quiet {
            bu_sys::println!("{shown}: {}", args.join(" "));
            for line in &it.lines {
                bu_sys::println!("{} {:6} {}", if line.client { '>' } else { '<' }, line.at, line.what);
            }
        }
        let files: usize = it.lists.iter().map(|list| list.entries.len()).sum();
        bu_sys::println!(
            "{shown}: {} files, {} sent, {proven} sums right, {wrong} wrong",
            files,
            it.sent.len()
        );
        bad |= wrong > 0;
        if let Some((client, fault)) = it.fault {
            bad = true;
            let side = recording.side(client);
            let near = &side[fault.at.min(side.len())..side.len().min(fault.at + 48)];
            let near: String = near.iter().map(|b| format!(" {b:02x}")).collect();
            let who = if client { '>' } else { '<' };
            bu_sys::println!("{shown}: NOT READ: {who} {fault}:{near}");
        }
    }
    std::process::exit(i32::from(bad));
}
