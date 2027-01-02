//! A session in the process of the test. Its displays are the other ends of sockets, which nobody reads.
use super::*;
use crate::{
    model::{Display, Over},
    windows::New,
};
use std::os::unix::net::UnixStream;

struct Tried {
    session: Session,
    folder: PathBuf,
    clients: Vec<UnixStream>,
}

impl Drop for Tried {
    fn drop(&mut self) {
        let ids: Vec<Id> = self.session.windows.keys().copied().collect();
        for id in ids {
            self.session.close_window(id);
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn hello(task: u32, flags: u32, size: (usize, usize), words: &[&str]) -> Hello {
    let mut fields = bu_mux::wire::Fields::default();
    fields.put(front::GREETING.as_bytes());
    for number in [task, flags] {
        fields.number(number);
    }
    for text in ["xterm", "/dev/test", "/"] {
        fields.put(text.as_bytes());
    }
    for number in [size.0 as u32, size.1 as u32, 0, 0] {
        fields.number(number);
    }
    for _ in 0..3 {
        fields.put(b"");
    }
    fields.number(words.len() as u32);
    for word in words {
        fields.put(word.as_bytes());
    }
    Hello::read(&fields.0).unwrap()
}

impl Tried {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("screen-{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("1.test");
        let listener = UnixListener::bind(&path).unwrap();
        let start = Start {
            name: "test".to_owned(),
            folder: folder.clone(),
            size: (80, 24),
            ..Start::default()
        };
        let mut session = Session::new(Poller::new().unwrap(), listener, path, start);
        for name in ["SYSSCREENRC", "SCREENRC"] {
            session
                .environment
                .insert(name.to_owned(), "/dev/null".to_owned());
        }
        session.settings.hard_always = true;
        session.settings.hard = crate::model::Hard::Last;
        Self {
            session,
            folder,
            clients: Vec::new(),
        }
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
        self.session
            .poller
            .add(ours.as_fd(), CLIENT | u64::from(id), Interest::Read)
            .unwrap();
        self.session
            .visitors
            .insert(id, Visitor::new(id, Peer::new(ours), bu_sys::user_ids().0));
        self.clients.push(theirs);
        id
    }

    fn attach(&mut self, size: (usize, usize)) -> Id {
        let id = self.visit();
        self.session.greet(
            id,
            hello(
                front::ATTACH,
                crate::encoding::Encoding::UTF8.number() << front::ENCODING,
                size,
                &[],
            ),
        );
        id
    }

    fn display(&mut self, id: Id) -> &mut Display {
        self.session.displays.get_mut(&id).unwrap()
    }

    /// Draw everything now, as if the terminal had shown all.
    fn draw(&mut self) {
        for display in self.session.displays.values_mut() {
            display.peer.shown(&u32::MAX.to_le_bytes());
            (display.draw_due, display.busy, display.dirty) = (false, false, true);
        }
        self.session.draw_displays_due();
    }

    fn command(&mut self, id: Id, line: &str) {
        let context = Context {
            sure: true,
            ..self.session.context_of(id)
        };
        self.session.run_line(&context, line);
    }

    fn window(&self) -> Id {
        *self.session.windows.keys().next().unwrap()
    }
}

#[test]
fn a_title_does_not_end_the_server() {
    let mut own = Tried::ready("title");
    own.session.settings.hard_string = "%h".to_owned();
    own.attach((80, 24));
    let window = own.window();
    own.session
        .feed_window(window, b"\x1b]2;\x0505=\x05+018446744073709551615=\x07");
    own.draw();
    own.session.feed_window(
        window,
        format!("\x1b]2;{}{}\x07", "\x05h".repeat(4), "\x051000n".repeat(70)).as_bytes(),
    );
    let place = crate::format::Place::of(Some(window));
    assert!(own.session.expand(place, "%h").0.len() <= 1 << 16);
}

/// A display whose frames are made of the rows that changed has what one has that is drawn whole each time.
#[test]
fn some_rows_make_a_whole_frame() {
    let mut own = Tried::ready("rows");
    own.session.settings.hard = crate::model::Hard::Ignore;
    let (quick, whole) = (own.attach((80, 24)), own.attach((80, 24)));
    let window = own.window();
    for text in [
        "one\r\n",
        "two\x1b[31m red\r\n\n\n",
        "\x1b[5;9r\x1b[9H\n\n",
        "\x1b[r\x1b[24H\n\n\n",
        "\x1b[HA\x1b[24HZ",
        "\x1b[4:3m\u{8a9e}e\u{301}",
        "\x1b[?5hx",
        "\x1b[?5l\x1b[3L",
        "\x1b[H\x1bM\x1bM\x1b[2;3H",
        "\x1b[2J",
        "end",
    ] {
        own.session.feed_window(window, text.as_bytes());
        own.display(whole).seen = None;
        own.draw();
        assert!(own.display(quick).seen.is_some());
        assert!(
            own.session.displays[&quick].shown == own.session.displays[&whole].shown,
            "{text:?}"
        );
        assert!(
            own.session.displays[&quick]
                .shown
                .as_ref()
                .is_some_and(|shown| shown.cells == own.session.displays[&quick].spare),
            "{text:?}"
        );
    }
}

#[test]
fn a_program_only_writes_text() {
    let mut own = Tried::ready("text");
    let id = own.attach((80, 24));
    let window = own.window();
    own.session.feed_window(
        window,
        b"\x1b]2;\x05n %n \x01\xc2\x9b\x07\x1bk$ |x%t\x05\x1b\\\x1b^one\x05n\xc2\x9btwo\x1b\\",
    );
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
    own.session.feed_window(
        window,
        "a wide 漢字 line and more\r\n".repeat(60).as_bytes(),
    );
    let sizes = || (0..=5).flat_map(|w| (0..=5).map(move |h| (w, h)));
    for commands in [
        &["copy"][..],
        &["split", "copy"],
        &["split -v", "copy"],
        &["split", "focus", "copy", "split -v"],
        &["split", "split -v", "focus", "colon 漢漢漢漢漢漢漢漢漢漢"],
        &["colon abc"],
        &["windowlist"],
        &["windowlist -b", "split"],
        &["displays"],
        &["help"],
        &["caption always", "caption top", "split -v", "split"],
        &["hardstatus alwaysfirstline %h%=%t%<%w", "split", "stuff"],
        &["width -w 3", "height -w 1", "copy"],
    ] {
        for size in sizes() {
            own.session.display_resized(id, (80, 24));
            for line in [
                "caption splitonly",
                "caption bottom",
                "hardstatus alwayslastline %w",
            ]
            .iter()
            .chain(commands)
            {
                own.command(id, line);
            }
            own.draw();
            own.session.display_resized(id, size);
            own.draw();
            // Movements in copy mode, a line that is edited, and more regions while it is small.
            for keys in [
                "\x02",
                "\x06",
                "kkwbe$0HML",
                "\x15\x04",
                "9G",
                " l",
                "/a\r",
                "\x1b[<0;1;1M\x1b[<0;4;4m",
                "ab\x01\x01x",
            ] {
                own.session.typed(id, keys.as_bytes());
                own.draw();
            }
            for line in [
                "split",
                "resize +1",
                "resize -h max",
                "focus up",
                "fit",
                "split -v",
                "resize =",
                "copy",
                "colon x",
                "bell",
            ] {
                own.command(id, line);
                own.draw();
            }
            own.session.feed_window(
                window,
                "漢x\r\n\x1b[5;5H\x1b[2;3rab\x1b[L\x1b[M\x1b[4P\x1b[4@\t\x1b[Z\x1b[r\x1b[A"
                    .as_bytes(),
            );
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
            assert!(
                own.session.windows.contains_key(&window),
                "{commands:?} {size:?}"
            );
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
    let string = [b"\x1bP", &[b'x'; 200][..], b"\x1b\\\x1bg"]
        .concat()
        .repeat(300);
    for _ in 0..500 {
        own.session.feed_window(window, &string);
    }
    assert!(
        own.display(id).peer.waiting() < 20 << 20,
        "{}",
        own.display(id).peer.waiting()
    );
    // Later it is drawn again as a whole.
    own.display(id).dirty = false;
    own.draw();
    assert!(own.display(id).shown.is_some());
}

#[test]
fn a_number_is_only_that_of_a_window() {
    let mut own = Tried::ready("numbers");
    own.session
        .new_window(
            &Context::default(),
            New {
                words: vec!["cat".to_owned()],
                title: Some("3d-render".to_owned()),
                number: Some(5),
                ..New::default()
            },
        )
        .unwrap();
    assert_eq!(
        (
            own.session.window_named("3"),
            own.session.window_named("3d").is_some(),
            own.session.window_named("5").is_some()
        ),
        (None, true, true)
    );
    let context = Context {
        from: "-X".to_owned(),
        ..Context::default()
    };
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
    own.session
        .greet(id, hello(front::COMMAND, front::WITHIN, (80, 24), &words));
    let last = own
        .session
        .windows
        .values()
        .max_by_key(|window| window.id)
        .unwrap();
    assert_eq!(last.words, words[1..]);
    let id = own.visit();
    own.session.greet(
        id,
        hello(front::COMMAND, 0, (80, 24), &["title", "^b\\101$STY"]),
    );
    assert!(own
        .session
        .windows
        .values()
        .any(|window| window.title == "Atest"));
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
    own.session
        .greet(early, hello(front::ATTACH, 0, (80, 24), &[]));
    assert!(!own.session.ready && own.session.displays.is_empty());
    let first = own.visit();
    own.session
        .greet(first, hello(front::ATTACH, front::FIRST, (80, 24), &[]));
    assert!(
        own.session.ready
            && own.session.displays.contains_key(&first)
            && own.session.displays.contains_key(&early)
    );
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

/// What a program got, which the terminal of its window shows.
fn seen(own: &mut Tried, window: Id) -> String {
    std::thread::sleep(Duration::from_millis(200));
    own.session.read_window(window);
    own.session
        .window_text(&own.session.windows[&window], true)
        .split_whitespace()
        .collect()
}

const DOWN: bool = false;
const UP: bool = true;

/// Two regions. The upper one has ten rows and the focus, and a program that wants the mouse. The lower one shows another
/// window with such a program.
fn two_regions(name: &str) -> (Tried, Id, Id, Id) {
    let mut own = Tried::ready(name);
    let id = own.attach((80, 24));
    let first = own.window();
    for line in ["mousetrack on", "split", "focus", "screen cat", "focus"] {
        own.command(id, line);
    }
    let second = *own.session.windows.keys().next_back().unwrap();
    for window in [first, second] {
        own.session.feed_window(window, b"\x1b[?1002h\x1b[?1006h");
    }
    own.draw();
    (own, id, first, second)
}

fn mouse(own: &mut Tried, id: Id, events: &[(u8, usize, bool)]) {
    for &(button, y, released) in events {
        own.session.typed(
            id,
            format!(
                "\x1b[<{button};5;{}{}",
                y + 1,
                if released { 'm' } else { 'M' }
            )
            .as_bytes(),
        );
        own.draw();
    }
}

#[test]
fn a_press_belongs_to_its_window() {
    let (mut own, id, first, second) = two_regions("mouse");
    mouse(
        &mut own,
        id,
        &[(0, 2, DOWN), (32, 5, DOWN), (32, 14, DOWN), (0, 18, UP)],
    );
    assert_eq!(
        seen(&mut own, first),
        "^[[<0;5;3M^[[<32;5;6M^[[<32;5;10M^[[<0;5;10m"
    );
    assert_eq!(seen(&mut own, second), "");
    // The end of it chose the lower region.
    assert_eq!(own.display(id).window(), Some(second));
    // One that began where no program hears of it is not told to the one that it comes to.
    mouse(&mut own, id, &[(0, 2, DOWN), (32, 15, DOWN), (0, 15, UP)]);
    assert_eq!(seen(&mut own, second), "");
}

#[test]
fn a_press_lasts_until_the_last_button_is_up() {
    let (mut own, id, first, second) = two_regions("buttons");
    mouse(
        &mut own,
        id,
        &[
            (0, 2, DOWN),
            (32, 14, DOWN),
            (2, 14, DOWN),
            (0, 15, UP),
            (34, 3, DOWN),
            (2, 18, UP),
        ],
    );
    assert_eq!(
        seen(&mut own, first),
        "^[[<0;5;3M^[[<32;5;10M^[[<2;5;10M^[[<0;5;10m^[[<34;5;4M^[[<2;5;10m"
    );
    assert_eq!(
        (seen(&mut own, second), own.display(id).window()),
        (String::new(), Some(second))
    );
}

#[test]
fn a_press_ends_with_its_window() {
    let (mut own, id, first, second) = two_regions("ended");
    mouse(&mut own, id, &[(0, 2, DOWN), (32, 5, DOWN)]);
    own.session.close_window(first);
    own.draw();
    mouse(&mut own, id, &[(32, 6, DOWN), (0, 6, UP)]);
    assert_eq!(seen(&mut own, second), "");
    // The next one is that of the window that is there now.
    let window = own.display(id).window().unwrap();
    mouse(&mut own, id, &[(0, 2, DOWN), (0, 2, UP)]);
    assert_eq!(
        (window, seen(&mut own, window)),
        (second, "^[[<0;5;3M^[[<0;5;3m".to_owned())
    );
}

/// Another window comes in the middle of a press, one that does not want the mouse.
#[test]
fn the_end_of_a_press_is_not_typed() {
    let mut own = Tried::ready("typed");
    let id = own.attach((80, 24));
    let first = own.window();
    own.session.feed_window(first, b"\x1b[?1000h\x1b[?1006h");
    own.draw();
    mouse(&mut own, id, &[(0, 2, DOWN)]);
    own.command(id, "screen cat");
    own.draw();
    mouse(&mut own, id, &[(0, 4, UP)]);
    let second = own.display(id).window().unwrap();
    assert_eq!(
        (seen(&mut own, second), seen(&mut own, first)),
        (String::new(), "^[[<0;5;3M^[[<0;5;3m".to_owned())
    );
    assert_eq!(own.display(id).mouse_now, 0);
}

/// All that the client of the last display got: the bytes for its terminal, and the last message.
fn heard(own: &mut Tried) -> (String, Option<String>) {
    own.session.settle();
    let client = own.clients.last().unwrap();
    client.set_nonblocking(true).unwrap();
    let (mut frames, mut bytes, mut last) = (bu_mux::wire::Frames::default(), Vec::new(), None);
    loop {
        let more = matches!(frames.read(client), Ok(1..));
        while let Ok(Some((kind, body))) = frames.next() {
            match kind {
                Kind::Output => bytes.extend(body),
                Kind::Exit => {
                    let mut fields = Taken(&body);
                    fields.number();
                    last = fields.text();
                }
                _ => {}
            }
        }
        if !more {
            return (String::from_utf8_lossy(&bytes).into_owned(), last);
        }
        own.session.settle();
    }
}

#[test]
fn a_display_that_falls_behind_gets_all_modes_again() {
    let mut own = Tried::ready("behind");
    let id = own.attach((80, 24));
    let first = own.window();
    own.session
        .feed_window(first, b"\x1b[?1002h\x1b[?1006h\x1b[?2004h");
    own.draw();
    assert!(heard(&mut own).0.contains("\x1b[?1002h"));
    let string = [b"\x1bP", &[b'x'; 200][..], b"\x1b\\"].concat().repeat(300);
    for _ in 0..500 {
        own.session.feed_window(first, &string);
    }
    own.command(id, "screen cat");
    // The flood is over, and the terminal catches up.
    heard(&mut own);
    own.draw();
    let bytes = heard(&mut own).0;
    for mode in [
        "\x1b[?1000l",
        "\x1b[?1002l",
        "\x1b[?2004l",
        "\x1b[?1h",
        "\x1b=",
    ] {
        assert!(bytes.contains(mode), "{mode:?} in {bytes:?}");
    }
    // The same for one that it leaves while nothing is known of it.
    own.display(id).shown = None;
    let end = String::from_utf8(own.display(id).leave_bytes()).unwrap();
    assert!(
        end.contains("\x1b[?1000l") && end.contains("\x1b[?2004l") && end.contains("\x1b[?25h"),
        "{end:?}"
    );
}

#[test]
fn a_blanked_display_sends_no_mouse() {
    let mut own = Tried::ready("blank");
    let id = own.attach((80, 24));
    let window = own.window();
    own.session.feed_window(window, b"\x1b[?1003h");
    own.draw();
    heard(&mut own);
    own.command(id, "blanker");
    assert!(heard(&mut own).0.contains("\x1b[?1003l"));
    own.session.typed(id, b"x");
    own.draw();
    assert!(heard(&mut own).0.contains("\x1b[?1003h"));
}

/// Each case is one that the original was asked about.
#[test]
fn a_window_keeps_its_own_size_while_it_is_shown() {
    let mut own = Tried::ready("width");
    let id = own.attach((80, 24));
    let window = own.window();
    own.session
        .new_window(
            &Context::default(),
            New {
                words: vec!["cat".to_owned()],
                ..New::default()
            },
        )
        .unwrap();
    for (commands, wanted) in [
        (&["caption string x"][..], (132, 24)),
        (&["hardstatus string x"], (132, 24)),
        (&["hardstatus alwaysignore"], (132, 24)),
        (&["title x"], (132, 24)),
        (&["select 0"], (132, 24)),
        (&["caption top", "caption bottom"], (132, 24)),
        (&["caption splitonly"], (80, 24)),
        (&["redisplay"], (80, 24)),
        (&["fit"], (80, 24)),
        (&["select 1", "select 0"], (80, 24)),
        (&["split", "only"], (80, 24)),
        (&["blanker"], (80, 24)),
        (&["split", "width -w 132", "focus", "focus"], (132, 11)),
        (&["split", "width -w 132", "resize +0"], (132, 11)),
        (&["split", "width -w 132", "resize +1"], (80, 12)),
        (
            &["split", "width -w 132", "focus", "select 1", "focus"],
            (132, 11),
        ),
        (
            &[
                "hardstatus alwayslastline",
                "width -w 132",
                "hardstatus alwaysfirstline",
            ],
            (80, 23),
        ),
        (&["hardstatus alwayslastline"], (80, 23)),
    ] {
        for line in [
            "only",
            "hardstatus alwaysignore",
            "redisplay",
            "width -w 132",
        ]
        .iter()
        .chain(commands)
        {
            own.command(id, line);
            if *line == "blanker" {
                own.session.typed(id, b"x");
            }
        }
        assert_eq!(own.session.windows[&window].size(), wanted, "{commands:?}");
    }
    own.command(id, "only");
    own.command(id, "width -w 132");
    let other = own.attach((90, 24));
    own.session.detach(other, Leave::Detached);
    assert_eq!(own.session.windows[&window].size(), (132, 23));
    own.session.display_resized(id, (100, 24));
    assert_eq!(own.session.windows[&window].size(), (100, 23));
}

/// Each way to write the register `.`, and what each way to read it finds then, as the original answered.
#[test]
fn the_paste_buffer_is_the_register_of_a_dot() {
    let mut own = Tried::ready("registers");
    let id = own.attach((80, 24));
    let window = own.window();
    let (file, out) = (own.folder.join("file"), own.folder.join("out"));
    std::fs::write(&file, "FILE").unwrap();
    let fills = [
        (vec!["register . NEW".to_owned()], "NEW", ""),
        (vec![format!("readbuf {}", file.display())], "FILE", ""),
        (vec![format!("readreg . {}", file.display())], "", "FILE"),
        (
            vec!["register . NEW".to_owned(), "readreg .".to_owned()],
            "NEW",
            "NEW",
        ),
        (
            vec![
                format!("readreg . {}", file.display()),
                "register . NEW".to_owned(),
            ],
            "NEW",
            "FILE",
        ),
        (vec!["paste a .".to_owned()], "AAA", ""),
    ];
    let mut before = String::new();
    for (writes, pasted, processed) in fills {
        for (read, wanted) in [
            (&["paste ."][..], pasted),
            (&["paste . b", "register . x", "paste b"], pasted),
            (&["readreg b", "process b"], pasted),
            (&["process ."], processed),
        ] {
            own.session.users[0].buffer.clear();
            own.session.registers.clear();
            own.command(id, "register a AAA");
            for line in writes
                .iter()
                .map(String::as_str)
                .chain(read.iter().copied())
            {
                own.command(id, line);
            }
            before += wanted;
            assert_eq!(seen(&mut own, window), before, "{writes:?} {read:?}");
        }
        let _ = std::fs::remove_file(&out);
        own.session.users[0].buffer.clear();
        own.command(id, "register a AAA");
        for line in &writes {
            own.command(id, line);
        }
        own.command(id, &format!("writebuf {}", out.display()));
        assert_eq!(
            std::fs::read_to_string(&out).unwrap_or_default(),
            pasted,
            "{writes:?}"
        );
    }
    // Copy mode writes it too.
    own.session.feed_window(window, b"\r\nCPY");
    own.command(id, "copy");
    for key in "0 $ ".bytes() {
        own.session.typed(id, &[key]);
    }
    assert_eq!(own.session.users[0].buffer, b"CPY");
}

/// A pipe that is full, with someone who can read it. The answer has also what is in it already.
fn full_pipe(own: &mut Tried, id: Id) -> (std::fs::File, usize) {
    use std::io::Write;
    let path = own.folder.join("pipe");
    assert!(std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut other = std::os::unix::fs::OpenOptionsExt::custom_flags(
        std::fs::OpenOptions::new().write(true),
        bu_sys::OpenFlags::NONBLOCK as i32,
    )
    .open(&path)
    .unwrap();
    let mut count = 0;
    while let Ok(more) = other.write(&[b'-'; 512]) {
        count += more;
    }
    pipe.flush().unwrap();
    for line in [format!("logfile {}", path.display()), "log on".to_owned()] {
        own.command(id, &line);
    }
    (pipe, count)
}

/// Let the time pass for the server.
fn pass(own: &mut Tried, until: impl Fn(&Session) -> bool) -> Duration {
    let begin = Instant::now();
    while !until(&own.session) {
        assert!(begin.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(10));
        own.session.ring();
        own.session.settle();
    }
    begin.elapsed()
}

#[test]
fn a_log_is_written_to_its_end_after_its_window() {
    use std::io::Read;
    let mut own = Tried::ready("rest");
    let id = own.attach((80, 24));
    let (mut pipe, count) = full_pipe(&mut own, id);
    let window = own.window();
    own.session.feed_window(window, b"the last words");
    let begin = Instant::now();
    // The session ends with the window, and yet it waits.
    own.session.close_window(window);
    own.session.settle();
    assert!(
        begin.elapsed() < Duration::from_secs(1)
            && own.session.leaving
            && !own.session.is_over()
            && heard(&mut own).1.is_none()
    );
    let mut bytes = vec![0; count];
    pipe.read_exact(&mut bytes).unwrap();
    pass(&mut own, |session| session.leaves_at.is_some());
    let mut bytes = [0; 14];
    pipe.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"the last words");
    assert_eq!(
        heard(&mut own).1.as_deref(),
        Some("[screen is terminating]")
    );
}

#[test]
fn what_a_log_lacks_is_told() {
    let mut own = Tried::ready("lost");
    let id = own.attach((80, 24));
    let (_pipe, _) = full_pipe(&mut own, id);
    let window = own.window();
    // The session goes on with another window.
    own.command(id, "screen cat");
    own.command(id, "log on");
    own.session.feed_window(window, b"the last words");
    own.session.close_window(window);
    assert!(
        pass(&mut own, |session| session.displays[&id]
            .last_message
            .contains("lacks its last 14 bytes"))
            < Duration::from_secs(5)
    );
    // It ends, and someone who asked for that waits for the answer.
    let window = own.window();
    own.session.feed_window(window, b"more");
    let asks = own.visit();
    own.session
        .greet(asks, hello(front::COMMAND, 0, (80, 24), &["quit"]));
    own.session.settle();
    assert!(own.session.leaving && !own.session.visitors[&asks].ending);
    pass(&mut own, |session| session.leaves_at.is_some());
    assert!(heard(&mut own)
        .1
        .is_some_and(|text| text.contains("lacks its last 4 bytes")));
    own.clients.pop();
    let last = heard(&mut own).1.unwrap();
    assert!(
        last.starts_with("[screen is terminating]\nLogfile ")
            && last.ends_with("lacks its last 4 bytes: Nobody reads it"),
        "{last}"
    );
}

/// Without a display, whoever ends the session later hears of the log of a window that closed before.
#[test]
fn what_a_log_lacks_is_kept_until_the_end() {
    let mut own = Tried::ready("kept");
    let id = own.attach((80, 24));
    let (_pipe, _) = full_pipe(&mut own, id);
    let window = own.window();
    own.command(id, "screen cat");
    own.session.detach(id, Leave::Detached);
    own.session.settle();
    own.session.feed_window(window, b"the last words");
    own.session.close_window(window);
    pass(&mut own, |session| session.closing.is_empty());
    let asks = own.visit();
    own.session
        .greet(asks, hello(front::COMMAND, 0, (80, 24), &["quit"]));
    own.session.settle();
    let last = heard(&mut own);
    assert!(
        last.1
            .as_ref()
            .is_some_and(|text| text.contains("lacks its last 14 bytes")),
        "{:?} {:?}",
        last.1,
        own.session.lost
    );
}

/// A log that is switched on again comes after what the last one has yet to write.
#[test]
fn a_log_goes_on_in_its_order() {
    use std::io::Read;
    let mut own = Tried::ready("order");
    let id = own.attach((80, 24));
    let (mut pipe, count) = full_pipe(&mut own, id);
    let window = own.window();
    own.session.feed_window(window, b"one ");
    for line in ["log off", "log on"] {
        own.command(id, line);
    }
    own.session.feed_window(window, b"two");
    pipe.read_exact(&mut vec![0; count]).unwrap();
    own.command(id, "log off");
    pass(&mut own, |session| session.closing.is_empty());
    let mut bytes = [0; 7];
    pipe.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"one two");
}

/// A session with a window that has a text, a title of its program, and a second user at a display.
fn shared(name: &str) -> (Tried, Id, Id, Id) {
    let mut own = Tried::ready(name);
    let (owner, guest) = (own.attach((80, 24)), own.attach((80, 24)));
    own.command(owner, "acladd guest");
    own.display(guest).user = 1;
    let window = own.window();
    own.command(owner, "title given");
    own.session
        .feed_window(window, b"\x1bksecret-title\x1b\\secret-text\x1b[?1000h");
    (own, owner, guest, window)
}

fn picture(own: &mut Tried, id: Id) -> String {
    own.draw();
    crate::format::plain(&own.session.displays[&id].shown.as_ref().unwrap().cells)
}

#[test]
fn who_may_not_read_sees_nothing_of_a_window() {
    let (mut own, owner, guest, window) = shared("read");
    let saved = own.folder.join("saved");
    own.session.settings.hard_string = "%t %w %h".to_owned();
    own.command(owner, "hstatus secret-status");
    assert!(picture(&mut own, guest).contains("secret-text"));
    // The right goes while the user looks back in copy mode, too.
    own.command(guest, "copy");
    assert!(own.session.displays[&guest].region().copies());
    own.command(owner, "aclchg guest -r 0");
    assert!(!own.session.displays[&guest].region().copies());
    let look = |own: &mut Tried, what: &str| {
        let text = picture(own, guest);
        assert!(!text.contains("secret"), "{what}: {text}");
        text
    };
    assert!(look(&mut own, "a window").contains("window 0: read permission denied (user guest)"));
    assert_eq!(own.session.displays[&guest].mouse_now, 0);
    for command in [
        "copy",
        "history",
        &format!("hardcopy {}", saved.display()),
        &format!("logfile {}", saved.display()),
        "log on",
        "title",
        "number",
        "info",
        "select 0",
        "windowlist",
        "displays",
    ] {
        own.command(guest, command);
        look(&mut own, command);
        own.command(guest, "echo -");
        own.display(guest).region_mut().over.clear();
    }
    assert!(!saved.exists());
    // What the program says to those who look at it, at another window that is made later, and in a list.
    own.session
        .feed_window(window, b"\x1b^secret-message\x1b\\ secret-more");
    look(&mut own, "a message");
    own.command(guest, "screen cat");
    own.command(guest, "select 0");
    assert!(look(&mut own, "a switch").contains("select: permission denied (user guest)"));
    // However it comes to that window, as a new display does.
    own.session.show_window(guest, Some(window));
    assert!(
        look(&mut own, "a new display").contains("window 0: read permission denied (user guest)")
    );
    // The owner sees all, and so does the other one with the right.
    assert!(picture(&mut own, owner).contains("secret-more"));
    own.command(owner, "aclchg guest +r 0");
    assert!(picture(&mut own, guest).contains("secret-more"));
    // The right can be that of a group, which it leaves.
    own.command(owner, "acladd leader");
    own.command(owner, "aclchg guest -r 0");
    own.command(owner, "aclgrp guest leader");
    assert!(picture(&mut own, guest).contains("secret-more"));
    own.command(owner, "aclgrp guest none");
    look(&mut own, "a group");
}

#[test]
fn a_list_names_its_group_as_any_other_window() {
    let (mut own, owner, guest, _) = shared("group-title");
    own.command(owner, "screen -t given //group");
    let group = own.session.displays[&owner].region().window.unwrap();
    own.session.windows.get_mut(&group).unwrap().title = "chosen".to_owned();
    own.command(owner, "screen cat");
    let inside = own.session.displays[&owner].region().window.unwrap();
    own.session.windows.get_mut(&inside).unwrap().group = Some(group);
    let number = own.session.windows[&group].number;
    own.session.show_window(guest, Some(inside));
    for (right, title) in [("-r", "given"), ("+r", "chosen")] {
        own.command(owner, &format!("aclchg guest {right} {number}"));
        own.command(guest, "windowlist");
        let text = picture(&mut own, guest);
        assert!(text.contains(&format!("Group: {title}")), "{right}: {text}");
        own.display(guest).region_mut().over.clear();
    }
}

#[test]
fn an_ended_window_takes_keys_only_from_who_may_type() {
    let (mut own, owner, guest, window) = shared("ended-guest");
    own.command(owner, "zombie kr");
    own.session.windows.get_mut(&window).unwrap().ended = None;
    own.session.program_ended(window);
    own.command(owner, "aclchg guest -w 0");
    for key in [b"r", b"k"] {
        own.session.type_to_window(guest, Some(window), key);
        assert!(
            own.session
                .windows
                .get(&window)
                .is_some_and(|window| window.is_zombie),
            "{key:?}"
        );
    }
    own.session.type_to_window(owner, Some(window), b"r");
    assert!(own
        .session
        .windows
        .get(&window)
        .is_some_and(|window| !window.is_zombie));
}

/// What a display of this encoding types into a window of that one, some bytes at a time.
#[test]
fn a_character_comes_whole() {
    let encoding = |name: &str| crate::encoding::Encoding::named(name).unwrap();
    for (typist, program, parts, got) in [
        (
            "UTF-8",
            "SJIS",
            &[&b"\xe6"[..], b"\x97", b"\xa5"][..],
            &b"\x93\xfa"[..],
        ),
        ("UTF-8", "eucJP", &[b"a\xe6\x97", b"\xa5b"], b"a\xc6\xfcb"),
        ("UTF-8", "ISO8859-1", &[b"\xc3", b"\xa9"], b"\xe9"),
        ("SJIS", "UTF-8", &[b"\x93", b"\xfa"], "日".as_bytes()),
        ("SJIS", "eucJP", &[b"\x93", b"\xfa"], b"\xc6\xfc"),
        (
            "jis",
            "UTF-8",
            &[b"\x1b", b"$BF", b"|", b"\x1b(B"],
            "日".as_bytes(),
        ),
        ("ISO8859-1", "UTF-8", &[b"\xe9"], "é".as_bytes()),
        // What is no character is one sign, and half a character goes at once to a program that reads UTF-8 itself.
        ("UTF-8", "SJIS", &[b"\xe6\x97", b"x\xff"], b"?x?"),
        ("UTF-8", "UTF-8", &[b"\xe6"], b"\xe6"),
    ] {
        let mut own = Tried::ready("whole");
        let id = own.attach((80, 24));
        let window = own.window();
        own.session.recode_display(id, encoding(typist));
        own.session.windows.get_mut(&window).unwrap().encoding = encoding(program);
        let (mut theirs, ours) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        theirs
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        own.session.windows.get_mut(&window).unwrap().program =
            Some(std::os::fd::OwnedFd::from(ours).into());
        for part in parts {
            own.session.typed(id, part);
        }
        let mut read = [0; 64];
        let count = std::io::Read::read(&mut theirs, &mut read).unwrap();
        assert_eq!(&read[..count], got, "{typist} {program} {parts:?}");
    }
}

/// The Escape key alone, on a terminal whose characters begin with it, goes on when its time is over.
#[test]
fn escape_is_a_key_too() {
    let mut own = Tried::ready("escape");
    let id = own.attach((80, 24));
    own.session
        .recode_display(id, crate::encoding::Encoding::named("jis").unwrap());
    own.command(id, "colon abc");
    own.session.typed(id, b"\x1b");
    let has_prompt = |own: &mut Tried| matches!(own.display(id).over(), Some(Over::Prompt(_)));
    assert!(has_prompt(&mut own));
    std::thread::sleep(Duration::from_millis(own.session.settings.maptimeout + 20));
    own.session.ring();
    assert!(!has_prompt(&mut own));
}

/// The first program ended in the middle of a character.
#[test]
fn a_new_program_begins_with_a_new_character() {
    let mut own = Tried::ready("anew");
    own.session.settings.zombie = Some((b'k', Some(b'r')));
    let window = own.window();
    own.session.windows.get_mut(&window).unwrap().encoding =
        crate::encoding::Encoding::named("SJIS").unwrap();
    own.session.feed_window(window, b"\x93");
    own.session.program_ended(window);
    own.session.revive(window);
    own.session.feed_window(window, b"\r\nA new one");
    assert!(own
        .session
        .window_text(&own.session.windows[&window], true)
        .contains("\nA new one"));
}
