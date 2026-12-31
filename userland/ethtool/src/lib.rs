//! ethtool: how a network port runs, shown and set.
#![forbid(unsafe_code)]
mod cmis;
mod device;
mod eeprom;
mod events;
mod features;
mod igb;
mod json;
mod kernel;
mod module;
mod old;
mod params;
mod qsfp;
mod queues;
mod registers;
mod rss;
mod rules;
mod sets;
mod settings;
mod sfp;
mod stats;
mod status;
mod words;

use bu_netcfg::{entry, refuse, Args, Net, Result};
use kernel::{cmd, Tool};
use std::ffi::OsString;
use std::io::Write;
use words::{number_to, usage, Words};

const HELP: &str = include_str!("help.txt");

pub fn main(args: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    entry("ethtool", env!("CARGO_PKG_VERSION"), HELP, args, run)
}

/// What `*` in place of a port does.
#[derive(Clone, Copy, PartialEq)]
enum Every {
    /// Every port is asked about.
    Yes,
    /// The option is for one port.
    No,
    /// The option uses the older calls alone.
    Older,
}
struct Choice {
    names: &'static [&'static str],
    /// The request that it makes, for the ones that no older call can answer.
    only: Option<u8>,
    json: bool,
    phy: bool,
    every: Every,
    run: fn(&mut Tool, Words) -> Result<()>,
}
const fn show(names: &'static [&'static str], run: fn(&mut Tool, Words) -> Result<()>) -> Choice {
    Choice {
        names,
        only: None,
        json: false,
        phy: false,
        every: Every::Yes,
        run,
    }
}
impl Choice {
    const fn json(self) -> Self {
        Self { json: true, ..self }
    }
    const fn phy(self) -> Self {
        Self { phy: true, ..self }
    }
    const fn one(self) -> Self {
        Self {
            every: Every::No,
            ..self
        }
    }
    const fn older(self) -> Self {
        Self {
            every: Every::Older,
            ..self
        }
    }
    const fn only(self, cmd: u8) -> Self {
        Self {
            only: Some(cmd),
            ..self
        }
    }
}
const OPTIONS: &[Choice] = &[
    show(&["-s", "--change"], settings::change).one(),
    show(&["-a", "--show-pause"], params::show).json(),
    show(&["-A", "--pause"], params::change).one(),
    show(&["-c", "--show-coalesce"], params::show).json(),
    show(&["-C", "--coalesce"], params::change).one(),
    show(&["-g", "--show-ring"], params::show).json(),
    show(&["-G", "--set-ring"], params::change).one(),
    show(&["-l", "--show-channels"], params::show),
    show(&["-L", "--set-channels"], params::change).one(),
    show(&["-k", "--show-features", "--show-offload"], features::show).json(),
    show(&["-K", "--features", "--offload"], features::change).one(),
    show(&["-i", "--driver"], |t, _| device::driver(t)).older(),
    show(&["-P", "--show-permaddr"], |t, _| device::permanent(t)).one(),
    show(&["-r", "--negotiate"], device::restart).older(),
    show(&["-p", "--identify"], device::identify).older(),
    show(&["-t", "--test"], device::test).older(),
    show(&["-S", "--statistics"], |t, w| stats::counters(t, w, false)).json(),
    show(&["-d", "--register-dump"], registers::show).older(),
    show(&["-e", "--eeprom-dump"], eeprom::show).older(),
    show(&["-E", "--change-eeprom"], eeprom::change).older(),
    show(&["-m", "--dump-module-eeprom", "--module-info"], module::show).json().one(),
    show(&["-x", "--show-rxfh-indir", "--show-rxfh"], rss::show).json().one(),
    show(&["-X", "--set-rxfh-indir", "--rxfh"], rss::change).older(),
    show(&["-n", "-u", "--show-nfc", "--show-ntuple"], rules::show).older(),
    show(&["-N", "-U", "--config-nfc", "--config-ntuple"], rules::change).older(),
    show(&["--phy-statistics"], |t, w| stats::counters(t, w, true)).older(),
    show(&["-T", "--show-time-stamping"], stats::stamps),
    show(&["--get-hwtimestamp-cfg"], |t, w| stats::stamping(t, w, false)).only(cmd::TSCONFIG),
    show(&["--set-hwtimestamp-cfg"], |t, w| stats::stamping(t, w, true))
        .one()
        .only(cmd::TSCONFIG_SET),
    show(&["-Q", "--per-queue"], queues::show).older(),
    show(&["-w", "--get-dump"], device::dump).older(),
    show(&["-W", "--set-dump"], device::set_dump).older(),
    show(&["-f", "--flash"], device::flash).older(),
    show(&["--reset"], device::reset).older(),
    show(&["--get-tunable"], device::tunables).older(),
    show(&["--set-tunable"], device::set_tunables).older(),
    show(&["--get-phy-tunable"], device::phy_tunable).older(),
    show(&["--set-phy-tunable"], device::set_phy_tunable).older(),
    show(&["--show-priv-flags"], params::show),
    show(&["--set-priv-flags"], params::change_flags).one(),
    show(&["--show-eee"], params::show).json(),
    show(&["--set-eee"], params::change_efficiency).one(),
    show(&["--show-fec"], params::show).json(),
    show(&["--set-fec"], params::change_correction).one(),
    show(&["--cable-test"], events::cable_test)
        .json()
        .phy()
        .one()
        .only(cmd::CABLE_TEST),
    show(&["--cable-test-tdr"], events::cable_pulses)
        .json()
        .phy()
        .one()
        .only(cmd::CABLE_TDR),
    show(&["--show-tunnels"], status::tunnels).only(cmd::TUNNELS),
    show(&["--show-module"], status::module).json().only(cmd::MODULE),
    show(&["--set-module"], status::set_module).one().only(cmd::MODULE_SET),
    show(&["--flash-module-firmware"], events::flash_module)
        .one()
        .only(cmd::FLASH),
    show(&["--get-plca-cfg"], status::shared_line).phy().only(cmd::PLCA),
    show(&["--set-plca-cfg"], status::set_shared_line)
        .phy()
        .one()
        .only(cmd::PLCA_SET),
    show(&["--get-plca-status"], status::shared_line_status)
        .phy()
        .only(cmd::PLCA_STATUS),
    show(&["--show-mm"], status::merge).json().only(cmd::MM),
    show(&["--set-mm"], status::set_merge).one().only(cmd::MM_SET),
    show(&["--show-pse"], status::power).json().phy().only(cmd::PSE),
    show(&["--set-pse"], status::set_power).phy().one().only(cmd::PSE_SET),
    show(&["--show-phys"], status::phys).only(cmd::PHYS),
];

fn run(net: &mut Net, mut args: Args, out: &mut dyn Write) -> Result<()> {
    let mut tool = Tool::new(net, out);
    // Flags stand before the option.
    while let Some((first, rest)) = args.split_first() {
        match *first {
            b"--debug" => {
                let mask = rest.first().and_then(|n| number_to(n, u32::MAX));
                tool.debug = mask.ok_or_else(|| usage(""))?;
                args = &rest[1..];
                continue;
            }
            b"--phy" => {
                let n = rest.first().and_then(|n| number_to(n, u32::MAX));
                tool.phy = Some(n.ok_or_else(|| usage("invalid phy index"))?);
                args = &rest[1..];
                continue;
            }
            b"--disable-netlink" => tool.disable_netlink(),
            b"-j" | b"--json" => tool.json = true,
            b"-I" | b"--include-statistics" => tool.stats = true,
            _ => break,
        }
        args = rest;
    }
    let Some((first, rest)) = args.split_first() else {
        return Err(usage(""));
    };
    let name = String::from_utf8_lossy(first);
    const NO_JSON: &str = "JSON output not available for this subcommand";
    match &*name {
        "-h" | "--help" | "--version" if tool.json => return Err(usage(NO_JSON)),
        "-h" | "--help" => return write!(tool.out, "{HELP}"),
        "--version" => {
            return writeln!(tool.out, "ethtool (Wonderland) {}", env!("CARGO_PKG_VERSION"))
        }
        "--monitor" => return events::monitor(&mut tool, rest),
        _ => (),
    }
    let settings = show(&[], |tool, _| settings::show(tool)).json();
    let (choice, dev, rest) = if name.starts_with('-') {
        let choice = OPTIONS.iter().find(|c| c.names.contains(&&*name));
        let choice = choice.ok_or_else(|| usage(""))?;
        let (dev, rest) = rest.split_first().ok_or_else(|| usage(""))?;
        (choice, *dev, rest)
    } else {
        (&settings, *first, rest)
    };
    if tool.json && !choice.json {
        return Err(usage(NO_JSON));
    }
    if tool.phy.is_some() && !choice.phy {
        return Err(usage("Unexpected --phy parameter"));
    }
    if dev.is_empty() || dev.len() > 127 {
        return Err(usage(""));
    }
    tool.option = name.into();
    tool.all = dev == b"*";
    if tool.all {
        if tool.number()?.is_none() {
            return Err(refuse(
                "netlink interface initialization failed, wildcard dump not supported\n",
                1,
            ));
        }
        let why = match choice.every {
            Every::Yes => "",
            Every::No => "subcommand does not support wildcard dump\n",
            Every::Older => "ethtool netlink support for subcommand missing, wildcard dump not supported\n",
        };
        if !why.is_empty() {
            return Err(refuse(why, 1));
        }
    } else {
        tool.dev = dev.into()
    }
    if let Some(cmd) = choice.only {
        tool.need(cmd)?
    }
    let done = (choice.run)(&mut tool, rest);
    // What was answered is printed although the rest failed.
    tool.close()?;
    done
}
