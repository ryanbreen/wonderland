//! The text of --help, a section at a time, and what --info tells.
use std::io::{self, Write};

pub const USAGE: &str = "
Usage:
 ps [options]

 Try 'ps --help <simple|list|output|threads|misc|all>'
  or 'ps --help <s|l|o|t|m|a>'
 for additional help text.

For more details see ps(1).";

const SIMPLE: &str = "
Which processes, without a list:
 -A, -e               every process
 -a                   those with a terminal, but no session leaders
  a                   those with a terminal, of every user
 -d                   every process but session leaders
 -N, --deselect       those that the other options leave out
  r                   among them, only those that run now
  T                   those of this terminal
  x                   those without a terminal too
";
const LIST: &str = "
Which processes, by a list with commas or spaces between its items:
 -C NAME              the name of the command
 -G, --Group GROUP    the real group, by name or number
 -g, --group GROUP    the effective group, or the session when all are numbers
 -p, p, --pid PID     the process
     --ppid PID       the parent
 -q, q, --quick-pid PID
                      the process, read alone and shown in the order given
 -s, --sid SESSION    the session
 -t, t, --tty TTY     the terminal
 -u, U, --user USER   the effective user, by name or number
 -U, --User USER      the real user, by name or number
";
const OUTPUT: &str = "
What to show of each:
 -f                   more, with whole command lines
 -F                   more than -f
 -l, l                a long line with states and priorities
 -j, j                process groups and sessions
  s                   signals
  u                   users, and the use of the processor and memory
  v                   memory
  X                   registers
 -o, o, --format FIELD[:WIDTH][=HEADING],...
                      these fields
 -O, O FIELD,...      the default, with these fields added
 -P                   the processor too
 -M, Z                the security label too
     --context        the security label, in a form of its own
 -y                   with -l, resident memory in place of flags and address
How to show it:
 -D, --date-format FORMAT
                      dates of the field lstart by strftime(3)
     --delimiter BYTE this byte between fields, without padding
  f, --forest         a tree, drawn before the commands
 -H                   a tree, by indentation
  h, --no-headers     no headings
     --headers        headings again on each page
     --cols, --columns, --width NUMBER
                      the width of the screen
     --rows, --lines NUMBER
                      the height of the screen
     --signames       names of signals in place of masks
";
const THREADS: &str = "
Threads:
  H                   each as if it were a process
 -L                   each, with the columns LWP and NLWP
 -T                   each, with the column SPID
 -m, m                each below its process
";
const MISC: &str = "
Other options:
 -c                   scheduling classes, with -l and others
  c                   the name of the command in place of its line
  e                   the environment after the command
  k, --sort [+|-]FIELD,...
                      sort by these fields, or in reverse with -
  L                   list the names of the fields
  n                   numbers in place of the names of users and groups
  S, --cumulative     add the time of children that have ended
 -w, w                a wider line, and without a limit when given twice
     --info           what ps takes from the system, for a report of a problem
 -V, V, --version     the version
     --help [SECTION] this text, or one section of it
";
const MORE: &str = "\nps(1) says more.";

/// The text for a section, by its name or first letter. Anything else gets the usage.
pub fn section(name: &[u8]) -> String {
    let parts: &[&str] = match name {
        b"s" | b"simple" => &[SIMPLE],
        b"l" | b"list" => &[LIST],
        b"o" | b"output" => &[OUTPUT],
        b"t" | b"threads" => &[THREADS],
        b"m" | b"misc" => &[MISC],
        b"a" | b"all" => &[SIMPLE, LIST, OUTPUT, THREADS, MISC],
        _ => return USAGE.into(),
    };
    format!("\nUsage:\n ps [options]\n{}{MORE}", parts.concat())
}

/// The facts of --info. A width without a limit is shown as 0.
pub struct Info {
    pub width: Option<usize>,
    pub height: usize,
    pub user: u32,
    pub terminal: u32,
    pub page: u64,
}
impl Info {
    pub fn print(&self, version: &str, out: &mut dyn Write) -> io::Result<()> {
        // proc_pid_stat(5) packs the numbers of the terminal like this.
        let major = self.terminal >> 8 & 0xfff;
        let minor = self.terminal & 0xff | self.terminal >> 12 & 0xfff00;
        writeln!(out, "{version}")?;
        writeln!(
            out,
            "screen_cols={} screen_rows={}",
            self.width.unwrap_or(0),
            self.height
        )?;
        writeln!(
            out,
            "EUID={} TTY={major},{minor} page_size={}",
            self.user, self.page
        )
    }
}
