//! --manual: challenges that the user answers, or a command of the user.
use crate::answer::{Kind, Wanted};
use crate::hooks::{AUTH, CLEANUP};
use crate::{stop, Failure, Run};

/// The answers that were given. Those of a command are taken back once this is dropped.
pub struct Manual<'r> {
    run: &'r Run<'r>,
    /// What each hook got, and what it said.
    done: Vec<(String, Vec<(&'static str, String)>)>,
}

/// Whether somebody or something is there that can answer.
pub fn check(run: &Run) -> Result<(), Failure> {
    if run.options.given(AUTH.0) {
        return Ok(());
    }
    // A renewal that somebody watches today runs alone tomorrow.
    if run.typed.verb == "renew" || run.talk.alone() {
        return Err(Failure::Plain(
            "The manual plugin is not working; there may be problems with your existing \
             configuration.\nThe error was: An authentication script must be provided with \
             --manual-auth-hook when using the manual plugin non-interactively."
                .into(),
        ));
    }
    Ok(())
}

pub fn put<'r>(run: &'r Run<'r>, wanted: &[Wanted]) -> Result<Manual<'r>, Failure> {
    let mut own = Manual {
        run,
        done: Vec::new(),
    };
    let Some(hook) = run.options.text(AUTH.0) else {
        for index in 0..wanted.len() {
            run.talk.pause(&question(wanted, index))?;
        }
        return Ok(own);
    };
    let names: Vec<_> = wanted.iter().map(|one| one.name.as_str()).collect();
    for (index, one) in wanted.iter().enumerate() {
        stop::check()?;
        let mut variables = vec![
            ("CERTBOT_DOMAIN", one.name.clone()),
            ("CERTBOT_VALIDATION", one.text.clone()),
            (
                "CERTBOT_REMAINING_CHALLENGES",
                (wanted.len() - index - 1).to_string(),
            ),
            ("CERTBOT_ALL_DOMAINS", names.join(",")),
        ];
        if one.kind == Kind::Http {
            variables.push(("CERTBOT_TOKEN", one.token.clone()));
        }
        let output = own.hook(AUTH.1, &one.name, hook, &variables);
        variables.push(("CERTBOT_AUTH_OUTPUT", output));
        own.done.push((one.name.clone(), variables));
    }
    Ok(own)
}
impl Manual<'_> {
    fn hook(
        &self,
        name: &str,
        domain: &str,
        hook: &str,
        variables: &[(&'static str, String)],
    ) -> String {
        let variables: Vec<_> = variables
            .iter()
            .map(|(name, text)| (*name, text.as_str()))
            .collect();
        let hooks = self.run.hooks;
        hooks.run(self.run.talk, (name, Some(domain)), hook, &variables)
    }
}
impl Drop for Manual<'_> {
    fn drop(&mut self) {
        let Some(hook) = self.run.options.text(CLEANUP.0) else {
            return;
        };
        for (domain, variables) in &self.done {
            self.hook(CLEANUP.1, domain, hook, variables);
        }
    }
}

/// What to do for one challenge.
fn question(wanted: &[Wanted], index: usize) -> String {
    let one = &wanted[index];
    let (place, text) = (one.place(), &one.text);
    let mut out = match one.kind {
        Kind::Http => format!(
            "Create a file containing just this data:\n\n{text}\n\nAnd make it available on your web \
             server at this URL:\n\n{place}\n"
        ),
        Kind::Dns => format!(
            "Please deploy a DNS TXT record under the name:\n\n{place}.\n\nwith the following \
             value:\n\n{text}\n"
        ),
    };
    if index > 0 {
        out += "\nLeave what you made for the challenges before this one as it is until the end.\n";
    }
    if wanted[..index].iter().any(|own| own.place() == place) {
        out += "This name has a record already. It needs both, each with its own value.\n";
    }
    let rest = &wanted[index + 1..];
    if one.kind == Kind::Dns && !rest.iter().any(|own| own.kind == Kind::Dns) {
        out += &format!(
            "\nIt can take minutes until the name servers of your domain have the record. Look for it \
             before you go on, as with:\n\ndig +short TXT {place}\n"
        );
    }
    out
}

/// What may have gone wrong.
pub fn hint(run: &Run, wanted: &[Wanted]) -> String {
    let has = |kind: Kind| wanted.iter().any(|own| own.kind == kind);
    let (http, dns) = (has(Kind::Http), has(Kind::Dns));
    let mut what = Vec::new();
    if dns {
        what.push("DNS TXT records");
    }
    if http {
        what.push("challenge files");
    }
    let what = what.join(" and ");
    if run.options.given(AUTH.0) {
        let wait = if dns {
            " and that it waits a sufficient duration of time for DNS propagation"
        } else {
            ""
        };
        return format!(
            "verify the {what} created by the --manual-auth-hook. Ensure that this hook is \
             functioning correctly{wait}. {}(1) says what such a hook gets.",
            crate::NAME
        );
    }
    let wait = if dns {
        ", or try waiting longer for DNS propagation on the next attempt"
    } else {
        ""
    };
    format!(
        "verify the manually created {what}. Ensure that you created these in the correct \
         location{wait}."
    )
}

#[test]
fn what_to_do_by_hand() {
    let one = |kind, name| Wanted::new(kind, name, "tok", "print");
    let all = [
        one(Kind::Dns, "a.example"),
        one(Kind::Http, "b.example"),
        one(Kind::Dns, "*.a.example"),
    ];
    let first = question(&all, 0);
    assert!(first.contains("\n_acme-challenge.a.example.\n"));
    assert!(!first.contains("dig ") && !first.contains("before this one"));
    let second = question(&all, 1);
    assert!(second.contains("\ntok.print\n"));
    assert!(second.contains("\nhttp://b.example/.well-known/acme-challenge/tok\n"));
    let last = question(&all, 2);
    assert!(last.contains("dig ") && last.contains("needs both"));
}
