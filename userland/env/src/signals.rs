use bu_diag::file_error;
use bu_run::signals;
use bu_sys::{
    real_time,
    signal::{sigaction, sigmask, sigprocmask, Sigaction, SIG_BLOCK, SIGKILL, SIGSTOP, SIG_IGN, SIG_SETMASK},
};

#[derive(Default)]
pub struct Signals {
    block: u64,
    unblock: u64,
    ignore: u64,
    reset: u64,
    explicit: u64,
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

    pub fn apply(&self) -> Result<(), String> {
        let mut blocked = 0;
        if self.list || self.block | self.unblock != 0 {
            let failed = |e| format!("failed to get signal process mask: {}", file_error(&e));
            sigprocmask(SIG_BLOCK, None, Some(&mut blocked)).map_err(failed)?;
        }
        if self.block | self.unblock != 0 {
            blocked = (blocked | self.block) & !self.unblock;
            for n in 1..=64 {
                if self.block & sigmask(n) == 0 {
                    continue;
                }
                // One at a time, to name the one that the system refuses.
                sigprocmask(SIG_BLOCK, Some(&sigmask(n)), None)
                    .map_err(|e| format!("failed to block signal {n}: {}", file_error(&e)))?;
            }
            let failed = |e| format!("failed to set signal process mask: {}", file_error(&e));
            sigprocmask(SIG_SETMASK, Some(&blocked), None).map_err(failed)?;
            // The system leaves out these two without a word.
            blocked &= !(sigmask(SIGKILL) | sigmask(SIGSTOP));
        }
        for n in 1..=64 {
            let bit = sigmask(n);
            if (self.ignore | self.reset) & bit != 0 {
                let action = if self.ignore & bit != 0 {
                    Sigaction::ignore()
                } else {
                    Sigaction::default_action()
                };
                if let Err(e) = sigaction(n, Some(&action), None) {
                    // When applying to all signals, skip immutable dispositions.
                    if self.explicit & bit != 0 {
                        let e = file_error(&e);
                        return Err(format!("failed to set signal action for signal {n}: {e}"));
                    }
                }
            }
            if self.list {
                let mut current = Sigaction::default_action();
                if sigaction(n, None, Some(&mut current)).is_err() {
                    continue;
                }
                let state = match (blocked & bit != 0, current.handler == SIG_IGN) {
                    (true, true) => "BLOCK,IGNORE",
                    (true, false) => "BLOCK",
                    (false, true) => "IGNORE",
                    _ => continue,
                };
                bu_sys::eprintln!("{:<10} ({n:2}): {state}", signals::name(n));
            }
        }
        Ok(())
    }
}
