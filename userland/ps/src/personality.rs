//! The formats and the selection of other systems, ps(1) PERSONALITY. The rows are the
//! headings and values that the reference shows under each name.

/// How ps reads its options and what it shows.
pub struct Personality {
    /// Names in lower case.
    names: &'static [&'static str],
    /// Options with a dash are BSD options too, but for the long ones.
    pub dashes: bool,
    /// Without other options ps lists and selects as BSD does.
    pub bsd: bool,
    /// The option h does not hide the headings.
    pub headings: bool,
    /// BSD selections leave out the leaders of sessions, unless there is a g.
    pub leaders: bool,
    /// The option -x shows whole command lines.
    pub extend: bool,
    /// The format -l shows whole command lines.
    pub whole: bool,
    /// The heading of the user in -f.
    pub user: &'static str,
    /// The priority, the address, and the size in -l.
    pub priority: &'static str,
    pub address: &'static str,
    /// Formats by the letters of their options, with a dash for those of System V.
    formats: &'static [(&'static str, &'static str)],
}

const PLAIN: Personality = Personality {
    names: &[],
    dashes: false,
    bsd: false,
    headings: false,
    leaders: false,
    extend: false,
    whole: false,
    user: "user=UID",
    priority: "opri",
    address: "addr_1,sz",
    formats: &[],
};

pub static DEFAULT: Personality = PLAIN;

const START: (&str, &str) = ("-fj", "uid,pid,ppid,start_time,tname,bsdtime,pgid,sid,args");
const LONG_JOBS: (&str, &str) = (
    "-lj",
    "f,s,uid,pid,ppid,priority,ni,wchan,tname,bsdtime,pgid,sid,ucomm",
);
const BSD_LONG: (&str, &str) = (
    "l",
    "uid,pid,ppid,cpu,pri,ni,vsz,rss,wchan,stat,tt,time,args",
);
const BSD_USER: (&str, &str) = ("u", "user,pid,%cpu,%mem,vsz,rss,tt,stat,start,time,args");
const BSD_JOBS: (&str, &str) = ("j", "user,pid,ppid,pgid,sess,jobc,stat,tt,time,args");
const BSD_MEMORY: (&str, &str) = (
    "v",
    "pid,stat,time,sl,re,pagein,vsz,rss,lim,tsiz,%cpu,%mem,args",
);
const PAGES: (&str, &str) = (
    "m",
    "pid,tname,majflt,minflt,m_trs,m_drs,m_size,m_swap,rss,m_share,m_lrs,m_dt,args",
);

static OTHERS: &[Personality] = &[
    Personality {
        names: &["390", "os390", "s390"],
        formats: &[("-j", "pid,sid,pgrp,tname,time,args"), START, LONG_JOBS],
        ..PLAIN
    },
    Personality {
        names: &["aix"],
        formats: &[BSD_LONG, BSD_USER, BSD_JOBS, BSD_MEMORY],
        ..PLAIN
    },
    Personality {
        names: &["bsd"],
        dashes: true,
        bsd: true,
        headings: true,
        formats: &[BSD_LONG, BSD_USER, BSD_JOBS, BSD_MEMORY],
        ..PLAIN
    },
    Personality {
        names: &["compaq", "digital", "tru64"],
        bsd: true,
        headings: true,
        formats: &[
            ("-f", "user,pid,ppid,c,start,tname,time,args=CMD"),
            ("-l", "f,s,uid,pid,ppid,c,pri,ni,addr,sz,wchan,tt,time,ucmd"),
            ("-j", "user,pid,ppid,pgid,sess,jobc,s,tname,time,args"),
            START,
            (
                "-fl",
                "f,s,uid,pid,ppid,%cpu,pri,ni,rss,wchan,start,time,args",
            ),
            LONG_JOBS,
            (
                "l",
                "uid,pid,ppid,cp,pri,ni,vsz,rss,wchan,s,tname,time,args",
            ),
            ("u", "user,pid,%cpu,%mem,vsz,rss,tt,s,start,time,args"),
            ("j", "user,pid,ppid,pgid,sess,jobc,s,tname,time,args"),
            ("v", "pid,tt,s,time,sl,pagein,vsz,rss,%cpu,%mem,args"),
            (
                "s",
                "uid,pid,cursig,pending,blocked,ignored,caught,stat,tname,args",
            ),
        ],
        ..PLAIN
    },
    Personality {
        names: &["debian", "gnu"],
        bsd: true,
        formats: &[
            ("-f", "uid,pid,ppid,start_time,tname,bsdtime,args"),
            (
                "-l",
                "f,s,uid,pid,ppid,priority,ni,wchan,tname,bsdtime,ucomm",
            ),
            ("-j", "pid,tname,s,bsdtime,pgid,sid,ucomm"),
            START,
            LONG_JOBS,
            PAGES,
        ],
        ..PLAIN
    },
    Personality {
        names: &["hp", "hpux"],
        extend: true,
        ..PLAIN
    },
    Personality {
        names: &["irix", "sgi"],
        priority: "priority",
        address: "sgi_p,sz,sgi_rss",
        ..PLAIN
    },
    Personality {
        names: &["linux"],
        user: "user",
        address: "sgi_p,sz",
        ..PLAIN
    },
    Personality {
        names: &["old"],
        dashes: true,
        bsd: true,
        formats: &[PAGES],
        ..PLAIN
    },
    Personality {
        names: &["sunos4"],
        bsd: true,
        leaders: true,
        whole: true,
        formats: &[BSD_LONG, BSD_USER, BSD_JOBS, BSD_MEMORY],
        ..PLAIN
    },
];

impl Personality {
    /// The one that the environment names. Any other name stands for the usual one.
    pub fn named(variable: impl Fn(&str) -> Option<Vec<u8>>) -> &'static Self {
        let name = if variable("I_WANT_A_BROKEN_PS").is_some() {
            b"old".to_vec()
        } else if variable("_XPG").is_some() {
            return &DEFAULT;
        } else {
            ["PS_PERSONALITY", "CMD_ENV"]
                .into_iter()
                .filter_map(variable)
                .find(|name| !name.is_empty())
                .unwrap_or_default()
        };
        let own = |p: &&Personality| {
            p.names
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n.as_bytes()))
        };
        OTHERS.iter().find(own).unwrap_or(&DEFAULT)
    }
    pub fn format(&self, letters: &str) -> Option<&'static str> {
        self.formats
            .iter()
            .find(|(own, _)| *own == letters)
            .map(|(_, fields)| *fields)
    }
}
