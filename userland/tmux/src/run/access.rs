//! Which other users may come to the server, and what those who may only look can do.
use crate::{
    command::{Command, List},
    model::Server,
    queue::State,
};

pub const READ_ONLY: &str = "client is read-only";

impl Server {
    /// Whether a client may run these commands. One that may only look can come, go, and see who is there. When it is
    /// another user's, it does so for itself alone.
    pub fn may(&self, id: u32, list: &List) -> bool {
        let Some(client) = self.clients.get(&id).filter(|client| client.read_only) else { return true };
        list.0.iter().flatten().all(|command| {
            let others = match command.name() {
                "attach-session" => "cdx",
                "detach-client" => "aEPst",
                "list-clients" => "",
                "switch-client" => "cr",
                _ => return false,
            };
            !client.is_guest || !others.chars().any(|flag| command.has(flag))
        })
    }

    /// End a client whose user may not be here.
    pub fn turn_away(&mut self, id: u32) {
        const WORDS: &str = "access not allowed";
        let Some(client) = self.clients.get_mut(&id) else { return };
        if let Some(control) = &mut client.control { control.reason = WORDS; }
        let words = if client.session.is_some() { format!("[{WORDS}]") } else { WORDS.to_owned() };
        // What it had still to do does not happen.
        if let Some(queue) = self.queues.get_mut(&id) { queue.items.clear(); }
        self.end_client(id, &words);
    }

    pub fn server_access(&mut self, command: &Command, state: &State) -> Result<(), String> {
        // The original names it in the usage, and does not know it.
        if command.has('t') { return Err("command server-access: unknown flag -t".to_owned()); }
        if command.has('l') {
            let lines: Vec<String> = self.access.values().map(|(name, writes)| format!("{name} ({})", if *writes { 'W' } else { 'R' })).collect();
            for line in lines { self.print(state, &line); }
            return Ok(());
        }
        let Some(name) = command.arg(0) else { return Err("missing user argument".to_owned()) };
        let name = self.told_for(state, state.current, &name);
        let Some(user) = bu_sys::accounts::user(name.as_bytes()) else { return Err(format!("unknown user: {name}")) };
        let uid = user.uid;
        if uid == 0 || uid == self.user.0 { return Err(format!("{name} owns the server, can't change access")); }
        for (a, b) in [('a', 'd'), ('r', 'w')] {
            if command.has(a) && command.has(b) { return Err(format!("-{a} and -{b} cannot be used together")); }
        }
        let theirs: Vec<u32> = self.clients.values().filter(|client| client.uid == uid).map(|client| client.id).collect();
        if command.has('d') {
            if self.access.remove(&uid).is_none() { return Err(format!("user {name} not found")); }
            for id in theirs { self.turn_away(id); }
            return Ok(());
        }
        if command.has('a') {
            if self.access.contains_key(&uid) { return Err(format!("user {name} is already added")); }
            self.access.insert(uid, (name.clone(), true));
        }
        if command.has('r') || command.has('w') {
            let writes = command.has('w');
            self.access.insert(uid, (name, writes));
            for id in theirs {
                let Some(client) = self.clients.get_mut(&id) else { continue };
                (client.read_only, client.is_guest) = (!writes, !writes);
            }
        }
        Ok(())
    }
}
