//! Which other users may come to the server, and what those who may only look can do.
use crate::{
    command::{Command, List},
    config::{self, Problem, World},
    model::Server,
    queue::State,
};

pub const READ_ONLY: &str = "client is read-only";
const NO_ACCESS: &str = "access not allowed";

/// The commands that a client that may only look can run, and the flags of each that another user cannot have.
const COMMANDS: [(&str, &str); 4] = [
    ("attach-session", "cdx"),
    ("detach-client", "aEPst"),
    ("list-clients", ""),
    ("switch-client", "cr"),
];

/// What a format of another user who may only look can ask for: who is there, and what a client shows in any case.
/// Nothing here comes from the environment, an option, a file, a buffer, or what the program in a pane was started with.
const FORMATS: [&str; 86] = [
    "active_window_index",
    "client_activity",
    "client_cell_height",
    "client_cell_width",
    "client_control_mode",
    "client_created",
    "client_discarded",
    "client_flags",
    "client_height",
    "client_key_table",
    "client_last_session",
    "client_name",
    "client_pid",
    "client_prefix",
    "client_readonly",
    "client_session",
    "client_termfeatures",
    "client_termname",
    "client_termtype",
    "client_tty",
    "client_uid",
    "client_user",
    "client_utf8",
    "client_width",
    "client_written",
    "cursor_x",
    "cursor_y",
    "host",
    "host_short",
    "last_window_index",
    "pane_active",
    "pane_bottom",
    "pane_current_command",
    "pane_dead",
    "pane_height",
    "pane_id",
    "pane_in_mode",
    "pane_index",
    "pane_left",
    "pane_right",
    "pane_title",
    "pane_top",
    "pane_width",
    "server_sessions",
    "session_activity",
    "session_alerts",
    "session_attached",
    "session_attached_list",
    "session_created",
    "session_group",
    "session_group_attached",
    "session_group_list",
    "session_group_many_attached",
    "session_group_size",
    "session_grouped",
    "session_id",
    "session_last_attached",
    "session_many_attached",
    "session_name",
    "session_stack",
    "session_windows",
    "start_time",
    "uid",
    "user",
    "version",
    "window_active",
    "window_active_clients",
    "window_activity",
    "window_activity_flag",
    "window_bell_flag",
    "window_bigger",
    "window_end_flag",
    "window_flags",
    "window_height",
    "window_id",
    "window_index",
    "window_last_flag",
    "window_layout",
    "window_name",
    "window_panes",
    "window_raw_flags",
    "window_silence_flag",
    "window_start_flag",
    "window_visible_layout",
    "window_width",
    "window_zoomed_flag",
];

pub fn is_open(format: &str) -> bool {
    FORMATS.binary_search(&format).is_ok()
}

/// What the commands of a user who may only look know when they are read: nothing of the environment, which they leave
/// as it is, and no condition holds.
struct Outside<'a>(&'a Server);

impl World for Outside<'_> {
    fn variable(&self, _: &str) -> Option<String> {
        None
    }
    fn assign(&mut self, _: &str, _: &str, _: bool) {}
    fn holds(&mut self, _: &str) -> bool {
        false
    }
    fn home(&self, _: &str) -> Option<String> {
        None
    }
    fn alias(&self, name: &str) -> Option<String> {
        self.0.alias(name)
    }
}

impl Server {
    /// Whether a client may run these commands. One that may only look can come, go, and see who is there. When it is
    /// another user's, it does so for itself alone.
    pub fn may(&self, id: u32, list: &List) -> bool {
        let Some(client) = self.clients.get(&id).filter(|client| client.read_only) else {
            return true;
        };
        list.0
            .iter()
            .flatten()
            .all(|command| Self::is_harmless(command, client.is_guest))
    }

    fn is_harmless(command: &Command, is_guest: bool) -> bool {
        let known = COMMANDS.iter().find(|(name, _)| *name == command.name());
        known.is_some_and(|(_, others)| !is_guest || !others.chars().any(|flag| command.has(flag)))
    }

    /// Whether a user may come here, and whether that one may do more than look.
    pub fn rights(&self, uid: u32) -> Option<bool> {
        if uid == self.user.0 || uid == 0 {
            Some(true)
        } else {
            self.access.get(&uid).map(|(_, writes)| *writes)
        }
    }

    pub fn user_of(&self, id: u32) -> Option<u32> {
        self.clients.get(&id).map(|client| client.uid)
    }

    /// What the commands of a menu or a prompt know: whoever chose them wants them now.
    pub fn state_for(&self, id: u32, state: State) -> State {
        State {
            queue: id,
            by: self.user_of(id),
            ..state
        }
    }

    /// Why no command of the user who asked for these may run now, or only a harmless one.
    pub fn demoted(&self, state: &State) -> Option<&'static str> {
        match self.rights(state.by?) {
            Some(true) => None,
            Some(false) => Some(READ_ONLY),
            None => Some(NO_ACCESS),
        }
    }

    /// Whether commands are those of another user who may only look.
    pub fn only_looks(&self, state: &State) -> bool {
        self.demoted(state).is_some()
    }

    /// Why a command may not run. The rights count that its user has at this moment, and not those of when it was asked for.
    pub fn refusal(&self, state: &State, command: &Command) -> Option<&'static str> {
        self.demoted(state)
            .filter(|&message| message != READ_ONLY || !Self::is_harmless(command, true))
    }

    /// Read the commands of a client.
    pub fn parse_for(&mut self, id: u32, text: &str) -> Result<List, String> {
        if !self.clients.get(&id).is_some_and(|client| client.is_guest) {
            return self.parse(text);
        }
        config::read(text, None, &mut Outside(self)).map_err(|Problem(_, message)| message)
    }

    /// A user has fewer rights now. What still waits for something, or for a key, does not happen.
    fn take_back(&mut self, uid: u32, clients: &[u32]) {
        for &id in clients {
            self.close_overlay(id);
            self.close_prompt(id);
            if let Some(client) = self.clients.get_mut(&id) {
                client.clicks = Default::default();
            }
        }
        self.drop_readings(uid);
    }

    /// End a client whose user may not be here.
    pub fn turn_away(&mut self, id: u32) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        if let Some(control) = &mut client.control {
            control.reason = NO_ACCESS;
        }
        let words = if client.session.is_some() {
            format!("[{NO_ACCESS}]")
        } else {
            NO_ACCESS.to_owned()
        };
        // What it had still to do does not happen.
        if let Some(queue) = self.queues.get_mut(&id) {
            queue.items.clear();
        }
        self.end_client(id, &words);
    }

    pub fn server_access(&mut self, command: &Command, state: &State) -> Result<(), String> {
        // The original names it in the usage, and does not know it.
        if command.has('t') {
            return Err("command server-access: unknown flag -t".to_owned());
        }
        if command.has('l') {
            let lines: Vec<String> = self
                .access
                .values()
                .map(|(name, writes)| format!("{name} ({})", if *writes { 'W' } else { 'R' }))
                .collect();
            for line in lines {
                self.print(state, &line);
            }
            return Ok(());
        }
        let Some(name) = command.arg(0) else {
            return Err("missing user argument".to_owned());
        };
        let name = self.told_for(state, state.current, &name);
        let Some(user) = bu_sys::accounts::user(name.as_bytes()) else {
            return Err(format!("unknown user: {name}"));
        };
        let uid = user.uid;
        if uid == 0 || uid == self.user.0 {
            return Err(format!("{name} owns the server, can't change access"));
        }
        for (a, b) in [('a', 'd'), ('r', 'w')] {
            if command.has(a) && command.has(b) {
                return Err(format!("-{a} and -{b} cannot be used together"));
            }
        }
        let theirs: Vec<u32> = self
            .clients
            .values()
            .filter(|client| client.uid == uid)
            .map(|client| client.id)
            .collect();
        if command.has('d') {
            if self.access.remove(&uid).is_none() {
                return Err(format!("user {name} not found"));
            }
            self.take_back(uid, &theirs);
            for id in theirs {
                self.turn_away(id);
            }
            return Ok(());
        }
        if command.has('a') {
            if self.access.contains_key(&uid) {
                return Err(format!("user {name} is already added"));
            }
            self.access.insert(uid, (name.clone(), true));
        }
        if command.has('r') || command.has('w') {
            let writes = command.has('w');
            self.access.insert(uid, (name, writes));
            if !writes {
                self.take_back(uid, &theirs);
            }
            for id in theirs {
                let Some(client) = self.clients.get_mut(&id) else {
                    continue;
                };
                (client.read_only, client.is_guest) = (!writes, !writes);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_formats_are_in_order() {
        assert!(FORMATS.is_sorted());
        assert!(
            is_open("client_name")
                && is_open("window_zoomed_flag")
                && !is_open("pane_start_command")
                && !is_open("PATH")
        );
    }
}
