//! A session in the process of the test. Its displays are the other ends of sockets, which nobody reads.
use super::*;
use crate::{model::{Display, Over}, windows::New};
use std::os::unix::net::UnixStream;

struct Tried { session: Session, folder: PathBuf, clients: Vec<UnixStream> }

impl Drop for Tried {
    fn drop(&mut self) {
        let ids: Vec<Id> = self.session.windows.keys().copied().collect();
        for id in ids { self.session.close_window(id); }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn hello(task: u32, flags: u32, size: (usize, usize), words: &[&str]) -> Hello {
    let mut fields = bu_mux::wire::Fields::default();
    fields.put(front::GREETING.as_bytes());
    for number in [task, flags] { fields.number(number); }
    for text in ["xterm", "/dev/test", "/"] { fields.put(text.as_bytes()); }
    for number in [size.0 as u32, size.1 as u32, 0, 0] { fields.number(number); }
    for _ in 0..3 { fields.put(b""); }
    fields.number(words.len() as u32);
    for word in words { fields.put(word.as_bytes()); }
    Hello::read(&fields.0).unwrap()
}

impl Tried {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("screen-{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("1.test");
        let listener = UnixListener::bind(&path).unwrap();
        let start = Start { name: "test".to_owned(), folder: folder.clone(), utf8: true, size: (80, 24), ..Start::default() };
        let mut session = Session::new(Poller::new().unwrap(), listener, path, start);
        for name in ["SYSSCREENRC", "SCREENRC"] { session.environment.insert(name.to_owned(), "/dev/null".to_owned()); }
        session.settings.hard_always = true;
        session.settings.hard = crate::model::Hard::Last;
        Self { session, folder, clients: Vec::new() }
    }

    /// One that has a window, in which nothing happens by itself.
    fn ready(name: &str) -> Self {
        let mut own = Self::new(name);
        own.session.start.words = vec!["cat".to_owned()];
        own.session.begin(None);
        assert!(own.session.ready);
        own
    }

    fn visit(&mut self) -> Id {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let id = self.session.counted() as Id;
        self.session.poller.add(ours.as_fd(), CLIENT | u64::from(id), Interest::Read).unwrap();
        self.session.visitors.insert(id, Visitor::new(id, Peer::new(ours), bu_sys::user_ids().0));
        self.clients.push(theirs);
        id
    }

    fn attach(&mut self, size: (usize, usize)) -> Id {
        let id = self.visit();
        self.session.greet(id, hello(front::ATTACH, front::UTF8, size, &[]));
        id
    }

    fn display(&mut self, id: Id) -> &mut Display { self.session.displays.get_mut(&id).unwrap() }

    /// Draw everything now, as if the terminal had shown all.
    fn draw(&mut self) {
        for display in self.session.displays.values_mut() {
            display.peer.shown(&u32::MAX.to_le_bytes());
            (display.draw_due, display.busy, display.dirty) = (false, false, true);
        }
        self.session.draw_displays_due();
    }

    fn command(&mut self, id: Id, line: &str) {
        let context = Context { sure: true, ..self.session.context_of(id) };
        self.session.run_line(&context, line);
    }

    fn window(&self) -> Id { *self.session.windows.keys().next().unwrap() }
}

#[test]
fn a_title_does_not_end_the_server() {
    let mut own = Tried::ready("title");
    own.session.settings.hard_string = "%h".to_owned();
    own.attach((80, 24));
    let window = own.window();
    own.session.feed_window(window, b"\x1b]2;\x0505=\x05+018446744073709551615=\x07");
    own.draw();
    own.session.feed_window(window, format!("\x1b]2;{}{}\x07", "\x05h".repeat(4), "\x051000n".repeat(70)).as_bytes());
    let place = crate::format::Place::of(Some(window));
    assert!(own.session.expand(place, "%h").0.len() <= 1 << 16);
}

#[test]
fn a_program_only_writes_text() {
    let mut own = Tried::ready("text");
    let id = own.attach((80, 24));
    let window = own.window();
    own.session.feed_window(window, b"\x1b]2;\x05n %n \x01\xc2\x9b\x07\x1bk$ |x%t\x05\x1b\\\x1b^one\x05n\xc2\x9btwo\x1b\\");
    let one = &own.session.windows[&window];
    assert_eq!((&one.hstatus[..], &one.title[..]), ("n %n ", "$ |x%t"));
    assert!(one.auto_title.is_none());
    assert_eq!(own.display(id).last_message, "onentwo");
}

#[test]
fn no_size_ends_the_server() {
    let mut own = Tried::ready("sizes");
    let id = own.attach((80, 24));
    let window = own.window();
    own.session.feed_window(window, "a wide 漢字 line and more\r\n".repeat(60).as_bytes());
    let sizes = || (0..=5).flat_map(|w| (0..=5).map(move |h| (w, h)));
    for commands in [
        &["copy"][..], &["split", "copy"], &["split -v", "copy"], &["split", "focus", "copy", "split -v"], &["split", "split -v", "focus", "colon 漢漢漢漢漢漢漢漢漢漢"], &["colon abc"], &["windowlist"], &["windowlist -b", "split"],
        &["displays"], &["help"], &["caption always", "caption top", "split -v", "split"], &["hardstatus alwaysfirstline %h%=%t%<%w", "split", "stuff"], &["width -w 3", "height -w 1", "copy"],
    ] {
        for size in sizes() {
            own.session.display_resized(id, (80, 24));
            for line in ["caption splitonly", "caption bottom", "hardstatus alwayslastline %w"].iter().chain(commands) { own.command(id, line); }
            own.draw();
            own.session.display_resized(id, size);
            own.draw();
            // Movements in copy mode, a line that is edited, and more regions while it is small.
            for keys in ["\x02", "\x06", "kkwbe$0HML", "\x15\x04", "9G", " l", "/a\r", "\x1b[<0;1;1M\x1b[<0;4;4m", "ab\x01\x01x"] {
                own.session.typed(id, keys.as_bytes());
                own.draw();
            }
            for line in ["split", "resize +1", "resize -h max", "focus up", "fit", "split -v", "resize =", "copy", "colon x", "bell"] { own.command(id, line); own.draw(); }
            own.session.feed_window(window, "漢x\r\n\x1b[5;5H\x1b[2;3rab\x1b[L\x1b[M\x1b[4P\x1b[4@\t\x1b[Z\x1b[r\x1b[A".as_bytes());
            own.draw();
            own.session.display_resized(id, (size.1, size.0));
            own.draw();
            own.session.display_resized(id, (80, 24));
            own.draw();
            let display = own.display(id);
            display.layout.only();
            display.region_mut().over.clear();
            (display.message, display.layout.captions) = (None, false);
            own.session.settle_held(window);
            own.command(id, "select 0");
            assert!(own.session.windows.contains_key(&window), "{commands:?} {size:?}");
        }
    }
}

#[test]
fn copy_mode_stays_in_a_window_that_shrinks() {
    let mut own = Tried::ready("copy");
    let id = own.attach((80, 24));
    own.command(id, "split");
    own.command(id, "copy");
    own.draw();
    own.session.display_resized(id, (80, 3));
    own.draw();
    assert!(matches!(own.display(id).over(), Some(Over::Copy(_))));
}

#[test]
fn a_display_that_stands_still_costs_little() {
    let mut own = Tried::ready("flood");
    let id = own.attach((80, 24));
    let window = own.window();
    let string = [b"\x1bP", &[b'x'; 200][..], b"\x1b\\\x1bg"].concat().repeat(300);
    for _ in 0..500 { own.session.feed_window(window, &string); }
    assert!(own.display(id).peer.waiting() < 20 << 20, "{}", own.display(id).peer.waiting());
    // Later it is drawn again as a whole.
    own.display(id).dirty = false;
    own.draw();
    assert!(own.display(id).shown.is_some());
}

#[test]
fn a_number_is_only_that_of_a_window() {
    let mut own = Tried::ready("numbers");
    own.session.new_window(&Context::default(), New { words: vec!["cat".to_owned()], title: Some("3d-render".to_owned()), number: Some(5), ..New::default() }).unwrap();
    assert_eq!((own.session.window_named("3"), own.session.window_named("3d").is_some(), own.session.window_named("5").is_some()), (None, true, true));
    let context = Context { from: "-X".to_owned(), ..Context::default() };
    own.session.run_line(&context, "at 3 kill");
    assert_eq!(own.session.windows.len(), 2);
    own.session.run_line(&context, "at 3d kill");
    assert_eq!(own.session.windows.len(), 1);
}

#[test]
fn words_of_a_shell_are_not_expanded_again() {
    let mut own = Tried::ready("words");
    let id = own.visit();
    let words = ["screen", "echo", "$d", "^foo", "\\101"];
    own.session.greet(id, hello(front::COMMAND, front::WITHIN, (80, 24), &words));
    let last = own.session.windows.values().max_by_key(|window| window.id).unwrap();
    assert_eq!(last.words, words[1..]);
    let id = own.visit();
    own.session.greet(id, hello(front::COMMAND, 0, (80, 24), &["title", "^b\\101$STY"]));
    assert!(own.session.windows.values().any(|window| window.title == "Atest"));
}

#[test]
fn a_stranger_is_not_the_first_client() {
    let mut own = Tried::new("first");
    own.session.start.words = vec!["cat".to_owned()];
    let looks = own.visit();
    own.session.lose(looks);
    assert!(!own.session.is_over());
    // Someone else attaches before the one that started the session does, and has to wait.
    let early = own.visit();
    own.session.greet(early, hello(front::ATTACH, 0, (80, 24), &[]));
    assert!(!own.session.ready && own.session.displays.is_empty());
    let first = own.visit();
    own.session.greet(first, hello(front::ATTACH, front::FIRST, (80, 24), &[]));
    assert!(own.session.ready && own.session.displays.contains_key(&first) && own.session.displays.contains_key(&early));
}

#[test]
fn a_password_comes_before_all() {
    let mut own = Tried::ready("password");
    own.session.settings.password = Some("$6$x$y".to_owned());
    let id = own.attach((80, 24));
    own.session.lend_back(id, true);
    own.session.came_back(id);
    assert!(own.display(id).stopped);
}

#[test]
fn a_button_comes_up_where_it_went_down() {
    let mut own = Tried::ready("mouse");
    let id = own.attach((80, 24));
    own.command(id, "mousetrack on");
    own.command(id, "split");
    let window = own.window();
    own.session.feed_window(window, b"\x1b[?1000h\x1b[?1006h");
    let mut seen = String::new();
    for (button, y, released) in [(0, 2, false), (0, 18, true)] {
        own.session.mouse(id, crate::mouse::Event { button, x: 4, y, released });
        std::thread::sleep(Duration::from_millis(200));
        own.session.read_window(window);
        let window = &own.session.windows[&window];
        seen = own.session.window_text(window, true);
    }
    // The upper region has ten rows.
    assert!(seen.contains("[<0;5;3M") && seen.contains("[<0;5;10m"), "{seen}");
}
