//! What runs before the first line: the file of the system, and that of the user.
use crate::{
    library,
    session::{path, Shell},
    text::shown,
};
use bu_js::Vm;
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::MetadataExt,
};

/// The file of the system.
const SYSTEM: &[u8] = b"/etc/bshrc";

impl Shell {
    /// Run a startup file, if it is there. An error is told, and the session goes on.
    fn start_with(&self, vm: &mut Vm, name: &[u8], own: bool) {
        let told = |why: &str| self.complain(&format!("not loading {}: {why}", shown(name)));
        let mut file = match fs::File::open(path(name)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => return told(&bu_diag::file_error(&error)),
        };
        if own {
            let Ok(about) = file.metadata() else { return };
            let (real, effective) = bu_sys::user_ids();
            if real != effective {
                return told("this process has the rights of another user");
            }
            if about.uid() != real && about.uid() != 0 {
                return told("owned by another user");
            }
            if about.mode() & 0o022 != 0 {
                return told("writable by group or others");
            }
        }
        let mut text = Vec::new();
        if let Err(error) = file.read_to_end(&mut text) {
            return told(&bu_diag::file_error(&error));
        }
        let result = self.evaluate(vm, &shown(name), library::script(&text), true);
        let result = result.and_then(|_| self.turn(vm));
        self.conclude(vm, result.map(|_| None));
        self.status.set(0);
        self.forget_interrupt();
    }

    pub fn load_system_file(&self, vm: &mut Vm) {
        self.start_with(vm, SYSTEM, false);
    }

    /// Prepare the session of a user.
    pub fn load_user_file(&self, vm: &mut Vm) {
        let account = bu_sys::accounts::database::user_by_id(bu_sys::user_ids().0);
        let home = account
            .map(|user| user.home)
            .filter(|home| !home.is_empty());
        if self.variable(b"HOME").is_none() {
            self.variables.borrow_mut().set(b"HOME", home.as_deref());
        }
        // Whoever sets HOME does not choose what runs here.
        if let Some(home) = home.or_else(|| self.home(b"")) {
            self.start_with(vm, &[&home[..], b"/.bshrc"].concat(), true);
        }
        let programs = self.own_home().map(|home| [&home[..], b"/bin"].concat());
        if let Some(own) = programs.filter(|own| path(own).is_dir()) {
            let list = self.search_list();
            if !list.split(|b| *b == b':').any(|name| name == own) {
                let sign: &[u8] = if list.is_empty() { b"" } else { b":" };
                let list = [&list[..], sign, &own].concat();
                self.variables.borrow_mut().set(b"PATH", Some(&list));
            }
        }
    }
}
