//! Control groups in few characters: what systemd and the container programs add to every
//! path is left out, or stands as one letter.

/// How a container's scope is named, and its short form.
const SCOPES: [(&str, &str); 2] = [("libpod-", "!pod:"), ("docker-", "!docker:")];

fn scope(part: &str) -> Option<String> {
    let name = part.strip_suffix(".scope")?;
    if let Some(machine) = name.strip_prefix("machine-") {
        return Some(format!("[snc:{machine}]"));
    }
    SCOPES.iter().find_map(|&(start, short)| {
        let id = name.strip_prefix(start)?;
        let whole = id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit());
        Some(format!("{short}{}", if whole { &id[..12] } else { id }))
    })
}

pub fn short(path: &str) -> String {
    let mut out = String::new();
    let mut parts = path.split('/').filter(|p| !p.is_empty()).peekable();
    let mut last = "";
    while let Some(part) = parts.next() {
        let before = std::mem::replace(&mut last, part);
        if let Some(name) = part.strip_suffix(".slice") {
            let user = name
                .strip_prefix("user-")
                .filter(|_| before == "user.slice");
            if before == "system.slice" && name.starts_with("system-") {
                // The templates of a service, whose own name says the same.
                last = before;
                continue;
            }
            match (name, user) {
                (_, Some(user)) => {
                    // The user's letter is there already.
                    out.pop();
                    out += &format!(":{user}]");
                    if parts.peek() == Some(&format!("user@{user}.service").as_str()) {
                        parts.next();
                        if parts.peek().is_none() {
                            out.push('/');
                        }
                    }
                }
                ("system", _) => out += "/[S]",
                ("user", _) => out += "/[U]",
                ("machine", _) => out += "/[M]",
                _ => out += &format!("/[{name}]"),
            }
            continue;
        }
        out.push('/');
        if let Some(name) = part.strip_prefix("lxc.payload.") {
            out += &format!("[lxc:{name}]");
        } else if let Some(name) = part.strip_prefix("lxc.monitor.") {
            out += &format!("[LXC:{name}]");
        } else if let Some(name) = scope(part) {
            if name.starts_with("[snc:") && parts.peek() == Some(&"payload") {
                parts.next();
            }
            out += &name;
        } else if let Some(name) = part.strip_suffix(".scope") {
            out += &format!("!{name}");
        } else {
            out += part.strip_suffix(".service").unwrap_or(part);
        }
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

/// The container that a path is in, or `/`.
pub fn container(path: &str) -> String {
    for part in path.split('/') {
        if let Some(name) = part.strip_prefix("lxc.payload.") {
            return format!("/lxc:{name}");
        }
        if let Some(name) = scope(part) {
            return match name.strip_prefix('[') {
                Some(machine) => format!("/{}", machine.trim_end_matches(']')),
                // Debian's htop keeps the mark of a scope for Docker.
                None if name.starts_with("!docker") => name,
                None => name.replacen('!', "/", 1),
            };
        }
    }
    "/".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    // From Debian's htop.
    #[test]
    fn paths_get_their_short_forms() {
        let id = "0123456789abcdef".repeat(4);
        let app = "/user.slice/user-1000.slice/user@1000.service/app.slice";
        for (path, form, inside) in [
            ("/", "/", "/"),
            ("/init.scope", "/!init", "/"),
            (
                "/system.slice/system-getty.slice/getty@tty1.service",
                "/[S]/getty@tty1",
                "/",
            ),
            ("/system.slice/foo.mount", "/[S]/foo.mount", "/"),
            (app, "/[U:1000]/[app]", "/"),
            (
                "/user.slice/user-1000.slice/user@1000.service",
                "/[U:1000]/",
                "/",
            ),
            ("/user.slice/user-0.slice", "/[U:0]", "/"),
            (
                "/machine.slice/machine-web.scope/payload",
                "/[M]/[snc:web]",
                "/snc:web",
            ),
            (
                "/lxc.payload.web/system.slice/ssh.service",
                "/[lxc:web]/[S]/ssh",
                "/lxc:web",
            ),
            (&format!("/docker/{id}"), &format!("/docker/{id}"), "/"),
            (
                &format!("/system.slice/docker-{id}.scope"),
                "/[S]/!docker:0123456789ab",
                "!docker:0123456789ab",
            ),
            (
                &format!("/machine.slice/libpod-{id}.scope"),
                "/[M]/!pod:0123456789ab",
                "/pod:0123456789ab",
            ),
        ] {
            assert_eq!(short(path), form);
            assert_eq!(container(path), inside);
        }
    }
}
