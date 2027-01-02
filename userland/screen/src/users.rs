//! Who may do what in a session with more than one user, and the password of a session.
use crate::{
    displays::Leave,
    model::{Context, Id, Lock, Session, User, Window},
    prompt::Ask,
};
use std::collections::BTreeMap;

const READ: u8 = 1;
const WRITE: u8 = 2;
const RUN: u8 = 4;
const ALL: u8 = READ | WRITE | RUN;

fn bit(letter: char) -> u8 {
    match letter {
        'r' => READ,
        'w' => WRITE,
        'x' => RUN,
        _ => 0,
    }
}

/// Bits after they were changed as `+rw-x` says, or `None` if it says nothing.
fn changed(bits: u8, change: &str) -> Option<u8> {
    let (mut bits, mut adds) = (bits, None);
    for c in change.chars() {
        match (c, adds) {
            ('+' | '-', _) => adds = Some(c == '+'),
            ('r' | 'w' | 'x', Some(true) | None) => bits |= bit(c),
            ('r' | 'w' | 'x', Some(false)) => bits &= !bit(c),
            _ => return None,
        }
    }
    (!change.is_empty()).then_some(bits)
}

impl User {
    pub fn new(name: &str, escape: (u8, u8)) -> Self {
        Self {
            name: name.to_owned(),
            buffer: Vec::new(),
            escape,
            access: ALL,
            runs: true,
            commands: BTreeMap::new(),
            group: None,
            password: None,
            umask: BTreeMap::new(),
        }
    }
}

impl Session {
    /// The user behind a connection, if the session knows one.
    pub fn known_user(&self, uid: u32) -> Option<usize> {
        if uid == bu_sys::user_ids().0 {
            return Some(0);
        }
        let name = bu_mux::text::from_bytes(&bu_sys::accounts::user_by_id(uid)?.name);
        self.users.iter().position(|user| user.name == name)
    }

    pub fn has_right(&self, user: usize, window: Option<&Window>, letter: char) -> bool {
        if user == 0 {
            return true;
        }
        let Some(own) = self.users.get(user) else {
            return false;
        };
        let bits = window
            .and_then(|window| window.access.get(&user).copied())
            .unwrap_or(own.access);
        bits & bit(letter) != 0
            || own
                .group
                .is_some_and(|leader| leader != user && self.has_right(leader, window, letter))
    }

    /// Whether a user may see what is in a window. All that shows some of it to anybody asks this.
    pub fn may_see(&self, user: usize, window: &Window) -> bool {
        self.has_right(user, Some(window), 'r')
    }

    /// The title of a window for a user. What its program chose is part of what is in it.
    pub fn title_for<'a>(&self, user: usize, window: &'a Window) -> &'a str {
        if self.may_see(user, window) {
            &window.title
        } else {
            &window.given_title
        }
    }

    /// Rights have changed. What a display may not show any longer goes from it.
    fn rights_changed(&mut self) {
        let ids: Vec<Id> = self.displays.keys().copied().collect();
        for id in ids {
            self.leave_hidden_copies(id);
        }
        self.redraw_all();
    }

    pub fn may_run(&self, user: usize, command: &str) -> bool {
        if user == 0 {
            return true;
        }
        let Some(own) = self.users.get(user) else {
            return false;
        };
        own.commands.get(command).copied().unwrap_or(own.runs)
            || own
                .group
                .is_some_and(|leader| leader != user && self.may_run(leader, command))
    }

    /// The three characters in the list of displays.
    pub fn permissions(&self, user: usize, window: Option<Id>) -> String {
        let own = self.window(window);
        let has = |letter| self.has_right(user, own, letter);
        let foreign = own.is_some_and(|window| {
            window.lock != Lock::Off && window.writer.is_some_and(|writer| writer != user)
        });
        let mine =
            own.is_some_and(|window| window.lock != Lock::Off && window.writer == Some(user));
        [
            if !has('r') {
                '-'
            } else if foreign {
                'R'
            } else {
                'r'
            },
            if foreign {
                '.'
            } else if !has('w') {
                '-'
            } else if mine {
                'W'
            } else {
                'w'
            },
            if has('x') { 'x' } else { '-' },
        ]
        .iter()
        .collect()
    }

    /// What others may do with a new window of a user.
    pub fn first_access(&self, user: usize) -> BTreeMap<usize, u8> {
        let Some(own) = self.users.get(user) else {
            return BTreeMap::new();
        };
        self.users
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(id, _)| *id != user)
            .filter_map(|(id, other)| {
                own.umask
                    .get(&other.name)
                    .or_else(|| own.umask.get("?"))
                    .map(|&bits| (id, bits))
            })
            .collect()
    }

    fn user_named(&mut self, name: &str) -> usize {
        if let Some(at) = self.users.iter().position(|user| user.name == name) {
            return at;
        }
        let escape = self.settings.escape;
        self.users.push(User::new(name, escape));
        self.users.len() - 1
    }

    fn users_of(&mut self, names: &str) -> Vec<usize> {
        if names == "*" {
            return (1..self.users.len()).collect();
        }
        names
            .split(',')
            .filter(|name| !name.is_empty())
            .map(|name| self.user_named(name))
            .collect()
    }

    pub fn acl_add(&mut self, names: &str, password: Option<&String>) {
        for user in self.users_of(names) {
            let Some(own) = self.users.get_mut(user) else {
                continue;
            };
            (own.access, own.runs) = (ALL, true);
            own.commands.clear();
            if password.is_some() {
                own.password = password.filter(|password| *password != "none").cloned();
            }
        }
        self.rights_changed();
    }

    pub fn acl_change(&mut self, context: &Context, names: &str, change: &str, list: &str) {
        if changed(0, change).is_none() {
            return self.complain(context, "aclchg: permissions are r, w, and x, after + or -");
        }
        for user in self.users_of(names).into_iter().filter(|user| *user != 0) {
            for item in list.split(',').filter(|item| !item.is_empty()) {
                if item.contains('#') && item.chars().all(|c| matches!(c, '#' | '?')) || item == "?"
                {
                    if item.contains('#') {
                        let own = &mut self.users[user];
                        own.access = changed(own.access, change).unwrap_or(own.access);
                        for window in self.windows.values_mut() {
                            if let Some(bits) = window.access.get_mut(&user) {
                                *bits = changed(*bits, change).unwrap_or(*bits);
                            }
                        }
                    }
                    if item.contains('?') {
                        let own = &mut self.users[user];
                        own.runs = changed(if own.runs { RUN } else { 0 }, change)
                            .is_some_and(|bits| bits & RUN != 0);
                        for runs in own.commands.values_mut() {
                            *runs = changed(if *runs { RUN } else { 0 }, change)
                                .is_some_and(|bits| bits & RUN != 0);
                        }
                    }
                } else if let Some((name, ..)) = crate::table::find(item) {
                    let own = &mut self.users[user];
                    let before = own.commands.get(*name).copied().unwrap_or(own.runs);
                    own.commands.insert(
                        (*name).to_owned(),
                        changed(if before { RUN } else { 0 }, change)
                            .is_some_and(|bits| bits & RUN != 0),
                    );
                } else if let Some(window) = self.window_named(item) {
                    let usual = self.users[user].access;
                    if let Some(window) = self.windows.get_mut(&window) {
                        let before = window.access.get(&user).copied().unwrap_or(usual);
                        window
                            .access
                            .insert(user, changed(before, change).unwrap_or(before));
                        // Who may not write any longer has no lock for it.
                        if change.contains("-w") && window.writer == Some(user) {
                            window.writer = None;
                        }
                    }
                } else {
                    self.complain(
                        context,
                        &format!("aclchg: {item}: no such window or command"),
                    );
                }
            }
        }
        self.rights_changed();
    }

    /// Forget a user, whose displays go away.
    pub fn acl_remove(&mut self, context: &Context, name: &str) {
        let Some(user) = self
            .users
            .iter()
            .skip(1)
            .position(|user| user.name == name)
            .map(|at| at + 1)
        else {
            return self.note(context, &format!("acldel: {name}: no such user"));
        };
        let ids: Vec<Id> = self
            .displays
            .values()
            .filter(|display| display.user == user)
            .map(|display| display.id)
            .collect();
        for id in ids {
            self.detach(id, Leave::Remote);
        }
        // The others keep their numbers: nobody can come in with an empty name.
        let own = &mut self.users[user];
        *own = User {
            access: 0,
            runs: false,
            ..User::new("", own.escape)
        };
        self.note(context, &format!("{name} removed from acl database"));
    }

    pub fn acl_group(&mut self, context: &Context, name: &str, leader: Option<&String>) {
        let user = self.user_named(name);
        match leader {
            Some(leader) => {
                let leader = if leader == "none" {
                    None
                } else {
                    Some(self.user_named(leader))
                };
                // A group in a circle would never end.
                let mut at = leader;
                while let Some(next) = at {
                    if next == user {
                        return self.complain(context, "aclgrp: a user cannot lead the own group");
                    }
                    at = self.users[next].group;
                }
                self.users[user].group = leader;
                self.rights_changed();
            }
            None => {
                let group = self.users[user]
                    .group
                    .map_or("none", |leader| &self.users[leader].name)
                    .to_owned();
                self.say(context, &format!("{name}'s groups: {group}."));
            }
        }
    }

    pub fn set_umask(&mut self, context: &Context, words: &[String]) {
        for word in words {
            let Some(at) = word.find(['+', '-']) else {
                return self.complain(context, "umask: bits come after + or -");
            };
            let (names, change) = word.split_at(at);
            if changed(0, change).is_none() {
                return self.complain(context, "umask: permissions are r, w, and x, after + or -");
            }
            let names: Vec<String> = if names.is_empty() {
                self.users
                    .iter()
                    .skip(1)
                    .map(|user| user.name.clone())
                    .chain(["?".to_owned()])
                    .collect()
            } else {
                names.split(',').map(str::to_owned).collect()
            };
            let own = &mut self.users[context.user];
            for name in names {
                let before = own.umask.get(&name).copied().unwrap_or(ALL);
                own.umask
                    .insert(name, changed(before, change).unwrap_or(before));
            }
        }
    }

    pub fn new_password(&mut self, id: Id, first: Option<String>, input: &str) {
        let Some(first) = first else {
            return self.ask(
                id,
                "Retype new password:",
                Ask::NewPassword(Some(input.to_owned())),
                "",
            );
        };
        if first != input {
            return self.tell(id, "[ Passwords don't match - checking turned off ]");
        }
        if input.is_empty() {
            self.settings.password = None;
            return self.tell(id, "[ No password - no secure ]");
        }
        let hash = bu_crypt::salt()
            .ok()
            .and_then(|salt| bu_crypt::hash(input.as_bytes(), &format!("$6${salt}")).ok());
        let Some(hash) = hash else {
            return self.tell(id, "[ No password was set ]");
        };
        let Some(user) = self.displays.get(&id).map(|display| display.user) else {
            return;
        };
        self.users[user].buffer = hash.clone().into_bytes();
        self.settings.password = Some(hash);
        self.tell(id, "[ Password moved into copybuffer ]");
    }

    /// Keys of a display that does not know the password yet.
    pub fn type_password(&mut self, id: Id, bytes: &[u8]) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let Some(pending) = &mut display.pending else {
            return;
        };
        for (at, &byte) in bytes.iter().enumerate() {
            match byte {
                b'\r' | b'\n' => {
                    if !bu_crypt::check(pending.password.as_bytes(), &pending.typed).matches {
                        return self.detach(id, Leave::Refused);
                    }
                    let pick = display.pending.take().and_then(|pending| pending.pick);
                    display.stopped = false;
                    display.enter();
                    self.arrive(id, pick.as_deref());
                    return if at + 1 < bytes.len() {
                        self.take_typed(id, &bytes[at + 1..], false)
                    };
                }
                3 | 4 | 7 => return self.detach(id, Leave::Refused),
                8 | 127 => {
                    pending.typed.pop();
                }
                byte => pending.typed.push(byte),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_change() {
        assert_eq!(
            (
                changed(ALL, "-w"),
                changed(0, "+rx"),
                changed(WRITE, "-w+r"),
                changed(0, "rwx"),
                changed(0, "+q"),
                changed(0, "")
            ),
            (
                Some(READ | RUN),
                Some(READ | RUN),
                Some(READ),
                Some(ALL),
                None,
                None
            )
        );
    }
}
