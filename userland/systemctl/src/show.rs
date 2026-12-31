//! Properties for scripts, by the names that systemd has for them. What init does not know is left
//! out.
use crate::{named, overall, Named, Options};
use bu_service::{Exit, Service, System};
use std::io;

type Properties = Vec<(&'static str, String)>;

/// Print them, and only those that are asked for if any are.
fn print(out: &mut String, options: &Options, properties: &Properties) {
    for (name, value) in properties {
        let asked = options
            .properties
            .iter()
            .any(|p| p.eq_ignore_ascii_case(name));
        if options.properties.is_empty() && value.is_empty() && !options.all {
            continue;
        }
        if options.properties.is_empty() || asked {
            let name = if options.value { "" } else { name };
            let equals = if options.value { "" } else { "=" };
            *out += &format!("{name}{equals}{}\n", crate::safe(value));
        }
    }
}

pub fn show(options: &Options, system: &System, names: &[&str]) -> io::Result<u8> {
    let mut out = String::new();
    if names.is_empty() {
        let loaded = system.services.iter().filter(|s| s.run.is_some()).count();
        let (state, failed) = overall(system);
        let manager = vec![
            ("NNames", loaded.to_string()),
            ("NFailedUnits", failed.to_string()),
            ("UnitPath", bu_service::TABLE.into()),
            ("SystemState", state.into()),
        ];
        print(&mut out, options, &manager);
    }
    for (index, name) in named(system, names).iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let properties = match name {
            Named::Found(service) => of(options, system, service),
            Named::Missing(unit) => vec![
                ("Id", unit.clone()),
                ("Names", unit.clone()),
                ("Description", unit.clone()),
                ("LoadState", "not-found".into()),
                ("ActiveState", "inactive".into()),
                ("SubState", "dead".into()),
            ],
        };
        print(&mut out, options, &properties);
    }
    use io::Write;
    let mut stdout = bu_sys::stdout();
    stdout.write_all(out.as_bytes())?;
    stdout.flush()?;
    Ok(0)
}

/// What the table and svc(8) say of a service on this system, beside what init says of it as a unit.
pub fn table(system: &System, name: &str) -> Properties {
    let service = system.find(name);
    service.map_or_else(Vec::new, |service| of(&Options::default(), system, service))
}

fn of(options: &Options, system: &System, service: &Service) -> Properties {
    let yes = |yes: bool| if yes { "yes" } else { "no" }.to_owned();
    let active = service.active();
    let run = service.run.clone().unwrap_or_default();
    let clock = crate::status::Clock::new(options);
    let time = |at: Option<u64>| {
        at.and_then(|at| clock.wall(at))
            .map_or(String::new(), |at| options.stamp(at))
    };
    let ended = run.ended.filter(|_| run.pid == 0);
    let (code, status) = match run.exit.filter(|_| run.pid == 0 && run.starts > 0) {
        // As waitid(2) has them: CLD_EXITED, and CLD_KILLED.
        Some(Exit::Code(code)) => (1, code),
        Some(Exit::Signal(signal)) => (2, signal),
        _ => (0, 0),
    };
    let since = |word: &str| time(Some(run.since).filter(|&at| at > 0 && active.active == word));
    let mut names = vec![service.unit()];
    names.extend(
        service
            .aliases(system)
            .iter()
            .map(|name| format!("{name}.service")),
    );
    let mut found = vec![
        ("Type", "simple".into()),
        ("Restart", run.restart.clone()),
        ("MainPID", run.pid.to_string()),
        ("Result", service.result().into()),
        ("ExecMainStartTimestamp", time(run.started)),
        ("ExecMainExitTimestamp", time(ended)),
        ("ExecMainPID", run.main.unwrap_or(run.pid).to_string()),
        ("ExecMainCode", code.to_string()),
        ("ExecMainStatus", status.to_string()),
    ];
    if let Some(d) = &service.definition {
        let path = d.command.split_whitespace().next().unwrap_or("");
        found[1].1 = d.restart.clone();
        found.insert(
            2,
            (
                "TimeoutStopUSec",
                d.stop_timeout
                    .parse()
                    .map_or(String::new(), |s: u64| bu_service::span(s * 1000)),
            ),
        );
        found.push((
            "ExecStart",
            format!("{{ path={path} ; argv[]={} }}", d.command),
        ));
        found.push(("User", d.user.clone()));
        found.push(("Requires", d.needs.join(" ")));
        found.push(("FragmentPath", d.file.clone()));
        found.push(("UnitFileState", service.enablement().into()));
        found.push(("UnitFilePreset", "enabled".into()));
    }
    let command = service.command();
    let description = if command.is_empty() {
        service.unit()
    } else {
        command.into()
    };
    found.extend([
        ("Id", service.unit()),
        ("Names", names.join(" ")),
        ("Description", description),
        (
            "LoadState",
            if service.definition.is_some() {
                "loaded"
            } else {
                "not-found"
            }
            .into(),
        ),
        ("ActiveState", active.active.into()),
        ("SubState", active.sub.into()),
        (
            "StateChangeTimestamp",
            time(Some(run.since).filter(|&at| at > 0)),
        ),
        ("ActiveEnterTimestamp", since("active")),
        (
            "InactiveEnterTimestamp",
            if active.active == "failed" {
                since("failed")
            } else {
                since("inactive")
            },
        ),
    ]);
    if service.run.is_some() {
        found.push(("CanStart", yes(true)));
        found.push(("CanStop", yes(true)));
        found.extend(run.reload.map(|reload| ("CanReload", yes(reload))));
    }
    found
}
