//! What only a client on a terminal, or another user, can show: the editor of a buffer, and who may only look.
use bu_sys::terminal::Winsize;
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::AsFd,
        unix::{fs::PermissionsExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// A server in a folder of its own.
struct Server(PathBuf);

impl Server {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("attached-{name}-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        let server = Self(folder);
        let made = server.command(&["new-session", "-d", "-s", "main", "-x", "80", "-y", "24", "cat"]).env("SECRET", "of-the-owner").status().unwrap();
        assert!(made.success());
        server
    }

    fn command(&self, words: &[&str]) -> Command {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tmux"));
        child.arg("-S").arg(self.0.join("s")).args(["-f", "/dev/null"]).args(words);
        child.env_remove("TMUX").env("HOME", &self.0).env("SHELL", "/bin/sh").env("TERM", "xterm-256color").env("LC_ALL", "C.UTF-8").current_dir(&self.0);
        child
    }

    /// All that a command writes.
    fn run(&self, words: &[&str]) -> String { said(&mut self.command(words)) }

    /// A client on a terminal of its own, which somebody reads.
    fn attach(&self) -> (Child, File) {
        let (master, slave) = bu_sys::process::terminal_pair().unwrap();
        let (master, slave) = (File::from(master), File::from(slave));
        bu_sys::terminal::set_window_size(master.as_fd(), &Winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 }).unwrap();
        let mut child = self.command(&["attach-session"]);
        child.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave);
        bu_sys::launch::new_session(&mut child, true);
        let child = child.spawn().unwrap();
        let mut from = master.try_clone().unwrap();
        std::thread::spawn(move || { let mut buffer = [0; 4096]; while let Ok(1..) = from.read(&mut buffer) {} });
        self.wait_for(&["list-clients", "-F", "#{client_width}"], "80");
        (child, master)
    }

    fn wait_for(&self, words: &[&str], wanted: &str) {
        let start = Instant::now();
        loop {
            let said = self.run(words);
            if said.trim_end() == wanted { return; }
            assert!(start.elapsed() < Duration::from_secs(20), "{words:?}: {said:?} instead of {wanted:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.run(&["kill-server"]);
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn said(command: &mut Command) -> String {
    let output = command.stdin(Stdio::null()).output().unwrap();
    String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
}

#[test]
fn an_editor_gives_back_only_what_it_changed() {
    let server = Server::new("editor");
    // The buffer says what happens: it is changed, it is not, or somebody else has another text for it meanwhile.
    let script = "text=$(cat \"$1\")\ncase $text in\nadd) printf ' more' >> \"$1\";;\nlose) printf ' lost' >> \"$1\"; \"$TMUX_BIN\" -S \"$HOME/s\" set-buffer -b c newer;;\nesac\necho \"$text $1\" >> \"$HOME/done\"\n";
    fs::write(server.0.join("edit"), script).unwrap();
    server.run(&["set-environment", "-g", "TMUX_BIN", env!("CARGO_BIN_EXE_tmux")]);
    server.run(&["set-option", "-s", "editor", &format!("sh {}", server.0.join("edit").display())]);
    for (name, text) in [("a", "add"), ("b", "keep"), ("c", "lose")] { server.run(&["set-buffer", "-b", name, text]); }
    let (mut client, mut keys) = server.attach();
    server.run(&["choose-buffer", "-O", "name"]);
    let done = || fs::read_to_string(server.0.join("done")).unwrap_or_default();
    for count in 1..=3 {
        keys.write_all(b"e").unwrap();
        let start = Instant::now();
        while done().lines().count() < count { assert!(start.elapsed() < Duration::from_secs(20), "no editor came"); std::thread::sleep(Duration::from_millis(20)); }
        // The file goes when the box closes.
        let file = done().lines().last().and_then(|line| line.split_once(' ')).unwrap().1.to_owned();
        while Path::new(&file).exists() { assert!(start.elapsed() < Duration::from_secs(20), "{file} stays"); std::thread::sleep(Duration::from_millis(20)); }
        keys.write_all(b"j").unwrap();
    }
    let mut buffers: Vec<String> = server.run(&["list-buffers", "-F", "#{buffer_name} #{buffer_sample}"]).lines().map(str::to_owned).collect();
    buffers.sort();
    assert_eq!(buffers, ["a add more", "b keep", "c newer"]);
    server.run(&["detach-client"]);
    let _ = client.wait();
}

const NOBODY: u32 = 65534;

/// Only root can become another user, so without that there is nothing to try.
#[test]
fn another_user_does_what_the_rights_of_the_moment_say() {
    if bu_sys::user_ids().1 != 0 { return eprintln!("not tried without root"); }
    let server = Server::new("guest");
    fs::set_permissions(&server.0, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(server.0.join("s"), fs::Permissions::from_mode(0o777)).unwrap();
    server.run(&["new-window", "-d", "cat"]);
    let guest = |words: &[&str]| { let mut child = server.command(words); child.uid(NOBODY).gid(NOBODY).env("SECRET", "of-the-guest"); child };
    let control = |lines: &[&str], meanwhile: &dyn Fn()| {
        let mut child = guest(&["-C", "attach-session", "-t", "main"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        server.wait_for(&["list-clients", "-F", "#{client_user}"], "nobody");
        let mut input = child.stdin.take().unwrap();
        for line in lines { writeln!(input, "{line}").unwrap(); std::thread::sleep(Duration::from_millis(50)); }
        std::thread::sleep(Duration::from_millis(100));
        meanwhile();
        drop(input);
        let output = child.wait_with_output().unwrap();
        server.wait_for(&["list-clients"], "");
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(said(&mut guest(&["list-sessions"])).contains("access not allowed"));
    server.run(&["server-access", "-a", "nobody"]);
    server.run(&["server-access", "-r", "nobody"]);

    // Who may only look reads nothing of the owner's, and changes nothing.
    assert_eq!(said(&mut guest(&["list-clients", "-F", "#{SECRET}"])), "");
    assert_eq!(said(&mut guest(&["kill-server"])), "client is read-only\n");
    let heard = control(&["list-clients -F \"<$SECRET#{SECRET}#{E:SECRET}>\"", "INTRUDER=yes", "%if #(touch touched)", "%endif", "switch-client -t main:1", "rename-session other"], &|| {});
    assert!(heard.contains("\n<>\n") && !heard.contains("of-the-owner") && heard.contains("client is read-only"), "{heard}");
    assert_eq!(server.run(&["show-environment", "-g", "INTRUDER"]), "unknown variable: INTRUDER\n");
    assert!(!server.0.join("touched").exists());
    assert_eq!(server.run(&["list-windows", "-t", "main", "-f", "#{window_active}", "-F", "#{session_name} #{window_index}"]), "main 0\n");

    // What still waits when the rights go does not happen, whether some are left or none.
    let asks = "if-shell 'sleep 0.5' 'set-buffer -b late text'";
    for (rights, comes) in [("-w", true), ("-r", false), ("-d", false)] {
        server.run(&["server-access", "-a", "nobody"]);
        server.run(&["server-access", "-w", "nobody"]);
        control(&[asks], &|| { server.run(&["server-access", rights, "nobody"]); std::thread::sleep(Duration::from_millis(800)); });
        assert_eq!(server.run(&["delete-buffer", "-b", "late"]).is_empty(), comes, "{rights}");
    }
}
