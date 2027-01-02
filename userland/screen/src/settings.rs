//! How a session is before a configuration changes it.
use crate::{
    draw::CAPTION,
    model::{Defaults, Flow, Hard, Lock, Settings},
    server::Start,
};
use std::{collections::BTreeMap, time::Duration};

impl Settings {
    pub fn new(start: &Start, shell: Option<String>) -> Self {
        let new = Defaults {
            flow: Flow::Auto,
            wrap: true,
            monitor: false,
            silence: false,
            lines: 100,
            log: false,
            slowpaste: 0,
            writelock: Lock::Off,
            bce: false,
            encoding: start.encoding,
            hstatus: String::new(),
            dynamic_title: true,
        };
        let shell = start
            .shell
            .clone()
            .or(shell)
            .filter(|shell| !shell.is_empty())
            .unwrap_or_else(|| "/bin/sh".to_owned());
        let mut own = Self {
            new,
            break_type: crate::line::USUAL,
            msgwait: Duration::from_secs(5),
            msgminwait: Duration::from_secs(1),
            vbell: false,
            vbellwait: Duration::from_secs(1),
            bell_msg: "Bell in window %n".to_owned(),
            activity: "Activity in window %n".to_owned(),
            vbell_msg: "   Wuff,  Wuff!!  ".to_owned(),
            silencewait: 30,
            caption: CAPTION.to_owned(),
            caption_always: false,
            caption_top: false,
            hard: Hard::Message,
            hard_always: false,
            hard_on: true,
            hard_string: "%h".to_owned(),
            buffer_file: "/tmp/screen-exchange".to_owned(),
            log_file: start
                .log_file
                .clone()
                .unwrap_or_else(|| "screenlog.%n".to_owned()),
            log_flush: 10,
            stamp: false,
            stamp_after: 120,
            stamp_string: "-- %n:%t -- time-stamp -- %M/%d/%y %c:%s --\n".to_owned(),
            shell,
            shell_title: start.title.clone(),
            term: start.term.clone(),
            maptimeout: 300,
            startup_message: true,
            zombie: None,
            zombie_onerror: false,
            zombie_timeout: 0,
            hardcopy_append: false,
            hardcopy_folder: None,
            idle: None,
            blanker: Vec::new(),
            detach_message: String::new(),
            autodetach: true,
            list_string: "%4n %t%=%f".to_owned(),
            list_title: " Num Name%=Flags".to_owned(),
            time_string: "%c:%s %M %d %H%? %l%?".to_owned(),
            renditions: BTreeMap::from([
                ("bell", "=ub".to_owned()),
                ("monitor", "=b".to_owned()),
                ("silence", "=u".to_owned()),
            ]),
            attribute_colors: BTreeMap::new(),
            crlf: false,
            ignorecase: false,
            verbose: false,
            maxwin: 100,
            mark_keys: BTreeMap::new(),
            autosave: true,
            layout_attach: None,
            altscreen: false,
            mouse: false,
            mode: 0o620,
            focus_least: (0, 0),
            multiuser: false,
            escape: start
                .escape
                .as_deref()
                .and_then(crate::parse::two_keys)
                .unwrap_or((1, b'a')),
            capabilities: Vec::new(),
            password: None,
            wanted: (String::new(), false),
        };
        own.given(start);
        own
    }

    /// What the command line said about windows. The configuration can say something else, but not for the window that the command line asks for.
    pub fn given(&mut self, start: &Start) {
        if let Some(lines) = start.lines {
            self.new.lines = lines;
        }
        if start.log {
            self.new.log = true;
        }
        if let Some(flow) = start.flow {
            self.new.flow = match flow {
                '0' => Flow::Off,
                'a' => Flow::Auto,
                _ => Flow::On,
            };
        }
    }
}
