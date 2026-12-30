//! All boxes with random texts, options, sizes, and keys, down to a window of one column.
use crate::{
    config::Config,
    dates, files, inputs, lists, meters,
    options::{self, Common, Kind, Run, Wanted},
    text::{Line, Text},
    texts::{self, Message, Source, Tail},
    view::{Set, View, Widget},
};
use bu_boxes::{
    text::{clusters, width},
    Area, Grid, Key, Stage, Style, Wishes,
};
use std::{ffi::OsString, fs::File, io::Write, os::unix::ffi::OsStringExt};

const ROUNDS: u64 = 10_000;

/// The numbers of Knuth's generator, whose upper bits are the better ones.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % end
    }

    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }

    /// Letters, wide ones, marks, blanks, colors, controls, and what is no character.
    fn text(&mut self, most: usize) -> Vec<u8> {
        const PARTS: [&[u8]; 24] = [
            b"a",
            b"word",
            b"OK",
            b" ",
            b" ",
            b"  ",
            b"\t",
            b"\n",
            b"\\n",
            b"\\Z1",
            b"\\Zb",
            b"\\Zr",
            b"\\Zn",
            b"\\Z",
            b"\\",
            b"|",
            "\u{65e5}".as_bytes(),
            "\u{65e5}\u{672c}".as_bytes(),
            "\u{e9}".as_bytes(),
            "e\u{301}".as_bytes(),
            "\u{301}".as_bytes(),
            "\u{202e}".as_bytes(),
            b"\xff",
            b"\x1b",
        ];
        let count = self.below(most + 1);
        (0..count).flat_map(|_| self.one(&PARTS)).copied().collect()
    }

    fn size(&mut self) -> i64 {
        match self.below(8) {
            0 | 1 => 0,
            2 => -1,
            3 => 99_999_999,
            _ => self.below(40) as i64,
        }
    }
}

const KINDS: [(&str, Kind); 26] = [
    ("msgbox", Kind::Message),
    ("yesno", Kind::YesNo),
    ("infobox", Kind::Info),
    ("textbox", Kind::File),
    ("editbox", Kind::Edit),
    ("tailbox", Kind::Tail),
    ("inputbox", Kind::Input),
    ("passwordbox", Kind::Password),
    ("menu", Kind::Menu),
    ("inputmenu", Kind::InputMenu),
    ("checklist", Kind::Checklist),
    ("radiolist", Kind::Radiolist),
    ("treeview", Kind::TreeView),
    ("buildlist", Kind::BuildList),
    ("form", Kind::Form),
    ("passwordform", Kind::PasswordForm),
    ("mixedform", Kind::MixedForm),
    ("gauge", Kind::Gauge),
    ("mixedgauge", Kind::MixedGauge),
    ("pause", Kind::Pause),
    ("rangebox", Kind::Range),
    ("calendar", Kind::Calendar),
    ("timebox", Kind::Time),
    ("fselect", Kind::SelectFile),
    ("dselect", Kind::SelectDirectory),
    ("programbox", Kind::Program),
];

fn decimal(n: i64) -> Vec<u8> {
    n.to_string().into_bytes()
}

/// The command line of a box.
fn command(random: &mut Random, name: &str, kind: Kind) -> Vec<OsString> {
    const FLAGS: [&str; 22] = [
        "--colors",
        "--colors",
        "--cr-wrap",
        "--no-collapse",
        "--trim",
        "--no-nl-expand",
        "--scrollbar",
        "--no-shadow",
        "--extra-button",
        "--help-button",
        "--no-ok",
        "--no-cancel",
        "--defaultno",
        "--visit-items",
        "--no-tags",
        "--no-items",
        "--insecure",
        "--iso-week",
        "--ascii-lines",
        "--no-lines",
        "--cursor-off-label",
        "--reorder",
    ];
    const LABELS: [&str; 8] = [
        "--title",
        "--hline",
        "--ok-label",
        "--cancel-label",
        "--extra-label",
        "--yes-label",
        "--column-separator",
        "--default-item",
    ];
    // What begins a text here is never taken for an option.
    let label = |random: &mut Random, most: usize| {
        let mut text = random.text(most);
        text.retain(|b| *b != b'-');
        text
    };
    let mut words: Vec<Vec<u8>> = Vec::new();
    for _ in 0..random.below(5) {
        words.push(random.one(&FLAGS).into());
    }
    for _ in 0..random.below(3) {
        words.push(random.one(&LABELS).into());
        words.push(label(random, 6));
    }
    if random.below(4) == 0 {
        let place = [random.below(40), random.below(90)];
        words.push(b"--begin".to_vec());
        words.extend(place.map(|n| n.to_string().into_bytes()));
    }
    if random.below(8) == 0 {
        words.extend([b"--max-input".to_vec(), random.below(9).to_string().into()]);
    }
    words.push(format!("--{name}").into_bytes());
    words.push(match kind {
        Kind::SelectFile | Kind::SelectDirectory => b"src/".to_vec(),
        _ => label(random, 30),
    });
    for _ in 0..2 {
        let size = random.size();
        words.push(decimal(size));
    }
    let has_list = matches!(
        kind,
        Kind::Menu
            | Kind::InputMenu
            | Kind::Checklist
            | Kind::Radiolist
            | Kind::TreeView
            | Kind::BuildList
            | Kind::Form
            | Kind::PasswordForm
            | Kind::MixedForm
    );
    if has_list {
        let size = random.size();
        words.push(decimal(size));
    }
    match kind {
        Kind::Gauge | Kind::MixedGauge => {
            let percent = random.below(140) as i64;
            words.push(decimal(percent));
        }
        Kind::Pause => words.push(decimal(30)),
        Kind::Range => {
            for n in [-5, 3000, 17] {
                words.push(decimal(n));
            }
        }
        Kind::Calendar => {
            for n in [28, 2, 2024] {
                words.push(decimal(n));
            }
        }
        Kind::Time => {
            for n in [23, 59, 59] {
                words.push(decimal(n));
            }
        }
        Kind::Input => words.push(label(random, 20)),
        _ => {}
    }
    let is_form = matches!(kind, Kind::Form | Kind::PasswordForm | Kind::MixedForm);
    let count = match has_list || kind == Kind::MixedGauge {
        true => 1 + random.below(9),
        false => 0,
    };
    for i in 0..count {
        words.push(label(random, 5));
        if is_form {
            let place = [1 + i, 1 + random.below(20)];
            words.extend(place.map(|n| n.to_string().into_bytes()));
        }
        words.push(match kind {
            Kind::MixedGauge => random.below(12).to_string().into_bytes(),
            _ => label(random, 9),
        });
        match kind {
            Kind::Checklist | Kind::Radiolist | Kind::BuildList | Kind::TreeView => {
                words.push(random.one(&["on", "off"]).into());
            }
            _ => {}
        }
        if kind == Kind::TreeView {
            words.push(random.below(4).to_string().into_bytes());
        }
        if is_form {
            let field = [1 + i, random.below(40), random.below(30), random.below(30)];
            words.extend(field.map(|n| n.to_string().into_bytes()));
        }
        if kind == Kind::MixedForm {
            words.push(random.below(4).to_string().into_bytes());
        }
    }
    words.into_iter().map(OsString::from_vec).collect()
}

/// The box as `one` makes it.
fn widget(wanted: &Wanted, random: &mut Random, file: &File) -> Result<Box<dyn Widget>, String> {
    let common = &wanted.common;
    let numbers = |from: usize| -> Result<[i64; 3], String> {
        Ok([
            wanted.number(from, 0)?,
            wanted.number(from + 1, 0)?,
            wanted.number(from + 2, 0)?,
        ])
    };
    let sizes = [wanted.number(1, 0)?, wanted.number(2, 0)?];
    let [height, width] = sizes;
    let text = wanted.text(0);
    let message = |set| Box::new(Message::new(common, text, height, width, set));
    Ok(match wanted.kind {
        Kind::YesNo => message(Set::YesNo),
        Kind::Info => message(Set::None),
        Kind::File => Box::new(texts::File::new(common, &random.text(80), height, width)),
        Kind::Edit => Box::new(inputs::Edit::new(common, &random.text(80), height, width)),
        Kind::Tail => {
            let file = file.try_clone().map_err(|e| e.to_string())?;
            let tail = Tail::new(common, file, (height, width), Set::Exit);
            Box::new(tail.map_err(|e| e.to_string())?)
        }
        Kind::Input | Kind::Password => Box::new(inputs::Input::new(wanted, height, width)),
        Kind::Menu | Kind::InputMenu | Kind::Checklist | Kind::Radiolist | Kind::TreeView => {
            Box::new(lists::List::new(wanted, numbers(1)?)?)
        }
        Kind::BuildList => Box::new(lists::Build::new(wanted, numbers(1)?)?),
        Kind::Form | Kind::PasswordForm | Kind::MixedForm => {
            Box::new(inputs::Form::new(wanted, numbers(1)?)?)
        }
        Kind::Gauge => {
            let (percent, source) = (wanted.number(3, 0)?, Source::new(None));
            Box::new(meters::Gauge::new(wanted, height, width, percent, source))
        }
        Kind::MixedGauge => {
            let percent = wanted.number(3, 0)?;
            Box::new(meters::Mixed::new(wanted, height, width, percent))
        }
        Kind::Pause => {
            let seconds = wanted.number(3, 0)?;
            Box::new(meters::Pause::new(wanted, height, width, seconds))
        }
        Kind::Range => Box::new(meters::Range::new(wanted, sizes, numbers(3)?)),
        Kind::Calendar => {
            let clock = dates::Clock::new();
            Box::new(dates::Calendar::new(wanted, sizes, numbers(3)?, clock)?)
        }
        Kind::Time => {
            let now = dates::Clock::new().now();
            Box::new(dates::Time::new(wanted, sizes, numbers(3)?, now))
        }
        Kind::SelectFile | Kind::SelectDirectory => {
            Box::new(files::Files::new(wanted, height, width))
        }
        Kind::Program => {
            let (size, source) = ((height, width), Source::new(None));
            Box::new(texts::Output::new(common, text, size, source, false))
        }
        _ => message(Set::Ok),
    })
}

fn key(random: &mut Random) -> Key {
    let back = Key::Modified(Box::new(Key::Byte(b'\t')), 1);
    match random.below(20) {
        0 | 1 => Key::Down,
        2 => Key::Up,
        3 | 4 => Key::Right,
        5 => Key::Left,
        6 => Key::PageDown,
        7 => Key::PageUp,
        8 => Key::Home,
        9 => Key::End,
        10 => Key::Delete,
        11 => Key::Backspace,
        12 => back,
        13 => Key::Paste(random.text(9)),
        14 | 15 => Key::Byte(b'\t'),
        _ => Key::Byte(random.one(b" abzg/?n0123^$+-\x01\x02\x05\x06\x15\xe6\x97\xa5")),
    }
}

/// What is outside of a box and its shadow stays as it was.
fn keeps_outside(view: &View, area: Area, now: &Grid) -> bool {
    let mut outside = now.clone();
    let shadow = usize::from(view.has_shadow());
    let own = Area::new(
        area.top,
        area.left,
        area.rows + shadow,
        area.columns + 2 * shadow,
    );
    outside.take(own, &view.base);
    (outside.cursor, outside.cursor_shown) = (view.base.cursor, view.base.cursor_shown);
    outside == view.base
}

#[test]
fn every_box_has_room_for_everything() {
    let config = Config::default();
    let out = File::options().write(true).open("/dev/null").expect("null");
    let wishes = Wishes {
        keys: None,
        mouse: false,
        alternate: false,
        free_row: false,
    };
    let mut stage = Stage::open(out, &wishes).expect("a stage");
    let name = std::env::temp_dir().join(format!("dialog-random-{}", std::process::id()));
    let mut file = File::create_new(&name).expect("a file");
    file.write_all(&Random(3).text(4000)).expect("its text");
    let file = File::open(&name).expect("the same file");
    std::fs::remove_file(&name).expect("no name");
    let mut shown = 0;
    for round in 0..ROUNDS {
        let mut random = Random(round);
        random.below(1);
        let (name, kind) = KINDS[round as usize % KINDS.len()];
        let words = command(&mut random, name, kind);
        let about = || format!("round {round}: {words:?}");
        let whole = match options::read(words.iter().cloned(), &config) {
            Ok(Run::Boxes(whole)) => whole,
            Ok(_) => panic!("{}", about()),
            // An item can have other parts with these options.
            Err(_) => continue,
        };
        let wanted = &whole.boxes[0];
        let Ok(mut widget) = widget(wanted, &mut random, &file) else {
            continue;
        };
        shown += 1;
        let mut behind = Vec::new();
        for step in 0..2 {
            (stage.rows, stage.columns) = match random.below(8) {
                0 => (1 + random.below(3), 1 + random.below(90)),
                1 => (1 + random.below(30), 1 + random.below(4)),
                2 => (1 + random.below(24), 1 + random.below(60)),
                _ => (1 + random.below(12), 1 + random.below(30)),
            };
            let mut view = View {
                base: Grid::new(stage.rows, stage.columns, Style::PLAIN),
                stage: &mut stage,
                config: &config,
                common: &wanted.common,
                behind: &mut behind,
                last_key: None,
                is_help: false,
            };
            let size = (view.stage.rows, view.stage.columns);
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                widget.arrange(&view);
                for _ in 0..3 {
                    let now = view.over(&mut *widget);
                    assert!(keeps_outside(&view, widget.area(), &now), "outside");
                    let end = match random.below(5) {
                        0 => widget.click(&view, random.below(size.0), random.below(size.1)),
                        1 => widget.tick(&view).1,
                        _ => widget.press(&view, &key(&mut random)),
                    };
                    if end.is_some() {
                        break;
                    }
                }
                let last = view.over(&mut *widget);
                view.stage.show(&last).expect("a frame");
            }));
            assert!(done.is_ok(), "{size:?}, step {step}, {}", about());
        }
    }
    assert!(shown > ROUNDS / 2, "{shown}");
}

#[test]
fn a_text_moves_with_its_colors() {
    let mut common = Common::new(&Config::default());
    common.set(options::Flag::Colors, true);
    const COLUMNS: usize = 90;
    for round in 0..ROUNDS {
        let mut random = Random(round);
        let line = Line::one(&random.text(20), &common);
        let (at, room) = (random.below(30), 1 + random.below(40));
        let draw = |line: &Line, at: usize, end: usize| {
            let mut grid = Grid::new(1, COLUMNS, Style::PLAIN);
            line.draw(&mut grid, 0, at, end, Style::new(7, 4));
            grid
        };
        // The same as the line with something over its first columns.
        let mut whole = draw(&line, 0, COLUMNS);
        whole.fill(Area::new(0, 0, 1, at), Style::PLAIN);
        assert_eq!(draw(&line.behind_column(at), at, COLUMNS), whole, "{round}");
        // Broken into lines, each character keeps its place and its color.
        let look = |lines: &[Line]| -> Vec<_> {
            let of = |line: &Line| {
                let (grid, mut column) = (draw(line, 0, COLUMNS), 0);
                let mut looks = Vec::new();
                for part in clusters(line.text()) {
                    if width(part) > 0 && !part.starts_with(' ') {
                        looks.push((part.to_owned(), grid.style_at(0, column)));
                    }
                    column += width(part);
                }
                looks
            };
            lines.iter().flat_map(of).collect()
        };
        let letters = |lines: &[Line]| -> String {
            let all = lines.iter().map(Line::text);
            all.collect::<String>().replace(' ', "")
        };
        let parts = Text(vec![line.clone()]).wrap(room);
        assert_eq!(letters(&parts), letters(std::slice::from_ref(&line)));
        assert!(parts.iter().all(|p| p.width() <= room.max(2)), "{round}");
        if line.width() < COLUMNS {
            assert_eq!(look(&parts), look(std::slice::from_ref(&line)), "{round}");
        }
    }
}
