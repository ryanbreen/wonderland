//! The bus of this machine or of another one, and what asks a person for a password.
use crate::{place, told, Bus, Place, Result, Value};
use std::{
    io::{self, IsTerminal, Read},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
};

/// A bus, and the programs that belong to the talk over it. They end with this.
pub struct Link {
    pub bus: Bus,
    agent: Option<Child>,
    /// ssh to another machine.
    far: Option<Child>,
}

/// Whether systemd started this system.
pub fn booted() -> bool {
    Path::new("/run/systemd/system").is_dir()
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Link {
    fn drop(&mut self) {
        // The agent has to put the terminal back, so it gets a signal that it can catch.
        if let Some(agent) = &mut self.agent {
            let _ = bu_sys::signal::kill(agent.id() as i32, 15);
            let _ = agent.wait();
        }
        if let Some(far) = &mut self.far {
            end(far);
        }
    }
}

impl Link {
    pub fn near(bus: Bus) -> Self {
        Self {
            bus,
            agent: None,
            far: None,
        }
    }

    /// The bus of the system at a place, or the lines that say why there is none.
    pub fn system(place: &Place) -> std::result::Result<Self, String> {
        let (way, link) = match place {
            Place::Host(host) => ("remote", Self::far(host, false)),
            Place::Machine(name) => ("machine", place::inside(name, false).map(Self::near)),
            Place::Capsule(name) => ("capsule", place::capsule(name).map(Self::near)),
            Place::Here if !booted() => return Err(
                "System has not been booted with systemd as init system (PID 1). Can't operate.\n\
                 Failed to connect to system scope bus via local transport: Host is down"
                    .into(),
            ),
            Place::Here => ("local", Bus::system().map(Self::near)),
        };
        link.map_err(|e| format!("Failed to connect to system scope bus via {way} transport: {e}"))
    }

    /// The bus of the system on another machine, or that of the user there, over ssh(1).
    pub fn far(host: &str, user: bool) -> Result<Self> {
        let wrong = || io::Error::other("Invalid argument");
        let (host, container) = match host.split_once('/') {
            Some((host, container)) => (host, Some(container)),
            None => (host, None),
        };
        if container.is_some_and(|name| user || !place::valid(name))
            || host.is_empty()
            || host.starts_with('-')
        {
            return Err(wrong().into());
        }
        // USER@[ADDRESS]:PORT, where the brackets are needed only for a port or for colons.
        let (name, port) = match host.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) && !port.is_empty() => {
                (name, Some(port))
            }
            _ => (host, None),
        };
        let name = name.replace(['[', ']'], "");
        let (near, input) = UnixStream::pair()?;
        let output = input.try_clone()?;
        let mut ssh = Command::new(told("SYSTEMD_SSH").unwrap_or("ssh".into()));
        ssh.arg("-xT");
        if let Some(port) = port {
            ssh.args(["-p", port]);
        }
        ssh.args(["--", &name, "systemd-stdio-bridge"]);
        if let Some(container) = container {
            ssh.arg(format!("--machine={container}"));
        }
        if user {
            // With --user alone the bridge still goes to the bus of the system. The shell there
            // puts in where the user's own one is.
            ssh.arg("-punix:path=$XDG_RUNTIME_DIR/bus");
        }
        ssh.stdin(Stdio::from(OwnedFd::from(input)));
        ssh.stdout(Stdio::from(OwnedFd::from(output)));
        let mut far = ssh.spawn()?;
        // The command holds the other end, and with it this one would never see that ssh is gone.
        drop(ssh);
        match Bus::over(near) {
            Ok(bus) => {
                let mut link = Self::near(bus);
                link.far = Some(far);
                Ok(link)
            }
            Err(e) => {
                end(&mut far);
                Err(e)
            }
        }
    }

    /// Lets the other side ask a person who may do this, as polkit(8) has it. A user on a terminal
    /// gets an agent, which asks for the password there.
    pub fn ask(&mut self, agent: bool) {
        self.bus.interactive = true;
        let near = agent && self.far.is_none() && bu_sys::user_ids().1 != 0;
        let terminal = io::stdin().is_terminal() && io::stdout().is_terminal();
        if self.agent.is_some() || !near || !terminal {
            return;
        }
        let agent = Command::new("/usr/bin/pkttyagent")
            .args(["--notify-fd", "1", "--fallback", "--process"])
            .arg(std::process::id().to_string())
            .stdout(Stdio::piped())
            .spawn();
        if let Ok(mut agent) = agent {
            // It closes the pipe when it is ready to ask, or when it cannot.
            if let Some(mut pipe) = agent.stdout.take() {
                let _ = pipe.read(&mut [0]);
            }
            self.agent = Some(agent);
        }
    }
}

/// The properties of one object.
#[derive(Debug, Default)]
pub struct Properties(pub Vec<(String, Value)>);

impl Properties {
    pub fn get(&self, name: &str) -> Option<&Value> {
        let mut own = self.0.iter().filter(|(known, _)| known == name);
        own.next().map(|(_, value)| value)
    }
    pub fn text(&self, name: &str) -> &str {
        self.get(name).and_then(Value::text).unwrap_or_default()
    }
    /// A number, if it is set. The largest one stands for none.
    pub fn number(&self, name: &str) -> Option<u64> {
        let number = self.get(name).and_then(Value::number);
        number.filter(|&n| n != u64::MAX)
    }
    /// A time, if it is one.
    pub fn time(&self, name: &str) -> Option<u64> {
        self.number(name).filter(|&time| time > 0)
    }
    pub fn words(&self, name: &str) -> Vec<&str> {
        self.get(name).map(Value::words).unwrap_or_default()
    }
    pub fn items(&self, name: &str) -> &[Value] {
        self.get(name).map(Value::items).unwrap_or_default()
    }
    pub fn is(&self, name: &str) -> bool {
        self.get(name).and_then(Value::truth).unwrap_or(false)
    }
}

#[test]
fn no_host_is_an_option_of_ssh() {
    for host in [
        "",
        "-oProxyCommand=x",
        "/box",
        "web/",
        "a@web:22/-x",
        "web/a;b",
    ] {
        let e = Link::far(host, false).err().map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Invalid argument"), "{host}");
    }
}
