//! ip vrf: ip-vrf(8). A VRF is a link with a routing table, for the devices
//! that it is the master of. A process belongs to one by its control group.
use crate::args::*;
use crate::link::{Filter, Link};
use crate::{link, Ip};
use bu_netcfg::{lines, refuse, Result};

const HELP: &str = "Usage: ip vrf [show [NAME]]
       ip vrf identify [PID]
";
/// The attribute of a VRF link that holds its table.
const TABLE: u16 = 1;

impl Ip<'_> {
    pub fn vrfs(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("show") || is("list") || matches!(command, b"lst" | b"ls") {
            let name = words.next();
            if words.next().is_some() {
                return Err(refuse(HELP, 255));
            }
            self.vrf_show(name)
        } else if is("identify") {
            let process = words.next();
            if words.next().is_some() {
                return Err(refuse(HELP, 255));
            }
            self.vrf_identify(process)
        } else if is("exec") || is("pids") {
            Err(say(&[b"ip: vrf \"", command, b"\" is not supported"], 1))
        } else if is("help") {
            Err(refuse(HELP, 255))
        } else {
            Err(unknown(command, "vrf"))
        }
    }

    fn vrf_show(&mut self, name: Option<&[u8]>) -> Result<()> {
        if let Some(name) = name {
            let invalid = || say(&[b"Invalid VRF"], 255);
            let found = self.find(name)?.ok_or_else(invalid)?;
            let table = table(&Link::parse(&found)?)?.ok_or_else(invalid)?;
            let mut row = self.out.row();
            row.text(&link::pad(name, 17));
            row.text(format!("{table:>5}"));
            row.put("name", name);
            row.put("table", table);
            self.out.emit(self.w, row)?;
            return self.out.close(self.w);
        }
        let filter = Filter {
            kind: Some(b"vrf".into()),
            ..Filter::default()
        };
        let links = self.links_matching(&filter)?;
        if !self.opt.json {
            writeln!(self.w, "Name              Table\n-----------------------")?;
            if links.is_empty() {
                writeln!(self.w, "No VRF has been configured")?
            }
        }
        for m in links {
            let l = Link::parse(&m)?;
            let mut row = self.out.row();
            let table = table(&l)?.unwrap_or(0);
            row.text(&link::pad(l.name(), 17));
            row.text(format!("{table:>5}"));
            row.put("name", l.name());
            row.put("table", table);
            self.out.emit(self.w, row)?
        }
        self.out.close(self.w)
    }

    /// Print the VRF of a process, or nothing when it is in none.
    fn vrf_identify(&mut self, process: Option<&[u8]>) -> Result<()> {
        let process = match process {
            None => "self".into(),
            Some(word) => {
                let pid = number(word).filter(|&n| n != 0);
                pid.ok_or_else(|| wrong(word, "Invalid pid\n"))?.to_string()
            }
        };
        let path = self.net.root.join("proc").join(process).join("cgroup");
        let text = std::fs::read(path).map_err(|e| {
            let why = bu_netcfg::kernel::strerror(e.raw_os_error().unwrap_or(0));
            let text: [&[u8]; 2] = [b"Failed to lookup vrf association: ", why.as_bytes()];
            say(&text, 1)
        })?;
        for line in lines(&text) {
            // `ip vrf exec` keeps each VRF's processes in a group vrf/NAME.
            const MARK: &[u8] = b"/vrf/";
            if let Some(at) = line.windows(MARK.len()).position(|w| w == MARK) {
                let name = &line[at + MARK.len()..];
                self.w.write_all(name)?;
                return self.w.write_all(b"\n");
            }
        }
        Ok(())
    }
}
fn table(l: &Link) -> Result<Option<u32>> {
    let info = l.attrs.nest(link::INFO)?;
    if info.text(link::KIND) != Some(b"vrf") {
        return Ok(None);
    }
    Ok(info.nest(link::DATA)?.u32(TABLE))
}
