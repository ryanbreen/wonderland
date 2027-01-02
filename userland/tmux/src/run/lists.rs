//! Lists of what there is, and messages.
use crate::{
    command::{self, Command},
    format::{is_true, Context},
    keys::{Base, Key},
    model::{Server, Target},
    prompt::KINDS,
    queue::{Flow, Outcome, State},
    text,
};
use std::os::fd::AsRawFd;

const SESSIONS: &str = "#{session_name}: #{session_windows} windows (created #{t:session_created})#{?session_grouped, (group ,}\
#{session_group}#{?session_grouped,),}#{?session_attached, (attached),}";
const WINDOWS: &str = "#{window_index}: #{window_name}#{window_raw_flags} (#{window_panes} panes) [#{window_width}x#{window_height}] \
[layout #{window_layout}] #{window_id}#{?window_active, (active),}";
const ALL_WINDOWS: &str =
    "#{session_name}:#{window_index}: #{window_name}#{window_raw_flags} (#{window_panes} panes) \
[#{window_width}x#{window_height}] ";
const PANES: &str = "#{pane_index}: [#{pane_width}x#{pane_height}] [history #{history_size}/#{history_limit}, #{history_bytes} bytes] \
#{pane_id}#{?pane_active, (active),}#{?pane_dead, (dead),}";
const CLIENTS: &str = "#{client_name}: #{session_name} [#{client_width}x#{client_height} #{client_termname}] \
#{?#{!=:#{client_uid},#{uid}},[user #{?client_user,#{client_user},#{client_uid}}] ,}#{?client_flags,(,}#{client_flags}#{?client_flags,),}";
const BUFFERS: &str = "#{buffer_name}: #{buffer_size} bytes: \"#{buffer_sample}\"";
const MESSAGE: &str = "[#{session_name}] #{window_index}:#{window_name}, current pane #{pane_index} - (%H:%M %d-%b-%y)";

/// All names that a format can have, for `display-message -a`.
/// Variables that `display-message -a` lists even without a value.
const EMPTY: [&str; 3] = ["pane_path", "pane_search_string", "session_alerts"];

const VARIABLES: &str = "active_window_index alternate_on alternate_saved_x alternate_saved_y buffer_created buffer_full buffer_mode_format \
buffer_name buffer_sample buffer_size client_activity client_cell_height client_cell_width client_control_mode client_created \
client_discarded client_flags client_height client_key_table client_last_session client_mode_format client_name client_pid client_prefix \
client_readonly client_session client_termfeatures client_termname client_termtype client_tty client_uid client_user client_utf8 \
client_width client_written config_files copy_cursor_hyperlink copy_cursor_line copy_cursor_word copy_cursor_x copy_cursor_y \
current_file cursor_character cursor_flag cursor_x cursor_y history_all_bytes history_bytes history_limit history_size host host_short \
insert_flag keypad_cursor_flag keypad_flag last_window_index mouse_all_flag mouse_any_flag mouse_button_flag mouse_hyperlink mouse_line \
mouse_sgr_flag mouse_standard_flag mouse_status_line mouse_status_range mouse_utf8_flag mouse_word mouse_x mouse_y next_session_id \
origin_flag pane_active pane_at_bottom pane_at_left pane_at_right pane_at_top pane_bg pane_bottom pane_current_command \
pane_current_path pane_dead pane_dead_signal pane_dead_status pane_dead_time pane_fg pane_format pane_height pane_id pane_in_mode \
pane_index pane_input_off pane_key_mode pane_last pane_left pane_marked pane_marked_set pane_mode pane_path pane_pid pane_pipe pane_right \
pane_search_string pane_start_command pane_start_path pane_synchronized pane_tabs pane_title pane_top pane_tty pane_unseen_changes \
pane_width pid rectangle_toggle scroll_position scroll_region_lower scroll_region_upper search_count search_count_partial search_match \
search_present selection_active selection_end_x selection_end_y selection_present selection_start_x selection_start_y server_sessions \
session_activity session_alerts session_attached session_attached_list session_created session_format session_group \
session_group_attached session_group_attached_list session_group_list session_group_many_attached session_group_size session_grouped \
session_id session_last_attached session_many_attached session_marked session_name session_path session_stack session_windows \
socket_path start_time tree_mode_format uid user version window_active window_active_clients window_active_clients_list \
window_active_sessions window_active_sessions_list window_activity window_activity_flag window_bell_flag window_bigger \
window_cell_height window_cell_width window_end_flag window_flags window_format window_height window_id window_index window_last_flag \
window_layout window_linked window_linked_sessions window_linked_sessions_list window_marked_flag window_name window_offset_x \
window_offset_y window_panes window_raw_flags window_silence_flag window_stack_index window_start_flag window_visible_layout \
window_width window_zoomed_flag wrap_flag";

impl Server {
    pub fn list(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let base = self.context(state, state.current);
        let own = Context {
            client: None,
            ..base.clone()
        };
        let of = |kind: u8, target: Target| Context {
            target,
            kind,
            ..own.clone()
        };
        let (usual, all): (String, Vec<Context>) = match command.name() {
            "list-sessions" => (
                SESSIONS.to_owned(),
                self.sorted_sessions()
                    .into_iter()
                    .map(|id| of(1, self.target_of(id)))
                    .collect(),
            ),
            "list-buffers" => {
                let names: Vec<String> = self
                    .buffers_by_time()
                    .iter()
                    .map(|buffer| buffer.name.clone())
                    .collect();
                (
                    BUFFERS.to_owned(),
                    names
                        .iter()
                        .filter_map(|name| Some(self.buffer_context(&base, self.buffer(name)?)))
                        .collect(),
                )
            }
            "list-clients" => {
                let session = command
                    .value('t')
                    .map(|name| self.target_session(Some(name), state))
                    .transpose()?;
                let shown = self.clients.values().filter(|client| {
                    client.session.is_some() && (session.is_none() || client.session == session)
                });
                (
                    CLIENTS.to_owned(),
                    shown
                        .filter_map(|client| {
                            Some(Context {
                                client: Some(client.id),
                                ..of(0, self.target_of(client.session?))
                            })
                        })
                        .collect(),
                )
            }
            "list-windows" => {
                let sessions = if command.has('a') {
                    self.sorted_sessions()
                } else {
                    vec![self.target_session(command.value('t'), state)?]
                };
                let all = sessions
                    .into_iter()
                    .flat_map(|id| self.windows_of(id))
                    .map(|target| of(2, target))
                    .collect();
                (
                    if command.has('a') {
                        ALL_WINDOWS
                    } else {
                        WINDOWS
                    }
                    .to_owned(),
                    all,
                )
            }
            _ => {
                let (lead, windows) = if command.has('a') {
                    (
                        "#{session_name}:#{window_index}.",
                        self.sorted_sessions()
                            .into_iter()
                            .flat_map(|id| self.windows_of(id))
                            .collect(),
                    )
                } else if command.has('s') {
                    (
                        "#{window_index}.",
                        self.windows_of(self.target_session(command.value('t'), state)?),
                    )
                } else {
                    ("", vec![self.target_window(command.value('t'), state)?])
                };
                let panes = |target: Target| {
                    let panes = target
                        .window
                        .and_then(|id| self.windows.get(&id))
                        .map(|window| window.panes.clone())
                        .unwrap_or_default();
                    panes.into_iter().map(move |pane| Target {
                        pane: Some(pane),
                        ..target
                    })
                };
                (
                    format!("{lead}{PANES}"),
                    windows
                        .into_iter()
                        .flat_map(panes)
                        .map(|target| of(3, target))
                        .collect(),
                )
            }
        };
        let format = command.value('F').unwrap_or(&usual).to_owned();
        let mut out = String::new();
        for (line, context) in all.into_iter().enumerate() {
            let context = context.with("line", line.to_string());
            if command
                .value('f')
                .is_some_and(|filter| !is_true(&self.expand(&context, filter)))
            {
                continue;
            }
            out += &self.expand(&context, &format);
            out.push('\n');
        }
        self.print_text(state, &out);
        Ok(())
    }

    /// Print several lines at once.
    pub fn print_text(&mut self, state: &State, text: &str) {
        if !text.is_empty() {
            self.print_bytes(state, &text::to_bytes(text));
        }
    }

    fn windows_of(&self, session: u32) -> Vec<Target> {
        let Some(own) = self.sessions.get(&session) else {
            return Vec::new();
        };
        own.windows
            .iter()
            .map(|(&index, link)| Target {
                session: Some(session),
                index: Some(index),
                window: Some(link.window),
                pane: self.windows.get(&link.window).map(|window| window.active),
            })
            .collect()
    }

    pub fn list_commands(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let named = command.arg(0);
        let format = command.value('F').unwrap_or("#{command_list_name}#{?command_list_alias, (#{command_list_alias}),} #{command_list_usage}");
        let base = self.context(state, state.current);
        let mut out = String::new();
        for spec in command::SPECS.iter().filter(|spec| {
            named
                .as_deref()
                .is_none_or(|name| spec.name == name || spec.alias == name)
        }) {
            let context = base
                .with("command_list_name", spec.name)
                .with("command_list_alias", spec.alias)
                .with("command_list_usage", spec.usage);
            let line = self.expand(&context, format);
            if !line.is_empty() {
                out += &(line + "\n");
            }
        }
        self.print_text(state, &out);
        Ok(())
    }

    pub fn list_keys(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let only = match command.arg(0) {
            Some(name) => Some(Key::parse(&name).ok_or_else(|| format!("invalid key: {name}"))?),
            None => None,
        };
        let table = command.value('T');
        if let Some(table) = table.filter(|table| !self.tables.contains_key(*table)) {
            return Err(format!("table {table} doesn't exist"));
        }
        let notes = command.has('N');
        let prefix = Server::key_option_at(self, state.current.into(), "prefix")
            .map(|key| format!("{key} "));
        let without = prefix.is_none();
        let prefix = prefix.unwrap_or_default();
        let lead = |of: &str| match command.value('P') {
            Some(text) => text.to_owned(),
            None if table.is_some() => String::new(),
            None if of == "prefix" => prefix.clone(),
            None => " ".repeat(text::width(&prefix)),
        };
        let mut found = Vec::new();
        let shown: Vec<&str> = match table {
            Some(table) => vec![table],
            None if notes && without => vec!["root"],
            None if notes => vec!["prefix", "root"],
            None => self.tables.keys().map(String::as_str).collect(),
        };
        for name in shown {
            for (&key, binding) in self.tables.get(name).into_iter().flatten() {
                if only.is_some_and(|only| only != key)
                    || notes && (key.is_mouse() || binding.note.is_empty() && !command.has('a'))
                {
                    continue;
                }
                found.push((name, key, binding));
            }
        }
        if let (true, Some(name)) = (found.is_empty(), command.arg(0)) {
            return Err(format!("unknown key: {name}"));
        }
        let named = |key: Key| {
            if notes {
                key.to_string()
            } else {
                text::quoted(&key.to_string())
            }
        };
        let wide = found
            .iter()
            .map(|(_, key, _)| text::width(&named(*key)))
            .max()
            .unwrap_or(0);
        // Notes stand in a column behind the longest key that has one.
        let noted = found
            .iter()
            .filter(|(_, _, binding)| !binding.note.is_empty())
            .map(|(_, key, _)| text::width(&key.to_string()) + 1)
            .max()
            .unwrap_or(0);
        if notes && noted == 0 && table.is_none() {
            return Ok(());
        }
        let tables = found
            .iter()
            .map(|(table, ..)| text::width(table))
            .max()
            .unwrap_or(0);
        let repeats = found.iter().any(|(_, _, binding)| binding.repeats);
        if command.has('1') {
            found.dedup_by_key(|(table, ..)| *table);
        }
        let mut out = String::new();
        for (table, key, binding) in &found {
            let key = named(*key);
            let gap =
                " ".repeat(if notes { noted } else { wide }.saturating_sub(text::width(&key)));
            if notes {
                let note = if binding.note.is_empty() {
                    binding.list.text(false)
                } else {
                    binding.note.clone()
                };
                out += &format!("{}{key}{gap}{note}\n", lead(table));
            } else {
                let flag = match (binding.repeats, repeats) {
                    (true, _) => "-r ",
                    (_, true) => "   ",
                    _ => "",
                };
                out += &format!(
                    "bind-key {flag}-T {table}{} {key}{gap} {}\n",
                    " ".repeat(tables - text::width(table)),
                    binding.list.text(true)
                );
            }
        }
        // One line has its place in the status line.
        if command.has('1')
            && self
                .clients
                .get(&state.queue)
                .is_some_and(|client| client.session.is_some())
        {
            self.show_message(state.queue, out.trim_end_matches('\n'), None, false);
            return Ok(());
        }
        self.print_text(state, &out);
        Ok(())
    }

    /// Carry out `unbind-key`.
    pub fn unbind(&mut self, command: &Command) -> Result<(), String> {
        let quiet = command.has('q');
        let table = if command.has('n') {
            "root"
        } else {
            command.value('T').unwrap_or("prefix")
        };
        let missing = || {
            if quiet {
                Ok(())
            } else {
                Err(format!("table {table} doesn't exist"))
            }
        };
        if command.has('a') {
            if command.arg(0).is_some() {
                return if quiet {
                    Ok(())
                } else {
                    Err("key given with -a".to_owned())
                };
            }
            if let Some(root) = self.tables.get_mut("root").filter(|_| table == "root") {
                root.clear();
                return Ok(());
            }
            return if self.tables.remove(table).is_some() {
                Ok(())
            } else {
                missing()
            };
        }
        let Some(name) = command.arg(0) else {
            return if quiet {
                Ok(())
            } else {
                Err("missing key".to_owned())
            };
        };
        let Some(key) = Key::parse(&name).filter(|key| key.base != Base::Any || name == "Any")
        else {
            return if quiet {
                Ok(())
            } else {
                Err(format!("unknown key: {name}"))
            };
        };
        let Some(keys) = self.tables.get_mut(table) else {
            return missing();
        };
        keys.remove(&key);
        if keys.is_empty() && table != "root" {
            self.tables.remove(table);
        }
        Ok(())
    }

    pub fn show_messages(&mut self, command: &Command, state: &State) -> Result<(), String> {
        self.target_client(command.value('t'), state)?;
        let mut out = String::new();
        if command.has('T') {
            for (at, client) in self
                .clients
                .values()
                .filter(|client| client.session.is_some() && client.control.is_none())
                .enumerate()
            {
                let (flags, parts) = crate::terminal::parts(&client.terminal);
                out += &format!(
                    "Terminal {at}: {} for {}, flags=0x{flags:x}:\n{parts}",
                    client.term, client.tty
                );
            }
            if !out.is_empty() && command.has('J') && !self.jobs.is_empty() {
                out.push('\n');
            }
        }
        if command.has('J') {
            for (at, job) in self.jobs.values().enumerate() {
                let fd = job
                    .output
                    .as_ref()
                    .or(job.input.as_ref())
                    .map_or(-1, AsRawFd::as_raw_fd);
                let status = match job.ended {
                    Some(crate::model::End::Status(status)) => status << 8,
                    Some(crate::model::End::Signal(signal)) => signal,
                    _ => 0,
                };
                out += &format!(
                    "Job {at}: {} [fd={fd}, pid={}, status={status}]\n",
                    job.command, job.pid
                );
            }
        }
        if command.has('T') || command.has('J') {
            self.print_text(state, &out);
            return Ok(());
        }
        for (time, _, message) in self.messages.iter().rev() {
            out += &format!("{}: {message}\n", self.time(*time, "%H:%M"));
        }
        self.print_text(state, &out);
        Ok(())
    }

    pub fn display_message(&mut self, command: &Command, state: &State) -> Outcome {
        let target = match self.target(command.value('t'), state, crate::target::Want::Pane) {
            Ok(target) => target,
            Err((_, some)) => some,
        };
        if command.has('I') {
            let Some(pane) = target.pane else {
                return Ok(Flow::Next);
            };
            if self.panes.get(&pane).is_none_or(|pane| !pane.empty) {
                return Err("pane is not empty".to_owned());
            }
            return Ok(self.read_into_pane(pane, state));
        }
        if command.has('F') && command.arg(0).is_some() {
            return Err("only one of -F or argument must be given".to_owned());
        }
        let delay = command
            .value('d')
            .map(|text| super::number(text, 0, i64::from(u32::MAX), "delay"))
            .transpose()?;
        let client = match command.value('c') {
            Some(name) => self.find_client(name),
            None => self.client_of(state),
        };
        let mut context = self.context(state, target);
        if let Some(client) = client {
            context.client = Some(client);
        }
        if command.has('a') {
            let mut out = String::new();
            for name in VARIABLES.split(' ') {
                if let Some(value) = self
                    .variable(&context, name)
                    .filter(|value| !value.is_empty() || EMPTY.contains(&name))
                {
                    out += &format!("{name}={value}\n");
                }
            }
            for (name, value) in context.extra.iter() {
                out += &format!("{name}={value}\n");
            }
            out += "command=display-message\n";
            self.print_text(state, &out);
            return Ok(Flow::Next);
        }
        let text = command
            .arg(0)
            .or_else(|| command.value('F').map(str::to_owned))
            .unwrap_or_else(|| MESSAGE.to_owned());
        *self.told.borrow_mut() = command.has('v').then(Vec::new);
        let text = if command.has('l') {
            text
        } else {
            self.expand_time(&context, &text)
        };
        let told = self.told.take().unwrap_or_default();
        if !told.is_empty() {
            self.print_text(state, &(told.join("\n") + "\n"));
        }
        if command.has('p') {
            self.print(state, &text);
        } else if let Some(client) = client {
            self.show_message(
                client,
                &text,
                delay.map(|delay| delay as u64),
                command.has('N'),
            );
        }
        Ok(Flow::Next)
    }

    pub fn show_prompt_history(&mut self, command: &Command, state: &State) -> Result<(), String> {
        let mut out = String::new();
        for name in prompt_kinds(command)? {
            out += &format!("History for {name}:\n\n");
            for (at, line) in self.history.get(name).into_iter().flatten().enumerate() {
                out += &format!("{}: {line}\n", at + 1);
            }
            out.push('\n');
        }
        self.print_text(state, &out);
        Ok(())
    }

    pub fn clear_prompt_history(&mut self, command: &Command) -> Result<(), String> {
        for name in prompt_kinds(command)? {
            self.history.remove(name);
        }
        Ok(())
    }
}

fn prompt_kinds(command: &Command) -> Result<Vec<&'static str>, String> {
    let all = KINDS.iter().map(|(name, _)| *name);
    match command.value('T') {
        None => Ok(all.collect()),
        Some(name) => Ok(vec![all
            .into_iter()
            .find(|known| *known == name)
            .ok_or_else(|| format!("invalid type: {name}"))?]),
    }
}
