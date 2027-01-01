//! Strict-Transport-Security with a time that grows (--auto-hsts). A site begins with one minute,
//! so that a mistake is over soon. Each renewal that comes two days after the last step makes
//! the time longer, up to a day. The first new certificate behind that shows that renewals work, and
//! the time becomes a year.
//!
//! The original has the same steps, and its record of them has this form and place, so each goes on
//! where the other stopped.
use crate::site::Kind;
use crate::talk::shown;
use crate::{clock, files, stop, Failure, Run};
use bu_json::Json;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;

const STEPS: [u32; 7] = [60, 300, 900, 3_600, 21_600, 43_200, 86_400];
const LAST: usize = STEPS.len() - 1;
const YEAR: u32 = 31_536_000;
/// How many seconds a step lasts at least.
const PAUSE: f64 = 172_800.;

/// Which step each site is at, by the mark in its settings.
struct Record {
    path: PathBuf,
    /// The whole file, which has other things of the original too.
    all: BTreeMap<String, Json>,
}
type Marks = BTreeMap<String, Json>;

fn inside<'a>(own: &'a mut BTreeMap<String, Json>, key: &str) -> &'a mut BTreeMap<String, Json> {
    let own = own.entry(key.into()).or_insert(Json::Null);
    if !matches!(own, Json::Object(_)) {
        *own = Json::Object(BTreeMap::new());
    }
    match own {
        Json::Object(own) => own,
        _ => unreachable!("it was made one above"),
    }
}
impl Record {
    fn read(run: &Run) -> Result<Self, Failure> {
        let path = run.folders.config.join(".pluginstorage.json");
        let all = match files::read(&path) {
            Ok(text) => {
                let text = String::from_utf8(text).ok();
                match text.and_then(|text| Json::parse(&text).ok()) {
                    Some(Json::Object(all)) => all,
                    _ => {
                        return Err(Failure::Plain(format!(
                            "{}: this is no record of the steps of --auto-hsts",
                            shown(&path)
                        )))
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(Failure::io(&shown(&path), &error)),
        };
        Ok(Self { path, all })
    }
    fn write(&self) -> Result<(), Failure> {
        let text = Json::Object(self.all.clone()).to_string();
        let done = files::replace(&self.path, text.as_bytes(), 0o600);
        done.map_err(|error| Failure::io(&shown(&self.path), &error))
    }
    fn marks(&mut self) -> &mut Marks {
        inside(inside(&mut self.all, "apache"), "autohsts")
    }
    /// The step of a site, and when it came to it.
    fn step(&mut self, mark: &str) -> Option<(usize, f64)> {
        let Json::Object(own) = self.marks().get(mark)? else {
            return None;
        };
        let (Json::Number(step), Json::Number(time)) =
            (own.get("laststep")?, own.get("timestamp")?)
        else {
            return None;
        };
        Some((step.parse().ok()?, time.parse().ok()?))
    }
    fn set(&mut self, mark: &str, step: usize) {
        let own = [
            ("laststep", Json::number(step)),
            ("timestamp", Json::number(clock::now())),
        ];
        self.marks().insert(mark.into(), Json::object(own));
    }
}

/// Give the sites of these names the first step.
pub fn begin(run: &Run, kind: Kind, names: &[String]) -> Result<(), Failure> {
    let mut site = kind.open(run)?;
    let marks = site.begin_steps(names, STEPS[0]).map_err(Failure::Plain)?;
    let mut record = Record::read(run)?;
    for mark in &marks {
        record.set(mark, 0);
    }
    // Ahead of the settings: a mark that no site has does nothing.
    record.write()?;
    let done = kind
        .change(run, &site.texts().changes())
        .and_then(|open| open.keep());
    if done.is_err() {
        for mark in &marks {
            record.marks().remove(mark);
        }
        record.write()?;
    }
    done
}

/// What comes behind a step, and whether it is the end of them. None if it is not time yet.
fn next(step: usize, age: f64, renewed: bool) -> Option<(u32, Option<usize>)> {
    if step >= LAST {
        return renewed.then_some((YEAR, None));
    }
    (age >= PAUSE).then(|| (STEPS[step + 1], Some(step + 1)))
}
/// Take the sites of a certificate one step further, if it is time. One that somebody has changed
/// by hand does not keep the others from theirs.
pub fn go_on(run: &Run, names: &[String], renewed: bool) -> Result<(), Failure> {
    let options = run.options;
    if options.on("dry_run") || options.on("disable_renew_updates") {
        return Ok(());
    }
    let Some(kind) = run.installer.get().filter(|kind| *kind == Kind::Apache) else {
        return Ok(());
    };
    let mut record = Record::read(run)?;
    let now = clock::now() as f64;
    let all: Vec<String> = record.marks().keys().cloned().collect();
    let due = all.into_iter().filter_map(|mark| {
        let (step, time) = record.step(&mark)?;
        Some((mark, next(step, now - time, renewed)?))
    });
    let due: BTreeMap<_, _> = due.collect();
    // Most runs end here, and the server hears nothing.
    if due.is_empty() {
        return Ok(());
    }
    stop::check()?;
    let mut site = kind.open(run)?;
    let mut taken = false;
    let mut failed = Vec::new();
    for mark in site.marks(names) {
        let Some((time, step)) = due.get(&mark) else {
            continue;
        };
        if let Err(why) = site.set_step(&mark, *time) {
            failed.push(why);
            continue;
        }
        run.talk.info(&format!(
            "The time of Strict-Transport-Security becomes {time} seconds for {}",
            names.join(", ")
        ));
        match step {
            Some(step) => record.set(&mark, *step),
            None => drop(record.marks().remove(&mark)),
        }
        taken = true;
    }
    if taken {
        let changes = site.texts().changes();
        if !changes.is_empty() {
            kind.change(run, &changes)?.keep()?;
        }
        record.write()?;
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(Failure::Plain(failed.join("\n"))),
    }
}

/// The answer of a plug-in without steps.
pub fn unknown() -> String {
    "One or more of the requested enhancements are not supported by the selected installer".into()
}

#[test]
fn a_step_takes_two_days() {
    assert_eq!(next(0, PAUSE - 1., true), None);
    assert_eq!(next(0, PAUSE, false), Some((300, Some(1))));
    assert_eq!(next(5, PAUSE, true), Some((86_400, Some(6))));
    assert_eq!(next(6, 1e9, false), None);
    assert_eq!(next(6, 0., true), Some((YEAR, None)));
    // What somebody else wrote there.
    assert_eq!(next(usize::MAX, f64::NAN, false), None);
}
