//! Which transfers the command makes, and in which order: one for each value
//! of each URL, one after the other or, with -Z, at the same time.
use super::{
    address,
    connect::{Pool, HALT},
    console, form,
    glob::{self, Glob},
    login, message,
    meter::Board,
    options::{Address, Operation, Options, Output, Text},
    output,
    request::Since,
    transfer::{self, Shared},
    Error, Payload,
};
use std::{
    collections::VecDeque,
    io::Write,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc, Condvar, Mutex, OnceLock, PoisonError,
    },
    time::{Duration, Instant},
};

/// The file of -D.
pub(crate) type Dump = Mutex<Option<Box<dyn Write + Send>>>;

/// What the transfers of one operation have in common.
pub(crate) struct Plan {
    pub(crate) opts: Options,
    data: Option<Payload>,
    pub(crate) since: Option<Since>,
    pub(crate) dump: Dump,
    urls: Vec<Address>,
    outputs: Vec<Output>,
    uploads: Vec<Text>,
    /// Whether a transfer went to the web, so that the files of -c, --hsts, and
    /// --alt-svc have something to say.
    pub(crate) web: AtomicBool,
}

/// The form of -F as the web takes it, and as a mail. A URL that needs one of
/// them makes it, since the files of a form can be large.
#[derive(Default)]
struct Forms([OnceLock<Result<Option<Payload>, Error>>; 2]);
impl Forms {
    fn get(&self, opts: &Options, url: &[u8]) -> Result<Option<&Payload>, Error> {
        let mail = address::mail(&address::Parts::read(Some(opts), url).scheme);
        let form = self.0[usize::from(mail)].get_or_init(|| form::build(opts, mail));
        form.as_ref().map(Option::as_ref).map_err(|error| *error)
    }
}

/// One transfer.
pub(crate) struct Job {
    pub(crate) plan: Arc<Plan>,
    forms: Arc<Forms>,
    pub(crate) url: Vec<u8>,
    pub(crate) output: Option<Output>,
    pub(crate) upload: Option<Vec<u8>>,
    /// What the patterns of the URL stand for here, for the "#1" of an output.
    pub(crate) values: Vec<Vec<u8>>,
    /// The number of the URL on the command line, and of the transfer.
    pub(crate) number: u64,
    pub(crate) id: u64,
    /// When its turn came. With -Z, that of the first ones comes at the same
    /// time.
    pub(crate) since: Instant,
}
impl Job {
    /// What the transfer sends, if it is no file of -T.
    pub(crate) fn body(&self) -> Result<Option<&Payload>, Error> {
        let form = self.forms.get(&self.plan.opts, &self.url)?;
        Ok(form.or(self.plan.data.as_ref()))
    }
    /// The name of the file that -o gives.
    pub(crate) fn name(&self, template: &[u8]) -> Vec<u8> {
        if self.plan.opts.has("globoff") {
            return template.to_vec();
        }
        glob::name(template, &self.values)
    }
}

/// Two options that ask for different methods.
fn conflict(opts: &Options, upload: bool, form: bool) -> bool {
    const FORM: &str = "multipart formpost (-F, --form)";
    let data = opts.data.is_some();
    // With -G, the data go into the URL.
    let head = opts.has("head") && !opts.has("get");
    let both = match (upload, head, data && !opts.has("get"), form) {
        (true, _, true, _) => ("PUT", "-T, --upload-file", "POST (-d, --data)"),
        (true, true, ..) => ("PUT", "-T, --upload-file", "HEAD (-I, --head)"),
        (true, _, _, true) => ("PUT", "-T, --upload-file", FORM),
        (_, _, true, true) => ("POST", "-d, --data", FORM),
        (_, true, true, _) => ("POST", "-d, --data", "HEAD (-I, --head)"),
        (_, true, _, true) => ("HEAD", "-I, --head", FORM),
        _ => return false,
    };
    let (verb, option, other) = both;
    console::warn(&format!(
        "You can only select one HTTP request method! You asked for both {verb} \
         ({option}) and {other}."
    ));
    true
}

impl Plan {
    /// The plan, and its forms, which end with its last transfer. The error is
    /// a code that the user knows about already.
    fn new(operation: Operation, shared: &Shared) -> Result<(Self, Forms), u8> {
        let Operation {
            mut opts,
            urls,
            outputs,
            uploads,
        } = operation;
        let tell = |error: Error| {
            console::complain(error);
            error.0
        };
        // Whatever is wrong with the form shows before the first transfer.
        let forms = Forms::default();
        let first = urls.first().map_or(&b""[..], |url| url.text);
        let form = match forms.get(&opts, first) {
            // The transfer itself says that a file is not there.
            Err(transfer::UNREAD) => true,
            form => form.map_err(tell)?.is_some(),
        };
        if conflict(&opts, !uploads.is_empty(), form) {
            return Err(2);
        }
        if urls.is_empty() {
            // This shows even with -s.
            console::say(b"curl: (2) no URL specified\n");
            console::hint();
            return Err(2);
        }
        if opts.has("engine") {
            // Debian's curl looks for a library that the system comes without.
            return Err(tell((53, "Failed to initialize provider: error:12800067:DSO support routines::could not load the shared library")));
        }
        if outputs.len().max(uploads.len()) > urls.len() {
            console::warn("Got more output options than URLs");
        }
        if opts.has("remote-header-name") && opts.get("continue-at") == Some(b"-") {
            // This shows even with -s.
            console::say(b"curl: --continue-at and --remote-header-name cannot be combined\n");
            console::hint();
            return Err(2);
        }
        login::complete(&mut opts).map_err(tell)?;
        let data = opts.payload().filter(|_| !form && !opts.has("get"));
        if let Some(verb) = opts.get("request") {
            let own: &[u8] = if !uploads.is_empty() {
                b"PUT"
            } else if opts.has("head") {
                b"HEAD"
            } else if form || data.is_some() {
                b"POST"
            } else {
                b"GET"
            };
            if verb == own {
                let own = String::from_utf8_lossy(own);
                console::note(&format!(
                    "Unnecessary use of -X or --request, {own} is already inferred."
                ));
            } else if verb.eq_ignore_ascii_case(b"head") {
                console::warn(
                    "Setting custom HTTP method to HEAD with -X/--request may not work the \
                     way you want. Consider using -I/--head instead.",
                );
            }
        }
        let dump = match opts.get("dump-header") {
            None => None,
            Some(name) => Some(output::side(&opts, name).map_err(|_| {
                let name = String::from_utf8_lossy(name);
                console::detail(&format!("Failed to open {name}"));
                tell((23, "Failed writing received data to disk/application"))
            })?),
        };
        shared.load(&opts);
        let plan = Self {
            data,
            since: Since::read(&opts),
            dump: Mutex::new(dump),
            opts,
            urls,
            outputs,
            uploads,
            web: AtomicBool::new(false),
        };
        Ok((plan, forms))
    }
}

/// Where the walk through a URL is.
struct Place {
    plan: Arc<Plan>,
    forms: Arc<Forms>,
    /// The next URL, and its patterns once it has started.
    url: usize,
    globs: Option<(Glob, Option<Glob>)>,
    at: u64,
}
struct Jobs<'a> {
    shared: &'a Shared,
    operations: std::vec::IntoIter<Operation>,
    now: Option<Place>,
    plans: Vec<Arc<Plan>>,
    urls: u64,
    id: u64,
}
fn pattern(opts: &Options, text: &[u8]) -> Result<Glob, u8> {
    if opts.has("globoff") {
        return Ok(Glob::literal(text));
    }
    Glob::parse(text).map_err(|glob::Wrong(why, column)| {
        let shown = String::from_utf8_lossy(text);
        let mark = " ".repeat(column.saturating_sub(1).max(1));
        console::complain(message(
            3,
            format!("{why} in URL position {column}:\n{shown}\n{mark}^"),
        ));
        3
    })
}
impl Jobs<'_> {
    /// The next transfer, or the code of an error that ends the command.
    fn next(&mut self) -> Option<Result<Job, u8>> {
        if self.shared.over.load(Relaxed) {
            return None;
        }
        loop {
            let Some(place) = &mut self.now else {
                let operation = self.operations.next()?;
                match Plan::new(operation, self.shared) {
                    Ok((plan, forms)) => {
                        let plan = Arc::new(plan);
                        self.plans.push(plan.clone());
                        self.now = Some(Place {
                            plan,
                            forms: forms.into(),
                            url: 0,
                            globs: None,
                            at: 0,
                        });
                    }
                    Err(code) => return Some(Err(code)),
                }
                continue;
            };
            let plan = &place.plan;
            let Some(address) = plan.urls.get(place.url) else {
                self.now = None;
                continue;
            };
            let globs = match &place.globs {
                Some(globs) => globs,
                None => {
                    let url = if address.listed {
                        Ok(Glob::literal(address.text))
                    } else {
                        pattern(&plan.opts, address.text)
                    };
                    let upload = plan.uploads.get(place.url).filter(|name| !name.is_empty());
                    let upload = upload.map(|name| pattern(&plan.opts, name)).transpose();
                    match (url, upload) {
                        (Ok(url), Ok(upload)) => place.globs.insert((url, upload)),
                        (Err(code), _) | (_, Err(code)) => return Some(Err(code)),
                    }
                }
            };
            let (url, upload) = globs;
            let uploads = upload.as_ref().map_or(1, |glob| glob.count);
            if place.at / url.count >= uploads {
                (place.globs, place.at) = (None, 0);
                place.url += 1;
                self.urls += 1;
                continue;
            }
            let upload = upload.as_ref();
            let upload = upload.map(|glob| glob.value(place.at / url.count).0);
            let (text, values) = url.value(place.at % url.count);
            place.at += 1;
            let output = plan.outputs.get(place.url).copied();
            let output = output.or(address.names.then_some(Output::Remote));
            let named = output == Some(Output::Remote)
                || upload
                    .as_ref()
                    .is_some_and(|name| !matches!(&name[..], b"-" | b"."));
            if let Err(wrong) = address::fits(&plan.opts, &text, named) {
                console::complain(wrong);
                return Some(Err(wrong.0));
            }
            self.id += 1;
            return Some(Ok(Job {
                plan: plan.clone(),
                forms: place.forms.clone(),
                url: text,
                output,
                upload,
                values,
                number: self.urls,
                id: self.id - 1,
                since: Instant::now(),
            }));
        }
    }
}

/// Make the transfers. The result is the exit status.
pub(crate) fn run(operations: Vec<Operation>) -> u8 {
    let shared = Shared::default();
    let first = operations.first();
    let program = first.and_then(|operation| operation.opts.get("libcurl"));
    let code = all(operations, &shared);
    if let Some(name) = program {
        shared.sample.save(name);
    }
    code
}
fn all(operations: Vec<Operation>, shared: &Shared) -> u8 {
    let opts = operations.first().map(|operation| &operation.opts);
    let has = |name| opts.is_some_and(|opts| opts.has(name));
    let early = has("fail-early");
    let all = has("parallel");
    let hurries = has("parallel-immediate");
    let most = opts.and_then(|opts| opts.number("parallel-max"));
    let most = most.filter(|n| *n > 0).map_or(50, |n| n.min(300) as usize);
    let wait = opts.and_then(|opts| super::rate(opts.get("rate")?).ok());
    let mut jobs = Jobs {
        shared,
        operations: operations.into_iter(),
        now: None,
        plans: Vec::new(),
        urls: 0,
        id: 0,
    };
    let code = if all {
        shared.trunks.prepare(hurries);
        HALT.can.store(early, Relaxed);
        together(&mut jobs, most, early)
    } else {
        in_turn(&mut jobs, wait, early)
    };
    if shared.skipped.load(Relaxed) && !shared.began.load(Relaxed) && code == 0 {
        console::detail("no transfer performed");
        return transfer::UNREAD.0;
    }
    code
}

#[test]
fn a_form_for_each_protocol() {
    let opts = super::options::sample(&["-F", "a=b"]);
    let forms = Forms::default();
    for (url, web) in [
        ("smtp://h.test/", false),
        ("h.test/", true),
        ("smtp.h.test", false),
    ] {
        let form = forms.get(&opts, url.as_bytes()).unwrap().unwrap();
        assert_eq!(form.kind.is_some(), web, "{url}");
        assert_eq!(
            form.bytes
                .whole()
                .unwrap()
                .starts_with(b"Content-Type: multipart/mixed"),
            !web
        );
    }
}

/// Make one transfer, and write what the web servers said that the next run needs.
fn fetch(job: &Job, shared: &Shared, pool: &mut Pool, board: Option<&Board>) -> u8 {
    let code = transfer::fetch(job, shared, pool, board);
    if job.plan.web.load(Relaxed) {
        shared.save(&job.plan.opts);
    }
    code
}

fn in_turn(jobs: &mut Jobs, wait: Option<Duration>, early: bool) -> u8 {
    let mut code = 0;
    let mut pool = Default::default();
    let mut last: Option<Instant> = None;
    while let Some(job) = jobs.next() {
        let job = match job {
            Ok(job) => job,
            Err(code) => return code,
        };
        if let (Some(wait), Some(last)) = (wait, last) {
            std::thread::sleep(wait.saturating_sub(last.elapsed()));
        }
        last = Some(Instant::now());
        code = fetch(&job, jobs.shared, &mut pool, None);
        if code != 0 && early {
            break;
        }
    }
    code
}

/// Whether the transfers can share one connection, as all are for one HTTPS server. Then most
/// of them would only wait for that at first.
fn alike(ready: &VecDeque<Job>) -> bool {
    let mut servers = ready.iter().map(|job| {
        let old = ["http1.0", "http1.1"]
            .iter()
            .any(|way| job.plan.opts.has(way));
        let rest = job.url.strip_prefix(b"https://").filter(|_| !old)?;
        rest.split(|b| b"/?#".contains(b)).next()
    });
    let first = servers.next().flatten();
    first.is_some() && servers.all(|server| server == first)
}

fn together(jobs: &mut Jobs, most: usize, early: bool) -> u8 {
    /// How many transfers begin at once where they can share a connection.
    const FEW: usize = 5;
    /// How long these have to show that the files come quickly, which is when each of them
    /// ends two. More threads would then take longer than the files do.
    const LOOK: Duration = Duration::from_millis(5);
    /// How long the others wait at most for the first connection.
    const JOIN: Duration = Duration::from_millis(50);
    let mut code = 0;
    let mut ready = VecDeque::new();
    let mut failed = false;
    while ready.len() < most && !failed {
        match jobs.next() {
            None => break,
            Some(Ok(job)) => ready.push_back(job),
            Some(Err(wrong)) => (code, failed) = (wrong, true),
        }
    }
    if ready.is_empty() {
        return code;
    }
    let shared = jobs.shared;
    let shown = ready.iter().all(transfer::metered);
    let board = Board::start(ready.len() as u64, shown);
    let workers = ready.len();
    let few = shared.trunks.shares() && workers > FEW && alike(&ready);
    // The rest of the jobs, and the status of the last transfer that ended.
    let state = Mutex::new((ready, jobs, code, failed));
    // How many transfers ended, and whether no more begin.
    let (done, dry) = (AtomicUsize::new(0), Condvar::new());
    let over = AtomicBool::new(false);
    let work = || {
        let _keeper = bu_sys::heap::keep();
        let mut pool = Default::default();
        loop {
            let mut held = state.lock().unwrap_or_else(PoisonError::into_inner);
            let (ready, jobs, code, failed) = &mut *held;
            let end = || {
                over.store(true, Relaxed);
                dry.notify_all();
            };
            if shared.over.load(Relaxed) {
                return end();
            }
            let job = ready.pop_front().or_else(|| {
                if *failed {
                    return None;
                }
                match jobs.next()? {
                    Ok(job) => {
                        board.add();
                        Some(job)
                    }
                    Err(wrong) => {
                        (*code, *failed) = (wrong, true);
                        None
                    }
                }
            });
            let Some(job) = job else {
                return end();
            };
            drop(held);
            let own = fetch(&job, shared, &mut pool, Some(&board));
            board.done();
            done.fetch_add(1, Relaxed);
            let mut held = state.lock().unwrap_or_else(PoisonError::into_inner);
            // A failure that ends the others counts, and not theirs.
            let over = HALT.is.load(Relaxed);
            if !over && (!held.3 || own != 0) {
                held.2 = own;
            }
            if own != 0 && early {
                held.3 = true;
                HALT.is.store(true, Relaxed);
            }
        }
    };
    std::thread::scope(|scope| {
        let start = |count| {
            for _ in 0..count {
                // Without a thread, the others do its part.
                let _ = std::thread::Builder::new().spawn_scoped(scope, work);
            }
        };
        let mut left = workers - 1;
        if few {
            let (begin, mut seen) = (Instant::now(), 0);
            let mut there = FEW;
            start(there);
            left = workers - there;
            while left > 0 {
                let held = state.lock().unwrap_or_else(PoisonError::into_inner);
                let calm = |_: &mut _| !over.load(Relaxed);
                let _ = dry.wait_timeout_while(held, LOOK, calm);
                if over.load(Relaxed) {
                    return;
                }
                if begin.elapsed() < JOIN && shared.trunks.makes() {
                    continue;
                }
                let now = done.load(Relaxed);
                if now - seen < 2 * there {
                    break;
                }
                seen = now;
                let more = there.min(left);
                start(more);
                (there, left) = (there + more, left - more);
            }
            if left == 0 {
                return;
            }
            left -= 1;
        }
        start(left);
        work();
    });
    board.end();
    state.into_inner().unwrap_or_else(PoisonError::into_inner).2
}
