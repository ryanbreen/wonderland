//! What each command does.
mod access;
mod attach;
pub mod buffers;
mod files;
mod lists;
mod overlays;
mod panes;
mod settings;
mod shell;
mod typing;
mod windows;

pub use access::{is_open, READ_ONLY};
pub use files::Reading;
pub use shell::{Channel, Later};

use crate::{
    command::Command,
    format::Context,
    model::{Server, Target},
    panes::Start,
    queue::{Flow, Outcome, State},
};

impl Server {
    pub fn run(&mut self, command: &Command, state: &State) -> Outcome {
        let done: Result<(), String> = match command.name() {
            "attach-session" => self.attach_session(command, state),
            "bind-key" => self.bind(command),
            "break-pane" => self.break_pane(command, state),
            "capture-pane" => self.capture_pane(command, state),
            "choose-buffer" | "choose-client" | "choose-tree" => {
                self.choose_command(command, state)
            }
            "clear-history" => self.clear_history(command, state),
            "clear-prompt-history" => self.clear_prompt_history(command),
            "clock-mode" => self.target_pane(command.value('t'), state).map(|target| {
                if let Some(pane) = target.pane {
                    self.clock_mode(pane);
                }
            }),
            "command-prompt" => return self.command_prompt(command, state),
            "confirm-before" => return self.confirm_before(command, state),
            "customize-mode" => self.customize(command, state),
            "copy-mode" => self.copy_mode_command(command, state),
            "delete-buffer" => self.delete_buffer(command),
            "detach-client" => self.detach_client(command, state),
            "display-menu" => return self.display_menu(command, state),
            "display-message" => return self.display_message(command, state),
            "display-panes" => return self.display_panes(command, state),
            "display-popup" => return self.display_popup(command, state),
            "find-window" => self.find_window_command(command, state),
            "has-session" => self.target_session(command.value('t'), state).map(drop),
            "if-shell" => return self.if_shell(command, state),
            "join-pane" | "move-pane" => self.join_pane(command, state),
            "kill-pane" => self.kill_pane(command, state),
            "kill-server" => {
                self.leave(state.queue);
                return Ok(Flow::Stop);
            }
            "kill-session" => self.kill_session_command(command, state),
            "kill-window" => self.kill_window_command(command, state),
            "last-pane" => self.last_pane(command, state),
            "last-window" | "next-window" | "previous-window" => {
                self.step_window(command, state, command.name())
            }
            "link-window" | "move-window" => self.link_window(command, state),
            "list-buffers" | "list-clients" | "list-panes" | "list-sessions" | "list-windows" => {
                self.list(command, state)
            }
            "list-commands" => self.list_commands(command, state),
            "list-keys" => self.list_keys(command, state),
            "load-buffer" => return self.load_buffer(command, state),
            "lock-client" | "lock-server" | "lock-session" => self.lock_command(command, state),
            "new-session" => self.new_session_command(command, state),
            "new-window" => self.new_window_command(command, state),
            "next-layout" => self.step_layout(command, state, true),
            "previous-layout" => self.step_layout(command, state, false),
            "paste-buffer" => self.paste_buffer(command, state),
            "pipe-pane" => self.pipe_pane(command, state),
            "refresh-client" => self.refresh_client(command, state),
            "rename-session" => self.rename_session(command, state),
            "rename-window" => self.rename_window(command, state),
            "resize-pane" => self.resize_pane(command, state),
            "resize-window" => self.resize_window_command(command, state),
            "respawn-pane" => self.respawn_pane(command, state),
            "respawn-window" => self.respawn_window(command, state),
            "rotate-window" => self.rotate_window(command, state),
            "run-shell" => return self.run_shell(command, state),
            "save-buffer" | "show-buffer" => return self.save_buffer(command, state),
            "select-layout" => self.select_layout(command, state),
            "select-pane" => self.select_pane_command(command, state),
            "select-window" => self.select_window_command(command, state),
            "send-keys" | "send-prefix" => self.send_keys(command, state),
            "server-access" => self.server_access(command, state),
            "set-buffer" => self.set_buffer(command, state),
            "set-environment" => self.set_environment(command, state),
            "set-hook" | "set-option" | "set-window-option" => self.set_option(command, state),
            "show-environment" => self.show_environment(command, state),
            "show-hooks" | "show-options" | "show-window-options" => {
                self.show_options(command, state)
            }
            "show-messages" => self.show_messages(command, state),
            "show-prompt-history" => self.show_prompt_history(command, state),
            "source-file" => return self.source_file(command, state),
            "split-window" => return self.split_window(command, state),
            "start-server" => Ok(()),
            "suspend-client" => self
                .target_client(command.value('t'), state)
                .map(|id| self.suspend(id)),
            "swap-pane" => self.swap_pane(command, state),
            "swap-window" => self.swap_window(command, state),
            "switch-client" => self.switch_client(command, state),
            "unbind-key" => self.unbind(command),
            "unlink-window" => self.unlink_window(command, state),
            "wait-for" => return self.wait_for(command, state),
            other => Err(format!("{other} is not supported")),
        };
        done.map(|()| Flow::Next)
    }

    /// A text of a command with its formats replaced, for a place.
    fn told_for(&self, state: &State, target: Target, text: &str) -> String {
        self.expand(&self.context(state, target), text)
    }

    /// The same for a text that is read as commands then.
    fn told_as_commands(&self, state: &State, target: Target, text: &str) -> String {
        self.expand(
            &Context {
                commands: true,
                ..self.context(state, target)
            },
            text,
        )
    }

    /// The folder for the programs of a command: that of a client without a session, or else nothing.
    fn folder_of(&self, state: &State) -> Option<String> {
        self.clients
            .get(&state.queue)
            .filter(|client| client.session.is_none() && !client.cwd.is_empty())
            .map(|client| client.cwd.clone())
    }

    /// How the program of a command starts.
    fn start_of(&self, command: &Command, state: &State, target: Target) -> Start {
        let own = self.folder_of(state).or_else(|| {
            target
                .session
                .and_then(|id| self.sessions.get(&id))
                .map(|session| session.path.clone())
        });
        let path = match command
            .value('c')
            .map(|path| self.told_for(state, target, path))
            .filter(|path| !path.is_empty())
        {
            Some(path) if path.starts_with('/') => Some(path),
            Some(path) => own
                .map(|own| {
                    std::path::Path::new(&own)
                        .join(&path)
                        .to_string_lossy()
                        .into_owned()
                })
                .or(Some(path)),
            None => own,
        };
        Start {
            command: command.rest(0),
            path,
            environment: variables(command),
        }
    }

    /// Print what `-P` asks for.
    fn print_place(&mut self, command: &Command, state: &State, target: Target, usual: &str) {
        if !command.has('P') {
            return;
        }
        let text = self.told_for(state, target, command.value('F').unwrap_or(usual));
        self.print(state, &text);
    }
}

/// The variables that `-e` sets.
fn variables(command: &Command) -> Vec<(String, String)> {
    command
        .values('e')
        .filter_map(|word| word.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// A number between two others, with a message that says what it is for.
fn number(text: &str, least: i64, most: i64, what: &str) -> Result<i64, String> {
    let wrong = |how: &str| Err(format!("{what} {how}"));
    match text.trim_start().parse::<i128>() {
        Err(_) => wrong("invalid"),
        Ok(n) if n < i128::from(least) => wrong("too small"),
        Ok(n) if n > i128::from(most) => wrong("too large"),
        Ok(n) => Ok(n as i64),
    }
}

/// A size in cells, or a part of another size with `%` at its end.
fn size(text: &str, whole: usize, least: i64, what: &str) -> Result<usize, String> {
    match text.strip_suffix('%') {
        Some(part) => Ok(whole * number(part, 0, 100, what)? as usize / 100),
        None => Ok(number(text, least, i64::from(i32::MAX), what)? as usize),
    }
}
