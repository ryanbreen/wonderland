use bu_diag::file_error;
use bu_run::signals;
use bu_sys::{
    real_time,
    signal::{
        sigaction, sigmask, sigprocmask, Sigaction, SIGKILL, SIGSTOP, SIG_BLOCK, SIG_IGN,
        SIG_SETMASK,
    },
};

#[derive(Default)]
pub struct Signals {
    block: u64,
    unblock: u64,
    ignore: u64,
    reset: u64,
    explicit: u64,
    /// Those that an option for all signals left out.
    kept: u64,
    pub list: bool,
}

fn mask(spec: &str) -> Result<u64, String> {
    let mut bits = 0;
    for item in spec.split(',').filter(|s| !s.is_empty()) {
        let signal = signals::number(item.as_ref())
            .filter(|&n| n != 0)
            .ok_or_else(|| format!("{}: invalid signal", super::locale(item.as_ref())))?;
        bits |= sigmask(signal);
    }
    Ok(bits)
}

impl Signals {
    pub fn change(&mut self, option: &str, value: Option<&str>) -> Result<(), String> {
        // The C library keeps some signals for itself. All means all others.
        let bits = match value {
            Some(list) => mask(list)?,
            None => real_time::every().map_err(|e| file_error(&e).to_string())?,
        };
        if value.is_none() && option != "block-signal" {
            self.kept = !bits;
        }
        match option {
            "block-signal" => {
                self.block |= bits;
                self.unblock &= !bits;
            }
            "ignore-signal" | "default-signal" => {
                self.explicit &= !bits;
                if value.is_some() {
                    self.explicit |= bits;
                }
                if option == "ignore-signal" {
                    self.ignore |= bits;
                    self.reset &= !bits;
                } else {
                    self.reset |= bits;
                    self.ignore &= !bits;
                    self.block &= !bits;
                    self.unblock |= bits;
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// Set what the options say. `debug` names each change.
    pub fn apply(&self, debug: bool) -> Result<(), String> {
        for n in 1..=64 {
            let bit = sigmask(n);
            if (self.ignore | self.reset | self.kept) & bit == 0 {
                continue;
            }
            let (action, word) = match self.ignore & bit != 0 {
                true => (Sigaction::ignore(), "IGNORE"),
                false => (Sigaction::default_action(), "DEFAULT"),
            };
            let result = match self.kept & bit != 0 && (self.ignore | self.reset) & bit == 0 {
                true => Err(None),
                false => sigaction(n, Some(&action), None).map_err(Some),
            };
            // When applying to all signals, skip immutable dispositions.
            if let (Err(Some(e)), true) = (&result, self.explicit & bit != 0) {
                let e = file_error(e);
                return Err(format!("failed to set signal action for signal {n}: {e}"));
            }
            if debug {
                let end = if result.is_err() {
                    " (failure ignored)"
                } else {
                    ""
                };
                let name = signals::name(n);
                bu_sys::eprintln!("Reset signal {name} ({n}) to {word}{end}");
            }
        }
        let mut blocked = 0;
        if self.list || self.block | self.unblock != 0 {
            let failed = |e| format!("failed to get signal process mask: {}", file_error(&e));
            sigprocmask(SIG_BLOCK, None, Some(&mut blocked)).map_err(failed)?;
        }
        if self.block | self.unblock != 0 {
            blocked = (blocked | self.block) & !self.unblock;
            for n in 1..=64 {
                let bit = sigmask(n);
                let word = match (self.block & bit != 0, self.unblock & bit != 0) {
                    (true, _) => "BLOCK",
                    (_, true) => "UNBLOCK",
                    _ => continue,
                };
                if debug {
                    bu_sys::eprintln!("signal {} ({n}) mask set to {word}", signals::name(n));
                }
                if word == "UNBLOCK" {
                    continue;
                }
                // One at a time, to name the one that the system refuses.
                sigprocmask(SIG_BLOCK, Some(&bit), None)
                    .map_err(|e| format!("failed to block signal {n}: {}", file_error(&e)))?;
            }
            let failed = |e| format!("failed to set signal process mask: {}", file_error(&e));
            sigprocmask(SIG_SETMASK, Some(&blocked), None).map_err(failed)?;
            // The system leaves out these two without a word.
            blocked &= !(sigmask(SIGKILL) | sigmask(SIGSTOP));
        }
        for n in (1..=64).filter(|_| self.list) {
            let mut current = Sigaction::default_action();
            if sigaction(n, None, Some(&mut current)).is_err() {
                continue;
            }
            let state = match (blocked & sigmask(n) != 0, current.handler == SIG_IGN) {
                (true, true) => "BLOCK,IGNORE",
                (true, false) => "BLOCK",
                (false, true) => "IGNORE",
                _ => continue,
            };
            bu_sys::eprintln!("{:<10} ({n:2}): {state}", signals::name(n));
        }
        Ok(())
    }
}
