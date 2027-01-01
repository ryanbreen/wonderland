//! Commands that set several things at once, and those that show something of the editor itself.
use super::{
    buffers::TAKEN, maps::WindowCommand, startup::Source, value::Value, Editor, Input, Result,
    Text, WRITE,
};
use std::io::Write;

/// What :intro says.
const INTRODUCTION: &str = "
    vi, a program of Wonderland that edits text

    i           type text, and Escape ends that
    :w          save the text
    :q          leave, or :q! without saving
    :help       read more, or press F1
    :options    see every setting, and change it

";
/// What each option is for: its name and a few words, under the names of groups.
const PURPOSES: &str = include_str!("options.txt");
/// What Enter does in the window of :options. A line with :set runs in the window that was used
/// before, and shows what is so then.
const ENTER: &[u8] = b"nnoremap <buffer> <silent> <CR> <Cmd>options<CR>\n";
const SET: &[u8] = b"    set ";

impl Editor {
    /// :behave, which has the selection work as in other programs or as in xterm.
    pub(crate) fn behave(&mut self, args: &[u8]) -> Result<()> {
        let [select, mouse, keys, selection]: [&[u8]; 4] = match args {
            b"mswin" => [b"mouse,key", b"popup", b"startsel,stopsel", b"exclusive"],
            b"xterm" => [b"", b"extend", b"", b"inclusive"],
            b"" => return Err("Argument required"),
            _ => return Err(self.blame(args, "E475: Invalid argument:")),
        };
        let all = [
            ("selectmode", select),
            ("mousemodel", mouse),
            ("keymodel", keys),
            ("selection", selection),
        ];
        for (name, value) in all {
            self.set_value(name.as_bytes(), &Value::Text(value.to_vec()))?;
        }
        Ok(())
    }

    /// :fixdel: the key that is not Backspace deletes to the right.
    pub(crate) fn fix_delete(&mut self) -> Result<()> {
        let key = match self.value("t_kb") {
            b"\x7f" => 8,
            _ => 127,
        };
        self.set_text("t_kD", vec![key]);
        Ok(())
    }

    /// :intro.
    pub(crate) fn introduce(&mut self, out: &mut dyn Write) -> Result<()> {
        out.write_all(INTRODUCTION.as_bytes()).map_err(|_| WRITE)
    }

    /// Lines of a register with the indent of another line, and what is deeper in them with
    /// more.
    pub fn indented_like(&self, data: &[Text], like: &[u8]) -> Vec<Text> {
        let columns = self.columns();
        let split = |line: &[u8]| line.iter().take_while(|b| b" \t".contains(b)).count();
        let indent = |line: &[u8]| columns.width(&line[..split(line)]);
        let first = data.first().map_or(0, |line| indent(line));
        let to = indent(like);
        let shift = |line: &Text| {
            if line.is_empty() {
                return line.clone();
            }
            let width = (indent(line) + to).saturating_sub(first);
            Text::from([&self.gap(0, width)[..], &line[split(line)..]].concat())
        };
        data.iter().map(shift).collect()
    }

    /// The line of an option in the window of :options.
    fn setting_line(&self, name: &str) -> Option<Vec<u8>> {
        let shown = self.shown_setting(name)?;
        Some([SET, shown.trim_ascii()].concat())
    }

    /// :options, which opens a window with every option, and in that window what Enter does.
    pub(crate) fn option_window(
        &mut self,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.value("filetype") == b"options" && self.value("buftype") == b"nofile" {
            return self.enter_option(input, out);
        }
        let mut lines: Vec<Text> = Vec::new();
        let mut add = |line: &[u8]| lines.push(Text::from(line));
        let head = [
            "Press Enter on a line with \"set\" to set the option to what is there, or",
            "to turn one over that is on or off. Press it on the line above for the",
            "help. What a window or a file has of its own is that of the window that",
            "was used before this one.",
        ];
        head.iter().for_each(|line| add(line.as_bytes()));
        for line in PURPOSES.lines() {
            match line.split_once('\t') {
                None => {
                    add(b"");
                    add(line.as_bytes());
                }
                Some((name, purpose)) => {
                    let Some(setting) = self.setting_line(name) else {
                        continue;
                    };
                    add(b"");
                    let short = super::settings::short_name_of(name);
                    let short = short.map_or(String::new(), |short| format!(" ({short})"));
                    add(format!("{name}{short}: {purpose}").as_bytes());
                    add(&setting);
                }
            }
        }
        let made = self.make_text(false, input, out)?;
        self.in_made(made, out, |editor, _| {
            editor.change(0, editor.buffer.len(), lines)?;
            editor.buffer.forget_changes();
            editor.buffer.saved();
            Ok(())
        })?;
        self.take_note();
        let set =
            b"setlocal nowrap buftype=nofile bufhidden=wipe noswapfile nobuflisted nomodified \
            filetype=options textwidth=0\n";
        for line in [&set[..], ENTER] {
            self.in_made(made, out, |editor, out| {
                editor.run_lines(Source::other(b"options"), line, 1, input, out)
            })?;
        }
        self.in_made(made, out, |editor, _| {
            editor.stand_at(1, 0);
            Ok(())
        })?;
        self.quiet = true;
        Ok(())
    }

    /// Enter in that window.
    fn enter_option(&mut self, input: &mut Input<'_>, out: &mut dyn Write) -> Result<()> {
        let row = self.buffer.current();
        let line = self.buffer.line(row).unwrap_or_default().to_vec();
        let Some(asked) = line.strip_prefix(SET) else {
            let end = line.iter().position(|b| b" :".contains(b));
            let name = String::from_utf8_lossy(&line[..end.unwrap_or(0)]).into_owned();
            return match super::settings::full_name_of(name.as_bytes()) {
                Some(name) => self.execute(format!("help '{name}'").as_bytes(), input, out),
                None => Ok(()),
            };
        };
        let end = asked
            .iter()
            .position(|b| !b.is_ascii_alphanumeric() && *b != b'_');
        let word = &asked[..end.unwrap_or(asked.len())];
        let full = |word: &[u8]| super::settings::full_name_of(word);
        let name = full(word).or_else(|| full(word.strip_prefix(b"no")?));
        let Some(name) = name else {
            return Err(self.blame(word, "E518: Unknown option:"));
        };
        let (home, file) = (self.window_id, self.number);
        self.execute(b"wincmd p", input, out)?;
        let is_flag = super::settings::is_flag(name);
        let as_is = self.setting_line(name).is_some_and(|now| now == line);
        let command = match is_flag && as_is {
            true => format!("set {name}!").into_bytes(),
            false => [b"set ", asked].concat(),
        };
        let result = self.execute(&command, input, out);
        let now = self.setting_line(name);
        self.window_command(WindowCommand::Enter(home), out)?;
        let Some(now) = now else {
            return result;
        };
        // The commands of events can have gone elsewhere, and changed or closed the text.
        let changed = self.there_do(file, |editor| {
            if editor.buffer.line(row) != Some(&line[..]) {
                return Err(TAKEN);
            }
            editor.change(row - 1, 1, vec![now.into()])?;
            editor.set_flag("modified", false);
            editor.stand_at(row, 0);
            Ok(())
        });
        result.and(changed.unwrap_or(Err(TAKEN)))
    }
}
