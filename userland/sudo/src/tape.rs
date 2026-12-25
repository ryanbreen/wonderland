//! The log of a session, for sudoreplay(8): what the command reads and writes.
//! The settings and the tags of sudoers(5) say which streams go into it.
use super::*;
use bu_iolog::{Info, Manner, Names, Place, Tape};
use bu_time::{Timestamp, Zone};

/// What a log says about the command.
pub struct Scene<'a> {
    pub target: &'a Known,
    /// The group of -g.
    pub group: Option<&'a Group>,
    pub path: &'a Path,
    /// Its name for itself, and its arguments.
    pub words: &'a [OsString],
    pub env: &'a launch::Env,
}

impl Call<'_> {
    /// Start a log, if the policy wants one. Without it the command does not run,
    /// unless `ignore_iolog_errors` says so.
    pub fn tape(
        &mut self,
        db: &Database,
        permit: &Permit,
        scene: &Scene,
    ) -> Result<Option<Arc<Tape>>, u8> {
        if !permit.logs.contains(&true) {
            return Ok(None);
        }
        match self.new_tape(db, permit.logs, scene) {
            Ok(tape) => {
                if let Some(event) = &mut self.event {
                    event.log = Some(tape.id.clone());
                }
                Ok(Some(Arc::new(tape)))
            }
            Err(why) if self.defaults.ignore_iolog_errors => {
                say(&[why.as_bytes()]);
                Ok(None)
            }
            Err(why) => {
                let why = why.as_bytes();
                Err(self.refuse_as("session-log", Matter::Other, why, &[why]))
            }
        }
    }
    fn new_tape(&self, db: &Database, streams: [bool; 5], scene: &Scene) -> Result<Tape, String> {
        let on = &self.defaults;
        let (caller, target) = (&self.caller.account, &scene.target.account);
        let named = |gid: u32| {
            let rows = db.group.lines();
            let mut rows = rows.filter_map(|line| parse::Group::parse(line.as_bytes()));
            let row = rows.find(|row| row.gid == gid);
            row.map_or(gid.to_string().into_bytes(), |row| row.fields[0].to_vec())
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.map_err(|e| e.to_string())?;
        let time = (now.as_secs() as i64, now.subsec_nanos());
        let own_group = named(caller.gid);
        let target_group = match scene.group {
            Some((name, _)) => name.clone(),
            None => named(target.gid),
        };
        let command = scene.path.file_name().unwrap_or_default();
        // The caller's TZ has no say in where a log goes.
        let zone = Zone::load(None).unwrap_or_else(|_| Zone::utc());
        let names = Names {
            user: caller.name.as_bytes(),
            group: &own_group,
            target: target.name.as_bytes(),
            target_group: &target_group,
            host: self.short(),
            command: command.as_bytes(),
            time: Timestamp::new(time.0, 0).map_err(|_| "no time")?,
            zone: &zone,
        };
        let place = Place {
            dir: &on.iolog_dir,
            file: &on.iolog_file,
            owner: self.owner(db),
            mode: on.iolog_mode,
            last: on.maxseq,
        };
        let text = |words: &[OsString]| words.iter().map(|w| w.as_bytes().to_vec()).collect();
        let pairs = |(name, value): (&OsStr, &OsStr)| {
            [name.as_bytes(), b"=", value.as_bytes()].concat()
        };
        let (lines, columns) = job::terminal().map_or((24, 80), |tty| job::size(&tty));
        let event = self.event.as_ref();
        let info = Info {
            time,
            user: caller.name.clone().into_bytes(),
            target: target.name.clone().into_bytes(),
            group: scene.group.map(|(name, _)| name.clone()),
            tty: self.tty.as_ref().map(|tty| format!("/dev/{tty}").into_bytes()),
            lines,
            columns,
            root: event.and_then(|event| event.root.clone()),
            dir: event.map(|event| event.dir.clone()),
            command: scene.path.as_os_str().as_bytes().to_vec(),
            words: text(scene.words),
            host: Some(self.short().to_vec()),
            target_id: Some(target.uid),
            group_id: scene.group.map(|(_, gid)| *gid),
            env: scene.env.iter().map(|(k, v)| pairs((k, v))).collect(),
            callers_env: std::env::vars_os().map(|(k, v)| pairs((&k, &v))).collect(),
        };
        let prompts = || {
            // The policy has been checked, so each of them can be read.
            let prompts = on.passprompt_regex.iter();
            prompts.filter_map(|text| bu_sudoers::prompt(text).ok()).collect()
        };
        let manner = Manner {
            streams,
            compress: on.compress_io,
            flush: on.iolog_flush,
            lenient: on.ignore_iolog_errors,
            prompts: (!on.log_passwords).then(prompts),
        };
        Tape::new(&place, &names, &info, manner)
    }
    /// The user and the group for the files. As in the original, one that does
    /// not exist leaves them to root.
    fn owner(&self, db: &Database) -> (u32, u32) {
        let mut owner = (0, 0);
        if let Some(name) = &self.defaults.iolog_user {
            match Known::look(db, OsStr::from_bytes(name)) {
                Some(known) => owner = (known.account.uid, known.account.gid),
                None => say(&[b"unknown user ", name]),
            }
        }
        if let Some(name) = &self.defaults.iolog_group {
            if let Ok((_, gid)) = group(OsStr::from_bytes(name)) {
                owner.1 = gid;
            }
        }
        owner
    }

    /// Complete the log, and say so if that did not go as it should. Every way
    /// out after `tape` comes through here, and a second time does nothing.
    pub fn untape(&self, tape: Option<&Tape>) {
        if let Some(why) = tape.and_then(Tape::finish) {
            say(&[why.as_bytes()]);
            self.tell(Matter::Other, Some(why.as_bytes()));
        }
    }
}
