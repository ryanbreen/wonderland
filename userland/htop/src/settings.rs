//! The settings and htoprc, the file that keeps them. It has the form of Debian's htop, so
//! that each reads what the other wrote; lines that neither knows stay where they are.
use crate::{fields, meters};
use std::{
    ffi::OsString,
    fs, io,
    io::Write,
    os::unix::{
        ffi::OsStringExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

macro_rules! options {
    ($($name:ident $key:literal $default:literal)*) => {
        /// A setting that is one number.
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Opt { $($name),* }
        const KEYS: &[(&str, i32)] = &[$(($key, $default)),*];
    };
}
// In the order of the file.
options! {
    HideKernelThreads "hide_kernel_threads" 1
    HideUserThreads "hide_userland_threads" 0
    HideInContainer "hide_running_in_container" 0
    ShadowOtherUsers "shadow_other_users" 0
    ShowThreadNames "show_thread_names" 0
    ShowProgramPath "show_program_path" 1
    HighlightBaseName "highlight_base_name" 0
    HighlightDeletedExe "highlight_deleted_exe" 1
    ShadowDistributionPath "shadow_distribution_path_prefix" 0
    HighlightMegabytes "highlight_megabytes" 1
    HighlightThreads "highlight_threads" 1
    HighlightChanges "highlight_changes" 0
    HighlightDelay "highlight_changes_delay_secs" 5
    FindCommInCmdline "find_comm_in_cmdline" 1
    StripExeFromCmdline "strip_exe_from_cmdline" 1
    ShowMergedCommand "show_merged_command" 0
    HeaderMargin "header_margin" 1
    ScreenTabs "screen_tabs" 1
    DetailedCpuTime "detailed_cpu_time" 0
    CpuCountFromOne "cpu_count_from_one" 0
    ShowCpuUsage "show_cpu_usage" 1
    ShowCpuFrequency "show_cpu_frequency" 0
    ShowCpuTemperature "show_cpu_temperature" 0
    DegreeFahrenheit "degree_fahrenheit" 0
    ShowCachedMemory "show_cached_memory" 1
    UpdateProcessNames "update_process_names" 0
    AccountGuest "account_guest_in_cpu_meter" 0
    ColorScheme "color_scheme" 0
    EnableMouse "enable_mouse" 1
    Delay "delay" 15
    HideFunctionBar "hide_function_bar" 0
}

/// How the columns of the header share its width, in percent.
pub const LAYOUTS: [(&str, &[u8]); 13] = [
    ("one_100", &[100]),
    ("two_50_50", &[50, 50]),
    ("two_33_67", &[33, 67]),
    ("two_67_33", &[67, 33]),
    ("three_33_34_33", &[33, 34, 33]),
    ("three_25_25_50", &[25, 25, 50]),
    ("three_25_50_25", &[25, 50, 25]),
    ("three_50_25_25", &[50, 25, 25]),
    ("three_40_30_30", &[40, 30, 30]),
    ("three_30_40_30", &[30, 40, 30]),
    ("three_30_30_40", &[30, 30, 40]),
    ("three_40_20_40", &[40, 20, 40]),
    ("four_25_25_25_25", &[25, 25, 25, 25]),
];
const TWO: usize = 1;

/// One screen of the list: its columns, and how it is sorted.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub columns: Vec<u16>,
    pub sort: u16,
    pub tree_sort: u16,
    pub largest_first: bool,
    pub tree_largest_first: bool,
    pub tree: bool,
    pub tree_by_pid: bool,
    pub collapsed: bool,
    unknown: Vec<String>,
}
/// The screens of an htop without a file. Only one shows what the kernel tells of disks.
fn screens(main: Screen, native: bool) -> Vec<Screen> {
    let disks = (!native).then(|| Screen::new("I/O", &DISKS, fields::IO_RATE));
    [main].into_iter().chain(disks).collect()
}

impl Screen {
    fn main(native: bool) -> Self {
        let mut main = Self::new("Main", &MAIN, fields::PERCENT_CPU);
        main.columns.retain(|&c| !native || c != fields::M_SHARE);
        main
    }
    pub fn new(name: &str, columns: &[u16], sort: u16) -> Self {
        Self {
            name: name.into(),
            columns: columns.to_vec(),
            sort,
            tree_sort: fields::PID,
            largest_first: fields::get(sort).largest_first,
            tree_largest_first: false,
            tree: false,
            tree_by_pid: false,
            collapsed: false,
            unknown: Vec::new(),
        }
    }
    /// The column that the list is sorted by now, and whether the largest value is first.
    pub fn order(&self) -> (u16, bool) {
        match self.tree {
            true if self.tree_by_pid => (fields::PID, self.tree_largest_first),
            true => (self.tree_sort, self.tree_largest_first),
            false => (self.sort, self.largest_first),
        }
    }
    pub fn sort_by(&mut self, field: u16) {
        let first = fields::get(field).largest_first;
        if self.tree {
            (self.tree_sort, self.tree_largest_first) = (field, first);
            self.tree_by_pid = false;
        } else {
            (self.sort, self.largest_first) = (field, first);
        }
    }
    pub fn invert(&mut self) {
        if self.tree {
            self.tree_largest_first ^= true;
        } else {
            self.largest_first ^= true;
        }
    }
    /// One line of the file below the screen's own.
    fn set(&mut self, key: &str, value: &str) -> bool {
        let number = number(value);
        match key {
            "sort_key" | "tree_sort_key" => {
                let field = fields::named(value).or_else(|| fields::numbered(number));
                if let Some(field) = field {
                    if key == "sort_key" {
                        self.sort = field;
                    } else {
                        self.tree_sort = field;
                    }
                }
            }
            "sort_direction" => self.largest_first = number < 0,
            "tree_sort_direction" => self.tree_largest_first = number < 0,
            "tree_view" => self.tree = number != 0,
            "tree_view_always_by_pid" => self.tree_by_pid = number != 0,
            "all_branches_collapsed" => self.collapsed = number != 0,
            _ => return false,
        }
        true
    }
}
fn direction(largest_first: bool) -> i32 {
    if largest_first {
        -1
    } else {
        1
    }
}

fn put(out: &mut String, key: &str, value: impl std::fmt::Display) {
    out.push_str(&format!("{key}={value}\n"));
}

const MAIN: [u16; 12] = [
    fields::PID,
    fields::USER,
    fields::PRIORITY,
    fields::NICE,
    fields::M_VIRT,
    fields::M_RESIDENT,
    fields::M_SHARE,
    fields::STATE,
    fields::PERCENT_CPU,
    fields::PERCENT_MEM,
    fields::TIME,
    fields::COMMAND,
];
const DISKS: [u16; 9] = [
    fields::PID,
    fields::USER,
    fields::IO_PRIORITY,
    fields::IO_RATE,
    fields::IO_READ_RATE,
    fields::IO_WRITE_RATE,
    fields::PERCENT_SWAP_DELAY,
    fields::PERCENT_IO_DELAY,
    fields::COMMAND,
];

/// A meter of the header as the file names it, and its mode.
#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub name: String,
    pub mode: u8,
}

pub struct Settings {
    values: Vec<i32>,
    pub layout: usize,
    pub header: Vec<Vec<Meter>>,
    pub screens: Vec<Screen>,
    pub active: usize,
    /// Lines that this program does not know.
    unknown: Vec<String>,
    path: Option<PathBuf>,
    /// Whether that is the usual place, whose folder is made.
    usual: bool,
    /// What reading that file gave: only over the same bytes is it written, or where nothing was.
    was: io::Result<Vec<u8>>,
    /// On macOS and FreeBSD, whose kernels tell less about a process.
    pub native: bool,
    /// Set by whatever changes a setting that the file keeps.
    pub changed: bool,
}

/// A number as strtol(3) reads it: what follows its digits does not count.
fn number(text: &str) -> i32 {
    let text = text.trim_start();
    let end = text
        .char_indices()
        .find(|&(n, c)| !(c.is_ascii_digit() || n == 0 && (c == '-' || c == '+')))
        .map_or(text.len(), |(n, _)| n);
    text[..end].parse().unwrap_or(0)
}

impl Settings {
    /// What an htop without a file starts with.
    pub fn new(processors: usize, native: bool) -> Self {
        let mut left = Vec::new();
        let mut right = Vec::new();
        let meter = |name: &str| Meter {
            name: name.into(),
            mode: meters::default_mode(name),
        };
        match processors {
            0..=4 => left.push(meter("AllCPUs")),
            129.. => left.push(meter("CPU")),
            n => {
                let columns = match n {
                    5..=8 => "",
                    9..=16 => "2",
                    17..=32 => "4",
                    _ => "8",
                };
                left.push(meter(&format!("LeftCPUs{columns}")));
                right.push(meter(&format!("RightCPUs{columns}")));
            }
        }
        left.extend(["Memory", "Swap"].map(meter));
        right.extend(["Tasks", "LoadAverage", "Uptime"].map(meter));
        Self {
            values: KEYS.iter().map(|k| k.1).collect(),
            layout: TWO,
            header: vec![left, right],
            screens: screens(Screen::main(native), native),
            active: 0,
            unknown: Vec::new(),
            path: None,
            usual: false,
            was: Err(io::ErrorKind::NotFound.into()),
            native,
            changed: false,
        }
    }
    pub fn get(&self, option: Opt) -> i32 {
        self.values[option as usize]
    }
    pub fn on(&self, option: Opt) -> bool {
        self.get(option) != 0
    }
    pub fn set(&mut self, option: Opt, value: i32) {
        self.changed |= self.values[option as usize] != value;
        self.values[option as usize] = value;
    }
    pub fn toggle(&mut self, option: Opt) {
        self.set(option, i32::from(!self.on(option)));
    }
    pub fn screen(&self) -> &Screen {
        &self.screens[self.active]
    }
    pub fn screen_mut(&mut self) -> &mut Screen {
        self.changed = true;
        &mut self.screens[self.active]
    }
    /// Take another number of columns in the header. The meters of a column that goes are
    /// added to the last one that stays, the lowest first, as Debian's does.
    pub fn set_layout(&mut self, layout: usize) {
        let columns = LAYOUTS[layout].1.len();
        while self.header.len() > columns {
            let last = self.header.pop().unwrap_or_default();
            if let Some(kept) = self.header.last_mut() {
                kept.extend(last.into_iter().rev());
            }
        }
        self.header.resize(columns, Vec::new());
        self.layout = layout;
        self.changed = true;
    }

    /// Read the file of the user, or that of the system.
    pub fn load(&mut self) {
        let variable = |name| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        // After sudo, HOME can still be that of the user. What root wrote there would be shut to
        // the user, who could also have led it to any other place.
        let (real, effective) = bu_sys::user_ids();
        let root = effective == 0;
        let folder =
            |name| variable(name).filter(|p| p.is_absolute() && (!root || follow(p, true).is_ok()));
        let home = folder("HOME").or_else(|| {
            let user = bu_sys::accounts::user_by_id(if root { 0 } else { real })?;
            Some(PathBuf::from(OsString::from_vec(user.home)))
        });
        let named = variable("HTOPRC");
        self.usual = named.is_none();
        let own = named.or_else(|| {
            // The XDG Base Directory Specification: a relative path is invalid.
            let config = folder("XDG_CONFIG_HOME").or_else(|| Some(home.as_ref()?.join(".config")));
            Some(config?.join("htop/htoprc"))
        });
        // An older place, which is read but not written.
        let old = home.map(|h| h.join(".htoprc"));
        let system = PathBuf::from("/etc/htoprc");
        // A file that cannot be read is not one that is not there: it is never written over.
        let (mut found, mut unread) = (None, false);
        if let Some(path) = &own {
            self.was = fs::read(path);
            unread = !matches!(&self.was, Err(e) if e.kind() == io::ErrorKind::NotFound);
            found = self.was.as_ref().ok().cloned();
        }
        for path in old.iter().chain([&system]) {
            if found.is_some() {
                break;
            }
            match fs::read(path) {
                Ok(text) => found = Some(text),
                Err(e) => unread |= e.kind() != io::ErrorKind::NotFound,
            }
        }
        self.changed = found.is_none() && !unread;
        let mut newer = false;
        if let Some(text) = found {
            newer = !self.parse(&String::from_utf8_lossy(&text));
        }
        // A file that a newer htop wrote stays as it is.
        self.path = own.filter(|_| !newer);
    }

    /// Take the settings over. False when the file is for a newer htop: what comes after its
    /// version may mean something else by now.
    fn parse(&mut self, text: &str) -> bool {
        // The old names, which have no version, are of the first screen.
        let mut version = 0;
        let mut newer = false;
        let tabs = std::mem::take(&mut self.values[Opt::ScreenTabs as usize]);
        let mut main = Screen::main(self.native);
        let mut listed: Vec<Screen> = Vec::new();
        let mut names: Vec<Option<Vec<&str>>> = Vec::new();
        let mut modes: Vec<Option<Vec<&str>>> = Vec::new();
        let mut layout = None;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                if !line.is_empty() && !HEAD.contains(line) {
                    self.unknown.push(line.into());
                }
                continue;
            };
            let value = value.trim();
            let words = || Some(value.split_whitespace().collect::<Vec<_>>());
            let keep = |list: &mut Vec<Option<Vec<_>>>, column: usize| {
                if column < 4 {
                    list.resize(list.len().max(column + 1), None);
                    list[column] = words();
                }
            };
            if let Some(name) = key.strip_prefix("screen:") {
                let columns: Vec<u16> =
                    value.split_whitespace().filter_map(fields::named).collect();
                let screen = Screen::new(name, &columns, fields::PID);
                if !value.is_empty() {
                    listed.push(screen);
                }
                continue;
            }
            if let (Some(own), Some(screen)) = (key.strip_prefix('.'), listed.last_mut()) {
                if !screen.set(own, value) {
                    screen.unknown.push(line.into());
                }
                continue;
            }
            if let Some(n) = KEYS.iter().position(|k| k.0 == key) {
                self.values[n] = number(value);
                continue;
            }
            match key {
                "htop_version" => (),
                "config_reader_min_version" => {
                    version = number(value);
                    if version > VERSION {
                        newer = true;
                        break;
                    }
                }
                "fields" if version >= VERSION => (),
                "fields" => {
                    let known = value
                        .split_whitespace()
                        .filter_map(|w| fields::numbered(number(w)));
                    main.columns = known.collect();
                    if main.columns.is_empty() {
                        main.columns = Screen::main(self.native).columns;
                    }
                }
                "header_layout" => {
                    layout = LAYOUTS
                        .iter()
                        .position(|l| l.0 == value)
                        .or_else(|| value.parse().ok().filter(|&n: &usize| n < LAYOUTS.len()));
                }
                "left_meters" => keep(&mut names, 0),
                "right_meters" => keep(&mut names, 1),
                "left_meter_modes" => keep(&mut modes, 0),
                "right_meter_modes" => keep(&mut modes, 1),
                _ if version < VERSION && main.set(key, value) => (),
                _ if Screen::new("", &[], fields::PID).set(key, value) => (),
                _ => {
                    let column = |start| key.strip_prefix(start)?.parse::<usize>().ok();
                    if let Some(n) = column("column_meters_") {
                        keep(&mut names, n);
                    } else if let Some(n) = column("column_meter_modes_") {
                        keep(&mut modes, n);
                    } else {
                        self.unknown.push(line.into());
                    }
                }
            }
        }
        // The file has a mode for each meter, or neither counts.
        let count = |list: &[Option<Vec<&str>>], n: usize| {
            let words = list.get(n).and_then(Option::as_ref);
            words.map_or(0, |w| w.iter().filter(|&&w| w != NONE).count())
        };
        let columns = names.len().max(modes.len());
        let whole = (0..columns).all(|n| count(&names, n) == count(&modes, n));
        if whole && columns > 0 {
            // Meters of a newer htop stay in their place, and show nothing.
            self.header = names
                .iter()
                .enumerate()
                .map(|(n, names)| {
                    let modes = modes.get(n).and_then(Option::as_ref);
                    let mode = |n: usize| modes.and_then(|m| m.get(n)).map_or(0, |m| number(m));
                    let names = names.iter().flatten().filter(|&&n| n != NONE).enumerate();
                    names
                        .map(|(n, name)| Meter {
                            name: name.to_string(),
                            mode: match mode(n) {
                                m @ 1..=4 => m as u8,
                                _ => meters::default_mode(name),
                            },
                        })
                        .collect()
                })
                .collect();
        }
        let layout = layout.unwrap_or(TWO);
        self.set_layout(layout);
        self.screens = match listed.is_empty() {
            true => screens(main, self.native),
            false => listed,
        };
        let schemes = crate::theme::SCHEMES.len() as i32;
        let scheme = &mut self.values[Opt::ColorScheme as usize];
        if !(0..schemes).contains(scheme) {
            *scheme = 0;
        }
        for (option, least, most) in [(Opt::Delay, 1, 255), (Opt::HighlightDelay, 1, 86400)] {
            let value = &mut self.values[option as usize];
            *value = (*value).clamp(least, most);
        }
        if newer {
            self.values[Opt::ScreenTabs as usize] = tabs;
        }
        self.changed = false;
        !newer
    }

    fn text(&self) -> String {
        let mut out = format!("{HEAD}\nhtop_version=3.4.1\nconfig_reader_min_version={VERSION}\n");
        let first = &self.screens[0];
        let ids: Vec<String> = first.columns.iter().map(u16::to_string).collect();
        put(&mut out, "fields", ids.join(" "));
        for ((key, _), value) in KEYS.iter().zip(&self.values) {
            put(&mut out, key, value);
        }
        put(&mut out, "header_layout", LAYOUTS[self.layout].0);
        for (n, column) in self.header.iter().enumerate() {
            let list = |f: fn(&Meter) -> String| match column.is_empty() {
                true => NONE.to_string(),
                false => column.iter().map(f).collect::<Vec<_>>().join(" "),
            };
            put(
                &mut out,
                &format!("column_meters_{n}"),
                list(|m| m.name.clone()),
            );
            put(
                &mut out,
                &format!("column_meter_modes_{n}"),
                list(|m| m.mode.to_string()),
            );
        }
        put(&mut out, "tree_view", u8::from(first.tree));
        put(&mut out, "sort_key", first.sort);
        put(&mut out, "tree_sort_key", first.tree_sort);
        put(&mut out, "sort_direction", direction(first.largest_first));
        put(
            &mut out,
            "tree_sort_direction",
            direction(first.tree_largest_first),
        );
        put(
            &mut out,
            "tree_view_always_by_pid",
            u8::from(first.tree_by_pid),
        );
        put(
            &mut out,
            "all_branches_collapsed",
            u8::from(first.collapsed),
        );
        for s in &self.screens {
            let names: Vec<&str> = s.columns.iter().map(|&c| fields::get(c).name).collect();
            put(&mut out, &format!("screen:{}", s.name), names.join(" "));
            put(&mut out, ".sort_key", fields::get(s.sort).name);
            put(&mut out, ".tree_sort_key", fields::get(s.tree_sort).name);
            put(
                &mut out,
                ".tree_view_always_by_pid",
                u8::from(s.tree_by_pid),
            );
            put(&mut out, ".tree_view", u8::from(s.tree));
            put(&mut out, ".sort_direction", direction(s.largest_first));
            put(
                &mut out,
                ".tree_sort_direction",
                direction(s.tree_largest_first),
            );
            put(&mut out, ".all_branches_collapsed", u8::from(s.collapsed));
            for line in &s.unknown {
                out += &format!("{line}\n");
            }
        }
        for line in &self.unknown {
            out += &format!("{line}\n");
        }
        out
    }

    /// Write the file over the one that was read, or make it where there was none. Whatever else
    /// is in its place by now stays. A full disk or a crash leaves the old one.
    pub fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        // The file that a link leads to is the one to replace, also if there is none yet.
        let real = follow(path, bu_sys::user_ids().1 == 0)?;
        let folder = real.parent().ok_or(io::ErrorKind::NotFound)?;
        let (new, mode) = match &self.was {
            Ok(text) => {
                let old = fs::metadata(&real)?;
                // A device such as /dev/null stays.
                if !old.is_file() {
                    return Err(io::Error::other("Not a regular file"));
                }
                if fs::read(&real)? != *text {
                    let changed = "It has changed since it was read, so it stays as it is";
                    return Err(io::Error::other(changed));
                }
                let new = folder.join(format!(".htoprc.{}", std::process::id()));
                (new, old.permissions().mode() & 0o777)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // The folder of the usual place is made, and that of HTOPRC is the user's own to
                // make.
                if self.usual {
                    fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(folder)?;
                }
                (real.clone(), 0o600)
            }
            Err(_) => {
                let unread = "It could not be read, so it stays as it is";
                return Err(io::Error::other(unread));
            }
        };
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        let done = file
            .write_all(self.text().as_bytes())
            .and_then(|_| file.set_permissions(fs::Permissions::from_mode(mode)))
            .and_then(|_| file.sync_all())
            .and_then(|_| match new == real {
                true => Ok(()),
                false => fs::rename(&new, &real),
            });
        if done.is_err() {
            let _ = fs::remove_file(&new);
        }
        done
    }
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

/// Whether only root can change a file or a folder.
pub fn is_roots(file: &fs::Metadata) -> bool {
    let group = file.mode() & 0o020 != 0 && file.gid() != 0;
    file.uid() == 0 && file.mode() & 0o002 == 0 && !group
}

/// The path of a file, which does not have to be there, without links. Where root asks, each part
/// of the way has to be root's own, and closed to others: whoever can change a link or a folder
/// there could lead what root writes to any other file.
pub fn follow(path: &Path, root: bool) -> io::Result<PathBuf> {
    let parts = |path: &Path| -> Vec<OsString> {
        let parts = path.components().map(|c| c.as_os_str().to_owned());
        parts.rev().collect()
    };
    let mut left = parts(&std::path::absolute(path)?);
    let mut real = PathBuf::new();
    let mut links = 0;
    let mut missing = false;
    while let Some(part) = left.pop() {
        if part == ".." {
            // For the kernel, no way leads through a folder that is not there.
            if missing {
                return Err(io::ErrorKind::NotFound.into());
            }
            real.pop();
            continue;
        }
        real.push(part);
        let found = match fs::symlink_metadata(&real) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                missing = true;
                continue;
            }
            found => found?,
        };
        let link = found.is_symlink();
        // In a folder such as /tmp, only the owner of a file can take it away: inode(7), S_ISVTX.
        let open = !link && !is_roots(&found) && found.mode() & 0o1000 == 0;
        if root && (found.uid() != 0 || open) {
            let other = "A part of the way to it belongs to another user";
            return Err(io::Error::other(other));
        }
        if link {
            links += 1;
            // As many as Linux follows, path_resolution(7).
            if links > 40 {
                return Err(io::Error::other("Too many levels of symbolic links"));
            }
            left.extend(parts(&fs::read_link(&real)?));
            real.pop();
        }
    }
    Ok(real)
}
/// The form of the file, and what stands for a column of the header without meters.
const VERSION: i32 = 3;
const NONE: &str = "!";
const HEAD: &str = "\
# Beware! This file is rewritten by htop when settings are changed in the interface.
# The parser is also very primitive, and not human-friendly.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_followed_also_to_what_is_not_there() {
        use std::os::unix::fs::symlink;
        let base = std::env::temp_dir().join(format!("htop-links-{}", std::process::id()));
        fs::create_dir_all(base.join("real")).unwrap();
        symlink("real", base.join("folder")).unwrap();
        symlink("../real/file", base.join("real/link")).unwrap();
        symlink("round", base.join("round")).unwrap();
        let whole = fs::canonicalize(&base).unwrap();
        let found = follow(&base.join("folder/link"), false);
        let round = follow(&base.join("round"), false);
        fs::remove_dir_all(&base).unwrap();
        assert_eq!(found.unwrap(), whole.join("real/file"));
        assert!(round.is_err());
    }

    #[test]
    fn only_the_file_that_was_read_is_written_over() {
        let base = std::env::temp_dir().join(format!("htop-save-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let base = fs::canonicalize(&base).unwrap();
        let file = base.join("htoprc");
        let mut settings = Settings::new(4, false);
        // Nothing is on a way through a folder that is missing, and nothing is written there.
        settings.path = Some(base.join("missing/../htoprc"));
        settings.was = fs::read(settings.path.as_ref().unwrap());
        fs::write(&file, "mine\n").unwrap();
        let through = settings.save().is_err();
        // One that came since then stays, and so does one that another program has changed.
        settings.path = Some(file.clone());
        let new = settings.save().is_err();
        settings.was = Ok(b"older\n".into());
        let changed = settings.save().is_err();
        let kept = fs::read(&file).unwrap();
        settings.was = Ok(kept.clone());
        let same = settings.save();
        let written = fs::read_to_string(&file).unwrap();
        fs::remove_file(&file).unwrap();
        settings.was = Err(io::ErrorKind::NotFound.into());
        let made = settings.save();
        let left: Vec<_> = fs::read_dir(&base).unwrap().flatten().collect();
        let left: Vec<_> = left.iter().map(|f| f.file_name()).collect();
        fs::remove_dir_all(&base).unwrap();
        assert!(through && new && changed);
        assert_eq!(kept, b"mine\n");
        assert!(same.is_ok() && made.is_ok(), "{same:?} {made:?}");
        assert_eq!(written, settings.text());
        assert_eq!(left, ["htoprc"]);
    }

    #[test]
    fn a_line_that_nobody_knows_stays() {
        let mut settings = Settings::new(4, false);
        let file = settings.text();
        let file = file.replace("tree_view=0\n", "tree_view=0\n.new_order=2\n") + "new_option=3\n";
        assert!(settings.parse(&file));
        let written = settings.text();
        assert!(
            written.contains("\n.new_order=2\n") && written.ends_with("new_option=3\n"),
            "{written}"
        );
    }
}
