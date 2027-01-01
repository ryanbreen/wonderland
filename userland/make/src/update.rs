//! Brings targets up to date: goes through their prerequisites, finds out what is old, and has
//! the recipes run. One that has to wait for a job is left, and taken up again after it.
use bu_messages::{tr, tr_bytes};
use crate::{
    files::{Added, Dep, FileId, Stamp, State, Status},
    job::Job,
    options::Shuffle,
    text::{Map, Str},
    tree::{changed, now, remove, Maker, Time},
    vars::{Automatic, Frame},
    Make, Place, Res, Stop,
};
use std::{cmp::Reverse, collections::BinaryHeap, rc::Rc};

/// What the update of the goals has come to.
#[derive(Default)]
pub struct Work {
    /// The files whose prerequisites are all done, in the order in which they began to wait.
    ready: BinaryHeap<Reverse<(usize, FileId)>>,
    visits: usize,
    /// Whether one was left in the middle of its prerequisites, so that a circle can be hidden.
    split: bool,
    /// A target failed, and nothing new begins.
    pub stopping: bool,
    /// How many recipes ran, or were shown.
    pub started: usize,
    /// The worst end of any update.
    worst: Status,
    /// The makefiles are the goals now.
    pub makefiles: bool,
    /// The makefile that is the goal now, by its place in the list.
    makefile: Option<usize>,
    pub jobs: Vec<Job>,
    pub said_waiting: bool,
    /// Whether the walk has just come back from a prerequisite.
    back: bool,
    /// The files that this run made, in this order.
    made: Vec<FileId>,
    /// The files that the update of the present makefile came by.
    touched: Vec<FileId>,
    /// A time that is not in the future, and whether a file has a later one.
    clock: Time,
    pub skewed: bool,
    /// The members of archives, as long as nothing ran since.
    archives: Map<Str, (usize, Option<Map<Str, Time>>)>,
}

/// Where a walk goes on.
enum Next {
    Into(FileId),
    Leave,
}

/// How a goal stood when its turn came.
#[derive(Clone, Copy)]
enum Turn {
    /// So many recipes had begun before it.
    After(usize),
    /// It waits for what began for another goal.
    Waits,
    /// Another goal was having it made.
    Begun,
}

/// How a goal of the makefiles ended.
enum Remade {
    Changed,
    Same,
    Failed,
}

fn rank(stamp: Stamp) -> (u8, Time) {
    match stamp {
        Stamp::Unknown | Stamp::Missing => (0, 0),
        Stamp::Old => (1, 0),
        Stamp::At(time) => (2, time),
        Stamp::New => (3, 0),
    }
}

impl Make {
    /// Make the goals in their order.
    pub fn update_goals(&mut self, goals: &[FileId]) -> Res<Status> {
        self.debug(0, 'b', || tr_bytes!("Updating goal targets...."));
        let mut goals = goals.to_vec();
        self.shuffle(&mut goals, |_| false);
        let mut worst = Status::Good;
        let mut open: Vec<(FileId, Turn)> = Vec::new();
        for goal in goals {
            let started = self.work.started;
            let mut turn = Turn::After(started);
            match self.files[goal].state {
                State::Waiting | State::Running => turn = Turn::Begun,
                State::Done if self.files[goal].flags.refused => self.no_rule(goal)?,
                // What went wrong with it was told when something else needed it.
                State::Done if self.files[goal].status == Status::Failed => {
                    self.files[goal].flags.given_up = false;
                    self.walk(goal)?;
                }
                _ => {
                    self.walk(goal)?;
                    if started == self.work.started && self.files[goal].state != State::Done {
                        turn = Turn::Waits;
                    }
                }
            }
            self.report(goal, turn, &mut worst, &mut open);
            if self.work.stopping && self.only_asks() && self.work.worst == Status::Question && self.work.jobs.is_empty() {
                // The others can still be found not to have a rule.
                self.work.stopping = false;
            }
            if self.work.stopping {
                break;
            }
        }
        loop {
            while !self.work.stopping {
                let Some(Reverse((_, file))) = self.work.ready.pop() else { break };
                self.walk(file)?;
            }
            for (goal, turn) in std::mem::take(&mut open) {
                if self.files[goal].state == State::Checked && !self.work.stopping {
                    self.walk(goal)?;
                }
                self.report(goal, turn, &mut worst, &mut open);
            }
            if self.work.jobs.is_empty() && (self.work.stopping || self.work.ready.is_empty()) {
                break;
            }
            if !self.work.jobs.is_empty() {
                self.wait_for_job()?;
            }
        }
        if !self.work.stopping {
            for (goal, _) in open {
                self.say_unfinished(goal);
                worst = Status::Failed;
            }
        }
        Ok(worst)
    }

    /// Nothing runs and nothing is ready, but this goal is not done. That ought not to be, and it
    /// is no success.
    fn say_unfinished(&self, goal: FileId) {
        self.say(&tr_bytes!("*** Target '%s' is not finished, and nothing is left to wait for.  Stop.", &self.files[goal].name));
    }

    fn report(&mut self, goal: FileId, turn: Turn, worst: &mut Status, open: &mut Vec<(FileId, Turn)>) {
        let file = &self.files[goal];
        if self.work.stopping && file.state != State::Done {
            *worst = (*worst).max(self.work.worst);
            return;
        }
        if file.state != State::Done {
            open.push((goal, turn));
            return;
        }
        // With -q, the first goal that is not up to date decides.
        *worst = if self.only_asks() && *worst != Status::Good { *worst } else { (*worst).max(file.status) };
        let idle = match turn {
            Turn::After(before) => before == self.work.started,
            Turn::Waits => !file.flags.launched,
            Turn::Begun => true,
        };
        match file.status {
            Status::Good if idle && !self.options.question && !self.is_silent() => {
                let bare = file.recipe.is_none();
                let text = if bare && file.double.iter().all(|&one| self.files[one].recipe.is_none()) || file.flags.phony {
                    tr_bytes!("Nothing to be done for '%s'.", file.path())
                } else {
                    tr_bytes!("'%s' is up to date.", &file.path()[..])
                };
                self.tell(&text);
            }
            Status::Failed if file.flags.given_up && !file.flags.tried && file.double.is_empty() => self.say_not_remade(goal),
            _ => {}
        }
    }

    fn say_not_remade(&self, id: FileId) {
        if self.options.keep_going && !self.options.just_print && !self.options.question {
            self.say(&tr_bytes!("Target '%s' not remade because of errors.", &self.files[id].name));
        }
    }

    /// Change the order as --shuffle asks for it.
    fn shuffle<T: Copy>(&self, list: &mut [T], fixed: impl Fn(&T) -> bool) {
        let Some(way) = self.options.shuffle else { return };
        if list.iter().any(fixed) {
            return;
        }
        match way {
            Shuffle::Reverse => list.reverse(),
            Shuffle::Seed(seed) => {
                // The same seed gives the same order each time.
                let mut state = u64::from(seed).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ list.len() as u64;
                for last in (1..list.len()).rev() {
                    state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                    let mut mixed = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                    let place = (mixed ^ (mixed >> 31)) % (last as u64 + 1);
                    list.swap(last, usize::try_from(place).unwrap_or(0));
                }
            }
        }
    }

    /// Make the makefiles themselves. The answer is whether one of them changed. Those that are
    /// among the goals keep to -n, -q, and -t, and all others are made for real.
    pub fn update_makefiles(&mut self, goals: &[FileId]) -> Res<bool> {
        self.debug(0, 'b', || tr_bytes!("Updating makefiles...."));
        let shown = (self.options.debug.clone(), self.options.trace);
        if !shown.0.makefiles {
            (self.options.debug, self.options.trace) = (Default::default(), false);
        }
        let kept = (self.options.just_print, self.options.question, self.options.touch, self.options.always);
        if self.restarts > 0 {
            self.options.always = false;
        }
        self.work.makefiles = true;
        let done = self.try_makefiles(goals);
        self.work.makefiles = false;
        self.work.makefile = None;
        (self.options.debug, self.options.trace) = shown;
        // The files in between go away for real, too.
        if done.is_err() {
            (self.options.just_print, self.options.question, self.options.touch) = (false, false, false);
            self.remove_intermediates();
        }
        (self.options.just_print, self.options.question, self.options.touch, self.options.always) = kept;
        done
    }

    fn try_makefiles(&mut self, goals: &[FileId]) -> Res<bool> {
        let asked = (self.options.just_print, self.options.question, self.options.touch);
        let mut any_changed = false;
        let mut failed = Vec::new();
        // One of them can be made for another one, so all begin with the time that they have now.
        let mut before = Vec::with_capacity(self.makefiles.len());
        for at in 0..self.makefiles.len() {
            let file = self.makefiles[at].file;
            self.files[file].flags.makefile = true;
            before.push(self.stamp(file));
        }
        for at in 0..self.makefiles.len() {
            let (goal, optional) = (self.makefiles[at].file, self.makefiles[at].optional);
            // A rule that always runs would make this start again and again.
            let file = &self.files[goal];
            let endless = file.double.iter().any(|&one| {
                let one = &self.files[one];
                one.recipe.is_some() && one.items.iter().all(|item| matches!(item, Added::Deps(deps) if deps.is_empty()))
            });
            if endless || (file.flags.phony && self.makefiles[at].trouble.is_none()) {
                if self.makefiles[at].trouble.is_some() && !optional {
                    self.work.makefile = Some(at);
                    self.tell_trouble();
                    return Err(Stop(2));
                }
                continue;
            }
            self.work.makefile = Some(at);
            (self.options.just_print, self.options.question, self.options.touch) = if goals.contains(&goal) { asked } else { (false, false, false) };
            match self.try_makefile(goal, before[at])? {
                Remade::Changed => any_changed = true,
                Remade::Same => {}
                Remade::Failed if optional => {}
                Remade::Failed if self.options.keep_going => {
                    // One that its recipe changed is read again even so.
                    let file = &self.files[goal];
                    any_changed |= file.flags.started && self.time_of(file.path()).map_or(Stamp::Missing, Stamp::At) != before[at];
                    failed.push(at);
                }
                Remade::Failed => return Err(Stop(2)),
            }
        }
        for &at in &failed {
            let makefile = &self.makefiles[at];
            let name = &self.files[makefile.file].name;
            self.say_at(makefile.place.as_ref(), &tr_bytes!("Failed to remake makefile '%s'.", name));
        }
        if failed.is_empty() || any_changed {
            Ok(any_changed)
        } else {
            Err(Stop(2))
        }
    }

    fn try_makefile(&mut self, goal: FileId, before: Stamp) -> Res<Remade> {
        self.files[goal].depth = 1;
        self.work.touched.clear();
        if self.files[goal].flags.refused && !self.is_optional() {
            // It is there twice, and somebody minds now.
            self.no_rule(goal)?;
        }
        self.walk(goal)?;
        while self.files[goal].state != State::Done {
            if self.work.stopping && self.work.jobs.is_empty() {
                break;
            }
            match self.work.ready.pop() {
                Some(Reverse((_, file))) if !self.work.stopping => self.walk(file)?,
                _ if self.work.jobs.is_empty() => break,
                _ => self.wait_for_job()?,
            }
        }
        while !self.work.jobs.is_empty() && self.work.stopping {
            self.wait_for_job()?;
        }
        if self.files[goal].state == State::Done && self.files[goal].status == Status::Good {
            let file = &self.files[goal];
            let changed = self.time_of(file.path()).map_or(Stamp::Missing, Stamp::At) != before;
            return Ok(if file.flags.started && !file.flags.pretended && changed { Remade::Changed } else { Remade::Same });
        }
        if self.files[goal].state != State::Done && !self.work.stopping {
            self.say_unfinished(goal);
        }
        // What the goals need of it counts then. What itself failed is not tried again, and only
        // those that wait for it are gone through once more.
        let asks = self.work.worst == Status::Question;
        if asks || self.is_optional() {
            self.work.stopping = false;
            self.work.worst = Status::Good;
            self.work.said_waiting = false;
            self.work.ready.clear();
            self.files[goal].flags.tried = true;
            // The rules of a target with `::` come behind it here, so they are gone through first.
            for id in std::mem::take(&mut self.work.touched).into_iter().rev() {
                let file = &mut self.files[id];
                if file.state == State::Done && !file.flags.given_up {
                    file.flags.refused = file.status == Status::Failed;
                    continue;
                }
                (file.state, file.phase, file.next, file.pending) = (State::Fresh, 0, 0, 0);
                file.status = Status::Good;
                file.waiters.clear();
                file.flags.given_up = false;
                file.stamp = Stamp::Unknown;
                let failed = file.double.clone();
                if failed.into_iter().any(|one| self.files[one].flags.refused) {
                    let file = &mut self.files[id];
                    (file.state, file.status, file.flags.refused) = (State::Done, Status::Failed, true);
                }
            }
            if asks && self.is_optional() {
                let file = &mut self.files[goal];
                (file.state, file.status, file.flags.refused) = (State::Done, Status::Failed, true);
            }
        }
        Ok(if asks { Remade::Same } else { Remade::Failed })
    }

    /// Whether nobody minds if the present goal fails.
    pub fn is_optional(&self) -> bool {
        self.work.makefile.is_some_and(|at| self.makefiles[at].optional)
    }

    /// Say why the makefile that is the goal now could not be read, before what else goes wrong.
    pub fn tell_trouble(&mut self) {
        let Some(at) = self.work.makefile else { return };
        if self.makefiles[at].optional {
            return;
        }
        if let Some(trouble) = self.makefiles[at].trouble.take().filter(|trouble| !trouble.is_empty()) {
            let makefile = &self.makefiles[at];
            let text = [&self.files[makefile.file].name[..], b": ", trouble.as_bytes()].concat();
            self.say_at(makefile.place.as_ref(), &text);
        }
    }

    /// Go through a file and all that it needs, as far as that goes without a wait.
    fn walk(&mut self, start: FileId) -> Res<()> {
        let mut path = vec![start];
        if self.files[start].state == State::Done {
            if self.options.debug.verbose {
                self.say_considered(start, self.files[start].depth);
            }
            return Ok(());
        }
        match self.files[start].state {
            State::Waiting => self.files[start].state = State::Open,
            // Another one only looked at it, and now it is asked for.
            State::Checked => self.reopen(start, self.files[start].depth, false),
            _ => {}
        }
        while let Some(&file) = path.last() {
            if self.work.stopping {
                break;
            }
            match self.step(file)? {
                Next::Into(dep) => {
                    self.work.back = false;
                    path.push(dep);
                }
                Next::Leave => {
                    self.work.back = true;
                    path.pop();
                }
            }
        }
        self.work.back = false;
        Ok(())
    }

    /// Go through a file that was looked at before once more.
    fn reopen(&mut self, id: FileId, depth: u32, check: bool) {
        let file = &mut self.files[id];
        let again = if check { 1 } else { 5 };
        (file.phase, file.next) = (if file.phase == 0 || file.phase == 4 { file.phase } else { again }, 0);
        file.state = State::Open;
        file.depth = depth;
        file.flags.check = check;
        if file.phase == 5 {
            let name = file.name.clone();
            self.debug(depth, 'v', || tr_bytes!("Considering target file '%s'.", &name));
            self.debug(depth + 1, 'b', || tr_bytes!("File '%s' does not exist.", &name));
        }
    }

    fn say_considered(&self, file: FileId, depth: u32) {
        self.debug(depth, 'v', || tr_bytes!("Pruning file '%s'.", &self.files[file].name));
    }

    /// Name the files that a file in between which is not there was looked at for.
    fn say_passed(&self, id: FileId, depth: u32) {
        if !self.options.debug.verbose {
            return;
        }
        for dep in &self.files[id].deps {
            match self.files[dep.file].state {
                State::Done => self.say_considered(dep.file, depth),
                State::Checked => self.say_passed(dep.file, depth + 1),
                _ => {}
            }
        }
    }

    fn step(&mut self, id: FileId) -> Res<Next> {
        loop {
            match self.files[id].phase {
                0 => {
                    if let Some(next) = self.begin(id)? {
                        return Ok(next);
                    }
                }
                1 => {
                    if let Some(next) = self.visit(id, false)? {
                        return Ok(next);
                    }
                    self.files[id].phase = 2;
                }
                2 => {
                    if self.decide(id)? {
                        return Ok(Next::Leave);
                    }
                    self.files[id].phase = 3;
                }
                3 => {
                    if let Some(next) = self.visit(id, true)? {
                        return Ok(next);
                    }
                    self.make(id)?;
                    return Ok(Next::Leave);
                }
                4 => return self.each_double(id),
                _ => {
                    if let Some(next) = self.follow(id) {
                        return Ok(next);
                    }
                    self.files[id].phase = 1;
                }
            }
        }
    }

    /// Begin with a file: find it, its rule, and its prerequisites.
    fn begin(&mut self, id: FileId) -> Res<Option<Next>> {
        let depth = self.files[id].depth;
        if self.work.makefiles {
            self.work.touched.push(id);
        }
        if !self.files[id].double.is_empty() {
            self.files[id].state = State::Open;
            self.scope(id);
            self.begin_double(id);
            self.files[id].phase = 4;
            return Ok(None);
        }
        let check = self.files[id].flags.check;
        if self.files[id].flags.assumed_old {
            self.files[id].stamp = Stamp::Old;
            self.done(id, Status::Good);
            (self.files[id].stamp, self.files[id].flags.absent) = (Stamp::Old, false);
            return Ok(Some(Next::Leave));
        }
        if let Some(next) = self.follow(id) {
            return Ok(Some(next));
        }
        let name = self.files[id].name.clone();
        if !check {
            self.debug(depth, 'v', || tr_bytes!("Considering target file '%s'.", &name));
        }
        self.files[id].state = State::Open;
        if !self.files[id].flags.scoped {
            self.scope(id);
        }
        let stamp = self.stamp(id);
        let missing = stamp == Stamp::Missing || self.files[id].flags.phony;
        if missing && !check {
            self.debug(depth + 1, 'b', || tr_bytes!("File '%s' does not exist.", &name));
        }
        let flags = self.files[id].flags;
        if self.files[id].recipe.is_none() && !flags.phony && !flags.searched {
            self.files[id].flags.searched = true;
            self.settle(id)?;
            if !self.search_rule(id, depth + 1)? && !flags.target {
                let default = self.names.get(&b".DEFAULT"[..]).copied();
                if let Some(recipe) = default.and_then(|file| self.files[file].recipe.clone()) {
                    self.debug(depth + 1, 'i', || tr_bytes!("Using default recipe for '%s'.", &name));
                    self.files[id].recipe = Some(recipe);
                    self.files[id].flags.by_default = true;
                }
            }
        } else {
            self.settle(id)?;
        }
        self.extra_deps(id)?;
        if self.options.shuffle.is_some() && !self.files[id].flags.not_parallel {
            let mut deps = std::mem::take(&mut self.files[id].deps);
            if !deps.iter().any(|dep| dep.wait) {
                // The variables keep the order of the makefile.
                self.files[id].shown = Some(deps.clone());
                self.shuffle(&mut deps, |dep| dep.wait);
            }
            self.files[id].deps = deps;
        }
        self.files[id].phase = 1;
        self.files[id].next = 0;
        Ok(None)
    }

    /// Another target of the same recipe can have run it, or is about to. This one waits for that
    /// one, and never for a third one that waits as well.
    fn follow(&mut self, id: FileId) -> Option<Next> {
        let waited = self.files[id].behind.take().is_some();
        for at in 0..self.files[id].peers.len() {
            let peer = self.files[id].peers[at];
            if !self.files[peer].peers.contains(&id) {
                // That one has left the group since.
                continue;
            }
            if let Some(runner) = self.runner(peer).filter(|&runner| runner != id) {
                // What the recipe leaves as it is does not go away if that fails.
                self.stamp(id);
                self.wait_on(id, runner);
                self.files[id].behind = Some(runner);
                self.leave_waiting(id);
                return Some(Next::Leave);
            }
            if self.files[peer].state == State::Done && self.files[peer].flags.launched && !self.options.touch {
                let status = self.files[peer].status;
                self.after_recipe(id, true);
                self.files[id].flags.started = true;
                self.done(id, status);
                return Some(Next::Leave);
            }
        }
        if waited && matches!(self.files[id].stamp, Stamp::At(_) | Stamp::Missing) {
            // It goes on for itself, by what is there now.
            self.files[id].stamp = Stamp::Unknown;
        }
        None
    }

    /// The target that has the recipe of this one run: itself, if it is on its way there, or the
    /// one that it waits for.
    fn runner(&self, id: FileId) -> Option<FileId> {
        let runner = self.files[id].behind.filter(|_| self.files[id].state == State::Waiting).unwrap_or(id);
        let file = &self.files[runner];
        (file.state == State::Running || (file.state == State::Waiting && file.behind.is_none())).then_some(runner)
    }

    /// Whether only its own prerequisites count for a file, since it is one in between that is
    /// not there.
    fn is_through(&mut self, id: FileId) -> bool {
        let flags = self.files[id].flags;
        (flags.intermediate || flags.secondary) && !flags.phony && self.stamp(id) == Stamp::Missing
    }

    /// Go through the prerequisites from where the last visit ended. With `all`, those in between
    /// are made too.
    fn visit(&mut self, id: FileId, all: bool) -> Res<Option<Next>> {
        let depth = self.files[id].depth + 1;
        let serial = self.files[id].flags.not_parallel;
        let mut back = std::mem::take(&mut self.work.back);
        loop {
            let at = self.files[id].next;
            let Some(&dep) = self.files[id].deps.get(at) else {
                if !all && !self.files[id].flags.check && !std::mem::replace(&mut self.files[id].flags.joined, true) {
                    self.join_peers(id)?;
                    continue;
                }
                break;
            };
            if self.files[id].pending > 0 && (dep.wait || serial) {
                self.work.split = true;
                self.leave_waiting(id);
                return Ok(Some(Next::Leave));
            }
            let check = (!all || dep.joined) && self.is_through(dep.file);
            match self.files[dep.file].state {
                State::Checked if check => {
                    if !back {
                        self.say_passed(dep.file, depth + 1);
                    }
                }
                State::Done if self.files[dep.file].flags.refused => {
                    self.files[dep.file].parent = Some(id);
                    self.no_rule(dep.file)?;
                }
                State::Done => {
                    if !back && !all {
                        self.say_considered(dep.file, depth);
                    }
                }
                State::Fresh => {
                    let file = &mut self.files[dep.file];
                    file.parent = Some(id);
                    file.depth = depth;
                    file.flags.check = check;
                    return Ok(Some(Next::Into(dep.file)));
                }
                State::Checked => {
                    self.files[dep.file].parent = Some(id);
                    self.reopen(dep.file, depth, check);
                    return Ok(Some(Next::Into(dep.file)));
                }
                State::Open => {
                    self.drop_circle(id, at);
                    continue;
                }
                State::Waiting if self.work.split && self.waits_for(dep.file, id) => {
                    self.drop_circle(id, at);
                    continue;
                }
                State::Waiting | State::Running => self.wait_on(id, dep.file),
            }
            back = false;
            self.files[id].next += 1;
        }
        self.files[id].next = 0;
        if self.files[id].pending > 0 {
            self.leave_waiting(id);
            return Ok(Some(Next::Leave));
        }
        if std::mem::take(&mut self.files[id].flags.waited) {
            // One that was only looked at when this came by may have to be made now.
            return self.visit(id, all);
        }
        Ok(None)
    }

    /// The recipe makes the other targets too, so it needs what they need.
    fn join_peers(&mut self, id: FileId) -> Res<()> {
        if self.files[id].is_double {
            return Ok(());
        }
        for peer in self.files[id].peers.clone() {
            let done = self.files[peer].state == State::Done && self.files[peer].status == Status::Good;
            if done || !self.files[peer].double.is_empty() {
                continue;
            }
            if !self.files[peer].flags.scoped {
                self.scope(peer);
            }
            self.settle(peer)?;
            let known: crate::text::Set<(FileId, bool)> = self.files[id].deps.iter().map(|dep| (dep.file, dep.order)).collect();
            let more = self.files[peer].deps.iter().filter(|dep| !known.contains(&(dep.file, false)) && !known.contains(&(dep.file, dep.order)));
            let more: Vec<Dep> = more.map(|&dep| Dep { hidden: true, joined: true, ..dep }).collect();
            if let Some(shown) = &mut self.files[id].shown {
                shown.extend(more.iter().copied());
            }
            self.files[id].deps.extend(more);
        }
        Ok(())
    }

    fn drop_circle(&mut self, id: FileId, at: usize) {
        let dep = self.files[id].deps.remove(at);
        if let Some(shown) = &mut self.files[id].shown {
            shown.retain(|other| other.file != dep.file);
        }
        if dep.joined {
            // It goes from the list of the target that it came from.
            for peer in self.files[id].peers.clone() {
                let mut first = true;
                self.files[peer].deps.retain(|other| std::mem::take(&mut first) || other.joined || other.file != dep.file);
            }
        }
        let text = tr_bytes!("Circular %s <- %s dependency dropped.", &self.files[id].name[..], &self.files[dep.file].name[..]);
        self.say(&text);
    }

    fn wait_on(&mut self, id: FileId, dep: FileId) {
        self.files[dep].waiters.push(id);
        self.files[id].pending += 1;
        self.files[id].flags.waited = true;
    }

    fn leave_waiting(&mut self, id: FileId) {
        self.work.visits += 1;
        let file = &mut self.files[id];
        file.visit = self.work.visits;
        file.state = State::Waiting;
        self.debug(self.files[id].depth, 'v', || tr_bytes!("The prerequisites of '%s' are being made.", &self.files[id].name));
    }

    /// Whether a file that waits does so for this one.
    fn waits_for(&self, from: FileId, wanted: FileId) -> bool {
        let mut seen = crate::text::Set::default();
        let mut open = vec![from];
        while let Some(id) = open.pop() {
            if id == wanted {
                return true;
            }
            let file = &self.files[id];
            if file.state == State::Waiting && seen.insert(id) {
                match file.behind {
                    Some(runner) => open.push(runner),
                    None => open.extend(file.deps.iter().map(|dep| dep.file).chain(file.double.iter().copied())),
                }
            }
        }
        false
    }

    /// Tell those that wait for a file that it has got where they need it.
    fn wake(&mut self, id: FileId) {
        for waiter in std::mem::take(&mut self.files[id].waiters) {
            let file = &mut self.files[waiter];
            file.pending = file.pending.saturating_sub(1);
            if file.pending == 0 && file.state == State::Waiting {
                self.work.ready.push(Reverse((file.visit, waiter)));
            }
        }
    }

    /// The time that a prerequisite counts with.
    fn counts(&self, id: FileId) -> Stamp {
        let file = &self.files[id];
        match (file.state, file.through) {
            (State::Checked, Some(stamp)) => stamp,
            _ if file.stamp == Stamp::Missing => Stamp::New,
            _ => file.stamp,
        }
    }

    /// Whether a time is later than the one of a target.
    fn is_newer(&self, stamp: Stamp, target: FileId) -> bool {
        let own = &self.files[target];
        let limit = match own.stamp {
            // Only the second counts where the file system knows no more.
            Stamp::At(time) if own.flags.low_resolution => Stamp::At(time.saturating_add(999_999_999)),
            stamp => stamp,
        };
        rank(stamp) > rank(limit)
    }

    /// Whether a prerequisite makes a target old. One that this run made does so for each target
    /// that has no such time itself, also for one that -W calls new.
    fn outdates(&self, dep: FileId, target: FileId) -> bool {
        let stamp = self.counts(dep);
        self.is_newer(stamp, target) || (stamp == Stamp::New && self.files[target].stamp == Stamp::New && self.files[dep].flags.absent)
    }

    fn has_failed_dep(&self, id: FileId) -> Option<Status> {
        self.files[id].deps.iter().map(|dep| self.files[dep.file].status).max().filter(|&status| status != Status::Good)
    }

    /// With all prerequisites known, decide whether the file is up to date. The answer is whether
    /// that is all.
    fn decide(&mut self, id: FileId) -> Res<bool> {
        if self.files[id].flags.check {
            let deps = self.files[id].deps.iter().filter(|dep| !dep.order);
            let newest = deps.map(|dep| self.counts(dep.file)).max_by_key(|&stamp| rank(stamp));
            self.files[id].through = Some(newest.unwrap_or(Stamp::Old));
            if let Some(status) = self.has_failed_dep(id) {
                self.files[id].flags.given_up = true;
                self.done(id, status);
                return Ok(true);
            }
            self.files[id].state = State::Checked;
            self.wake(id);
            return Ok(true);
        }
        if let (true, false, Stamp::At(time)) = (self.files[id].flags.low_resolution, self.files[id].flags.phony, self.files[id].stamp) {
            if time % 1_000_000_000 != 0 {
                let text = tr_bytes!("*** Warning: .LOW_RESOLUTION_TIME file '%s' has a high resolution time stamp", &self.files[id].name[..]);
                self.say(&text);
            }
        }
        // With -k those in between are made even so.
        if self.has_failed_dep(id).is_some() && !(self.options.keep_going && self.must_make(id)) {
            return self.make(id).map(|()| true);
        }
        if self.files[id].flags.grouped {
            for at in 0..self.files[id].peers.len() {
                self.stamp(self.files[id].peers[at]);
            }
        }
        if self.must_make(id) {
            return Ok(false);
        }
        let depth = self.files[id].depth;
        let name = self.files[id].name.clone();
        self.debug(depth, 'v', || tr_bytes!("Finished prerequisites of target file '%s'.", &name));
        self.explain(id);
        if self.files[id].recipe.is_none() && !self.options.always && (self.files[id].flags.target || !self.files[id].deps.is_empty()) {
            self.debug(depth, 'v', || tr_bytes!("No recipe for '%s' and no prerequisites actually changed.", &name));
        }
        self.debug(depth, 'v', || [&tr_bytes!("No need to remake target '%s'", &name)[..], b"."].concat());
        self.done(id, Status::Good);
        Ok(true)
    }

    fn must_make(&self, id: FileId) -> bool {
        let file = &self.files[id];
        if file.stamp == Stamp::Missing || file.flags.phony || (self.options.always && file.recipe.is_some()) {
            return true;
        }
        let moved = |dep: &Dep| !dep.order && (self.files[dep.file].flags.remade || self.files[dep.file].state == State::Checked);
        if file.recipe.is_none() && !self.options.always && !file.deps.iter().any(moved) {
            return false;
        }
        if file.is_double && file.deps.is_empty() {
            return true;
        }
        let newer = |target: FileId| file.deps.iter().any(|dep| !dep.order && self.outdates(dep.file, target));
        if newer(id) {
            return true;
        }
        // The targets of a group are as old as the oldest of them.
        file.flags.grouped && file.peers.iter().any(|&peer| self.files[peer].stamp == Stamp::Missing || newer(peer))
    }

    /// Say how each prerequisite stands to its target.
    fn explain(&self, id: FileId) {
        let file = &self.files[id];
        if !self.options.debug.basic || file.stamp == Stamp::Missing || file.flags.phony {
            return;
        }
        for dep in file.deps.iter().filter(|dep| !dep.hidden) {
            let name = &self.files[dep.file].name;
            let depth = file.depth + 1;
            if dep.order {
                self.debug(depth, 'v', || tr_bytes!("Prerequisite '%s' is order-only for target '%s'.", name, &file.name));
            } else if !self.files[dep.file].flags.absent && self.outdates(dep.file, id) {
                self.debug(depth, 'b', || tr_bytes!("Prerequisite '%s' is newer than target '%s'.", name, &file.name));
            } else if self.files[dep.file].flags.absent || self.files[dep.file].state == State::Checked {
                self.debug(depth, 'b', || tr_bytes!("Prerequisite '%s' of target '%s' does not exist.", name, &file.name));
            } else {
                self.debug(depth, 'v', || tr_bytes!("Prerequisite '%s' is older than target '%s'.", name, &file.name));
            }
        }
    }

    /// Make a file whose prerequisites are all done.
    fn make(&mut self, id: FileId) -> Res<()> {
        let depth = self.files[id].depth;
        let name = self.files[id].name.clone();
        self.debug(depth, 'v', || tr_bytes!("Finished prerequisites of target file '%s'.", &name));
        if let Some(status) = self.has_failed_dep(id) {
            self.debug(depth, 'v', || tr_bytes!("Giving up on target file '%s'.", &name));
            self.files[id].flags.given_up = true;
            self.done(id, status);
            return Ok(());
        }
        let missing = self.files[id].stamp == Stamp::Missing || self.files[id].flags.phony;
        for at in 0..self.files[id].deps.len() {
            let dep = self.files[id].deps[at];
            // One in between that is still not there says nothing about the others.
            let flags = self.files[dep.file].flags;
            let nothing = flags.absent && (flags.made || flags.phony) && (flags.intermediate || flags.secondary);
            let mut newer = missing || self.options.always || (!nothing && self.outdates(dep.file, id));
            if !newer && self.files[id].flags.grouped {
                newer = self.files[id].peers.iter().any(|&peer| self.files[peer].stamp == Stamp::Missing || (!nothing && self.outdates(dep.file, peer)));
            }
            self.files[id].deps[at].newer = newer;
            if let Some(shown) = self.files[id].shown.as_mut().and_then(|shown| shown.iter_mut().find(|other| other.file == dep.file)) {
                shown.newer = newer;
            }
        }
        self.explain(id);
        if self.files[id].is_double && self.files[id].deps.is_empty() {
            self.debug(depth, 'b', || tr_bytes!("Target '%s' is double-colon and has no prerequisites.", &name));
        }
        self.debug(depth, 'b', || tr_bytes!("Must remake target '%s'.", &name));
        self.files[id].flags.remade = true;
        if let Some(shown) = self.files[id].shown.take() {
            self.files[id].deps = shown;
        }
        if self.files[id].recipe.is_none() {
            let flags = self.files[id].flags;
            if flags.target || flags.phony {
                self.done(id, Status::Good);
                return Ok(());
            }
            return self.no_rule(id);
        }
        // What a search path found is made here, if that path is not kept.
        if !self.files[id].flags.kept && self.files[id].found.take().is_some() {
            self.files[id].flags.local = true;
        }
        // What is made from something that was only shown can only be shown, too.
        let shown = |dep: &Dep| self.files[dep.file].flags.pretended;
        if self.work.makefiles && !self.options.just_print && self.files[id].deps.iter().any(shown) {
            self.options.just_print = true;
        }
        self.launch(id)
    }

    fn no_rule(&mut self, id: FileId) -> Res<()> {
        self.files[id].status = Status::Failed;
        if self.is_optional() {
            self.work.stopping |= !self.options.keep_going;
            self.done(id, Status::Failed);
            return Ok(());
        }
        self.files[id].flags.refused = false;
        self.tell_trouble();
        let end = if self.options.keep_going { ".".into() } else { tr!(".  Stop.") };
        let (name, end) = (&self.files[id].name, end.as_bytes());
        let text = match self.files[id].parent {
            Some(parent) => {
                let parent = &self.files[parent].name;
                tr_bytes!("%sNo rule to make target '%s', needed by '%s'%s", b"*** ", name, parent, end)
            }
            None => tr_bytes!("%sNo rule to make target '%s'%s", b"*** ", name, end),
        };
        if !self.options.keep_going {
            self.say(&text);
            return Err(Stop(2));
        }
        self.say(&text);
        self.done(id, Status::Failed);
        Ok(())
    }

    /// The end of a file's update.
    pub fn done(&mut self, id: FileId, status: Status) {
        let started = self.files[id].flags.started;
        let depth = self.files[id].depth;
        let file = &mut self.files[id];
        file.status = status;
        file.state = State::Done;
        file.through = None;
        if status == Status::Good {
            if file.stamp == Stamp::Missing || file.flags.phony {
                file.stamp = Stamp::New;
                file.flags.absent = true;
            }
            if file.phase == 3 {
                self.debug(depth, 'b', || tr_bytes!("Successfully remade target file '%s'.", &self.files[id].name));
            }
        } else {
            if status == Status::Failed && self.options.keep_going && self.files[id].phase == 3 && !self.files[id].flags.given_up {
                self.debug(depth, 'b', || tr_bytes!("Failed to remake target file '%s'.", &self.files[id].name));
            }
            self.work.worst = self.work.worst.max(status);
            if !self.options.keep_going {
                self.work.stopping = true;
            }
        }
        // With -t, each of them is touched for itself.
        if started && self.files[id].phase == 3 && !self.options.touch {
            self.finish_peers(id, status);
        }
        self.wake(id);
    }

    /// The other targets of a recipe that has run are done too.
    fn finish_peers(&mut self, id: FileId, status: Status) {
        for at in 0..self.files[id].peers.len() {
            let peer = self.files[id].peers[at];
            if peer == id {
                continue;
            }
            let absent = if matches!(self.files[peer].state, State::Done | State::Open | State::Running) {
                self.files[peer].flags.phony || self.time_of(self.files[peer].path()).is_none()
            } else {
                self.after_recipe(peer, true);
                self.files[peer].flags.remade = true;
                self.files[peer].stamp == Stamp::New
            };
            let changed = match status {
                Status::Good => self.files[id].flags.changed,
                Status::Failed => self.time_of(self.files[id].path()).is_some_and(|time| self.files[id].stamp != Stamp::At(time)),
                Status::Question => false,
            };
            if self.files[id].flags.peered && changed && absent && !self.options.just_print {
                let line = self.files[id].broken;
                let place = self.files[id].recipe.as_ref().map(|recipe| recipe.place(line.unwrap_or_else(|| recipe.first_line())));
                self.say_at(place.as_ref(), &tr_bytes!("warning: pattern recipe did not update peer target '%s'.", &self.files[peer].name));
            }
            if self.files[peer].state == State::Fresh {
                self.files[peer].flags.started = true;
                self.done(peer, status);
            }
        }
    }

    /// Look at a file again after its recipe. If it is still not there, it counts as new, and so
    /// does one for which nothing ran.
    pub fn after_recipe(&mut self, id: FileId, ran: bool) {
        let before = self.stamp(id);
        self.files[id].stamp = Stamp::Unknown;
        if self.files[id].flags.phony || !ran {
            self.files[id].stamp = Stamp::New;
        } else if self.stamp(id) == Stamp::Missing {
            self.files[id].stamp = Stamp::New;
            self.files[id].flags.absent = true;
        }
        self.files[id].flags.changed = matches!(self.files[id].stamp, Stamp::At(_)) && before != self.files[id].stamp;
        if before == Stamp::Missing && !self.files[id].flags.phony {
            self.files[id].flags.made = true;
            self.work.made.push(id);
        }
    }

    /// All rules of a target with `::` go by what was there before the first of them ran, and by
    /// what the special targets say of it.
    fn begin_double(&mut self, id: FileId) {
        let stamp = self.stamp(id);
        for one in self.files[id].double.clone() {
            let file = &self.files[id];
            let (depth, parent, scope, found, flags) = (file.depth, file.parent, file.scope.clone(), file.found.clone(), file.flags);
            let file = &mut self.files[one];
            (file.depth, file.parent, file.scope, file.found, file.stamp) = (depth, parent, scope, found, stamp);
            let own = &mut file.flags;
            own.scoped = true;
            (own.phony, own.precious, own.silent, own.ignore) = (flags.phony, flags.precious, flags.silent, flags.ignore);
            (own.not_parallel, own.low_resolution, own.ahead, own.kept) = (flags.not_parallel, flags.low_resolution, flags.ahead, flags.kept);
        }
    }

    /// Go through the rules of a target with `::`, one after the other.
    fn each_double(&mut self, id: FileId) -> Res<Next> {
        self.work.back = false;
        let check = self.files[id].flags.check;
        while let Some(&one) = self.files[id].double.get(self.files[id].next) {
            match self.files[one].state {
                State::Done => {
                    self.files[id].next += 1;
                    if self.files[one].flags.given_up && self.files[id].depth == 0 {
                        // Each of its rules says so, before the next one begins.
                        self.say_not_remade(one);
                    }
                }
                State::Checked if check => self.files[id].next += 1,
                State::Open => break,
                State::Checked => {
                    self.reopen(one, self.files[id].depth, false);
                    return Ok(Next::Into(one));
                }
                State::Fresh => {
                    self.files[one].flags.check = check;
                    return Ok(Next::Into(one));
                }
                State::Waiting | State::Running => {
                    self.wait_on(id, one);
                    self.leave_waiting(id);
                    return Ok(Next::Leave);
                }
            }
        }
        let ones = self.files[id].double.iter().map(|&one| &self.files[one]);
        if ones.clone().any(|file| file.state == State::Checked) {
            let newest = ones.map(|file| file.through.unwrap_or(file.stamp)).max_by_key(|&stamp| rank(stamp));
            let file = &mut self.files[id];
            (file.state, file.through) = (State::Checked, newest);
            self.wake(id);
            return Ok(Next::Leave);
        }
        let status = ones.clone().map(|file| file.status).max().unwrap_or(Status::Good);
        let newest = ones.clone().map(|file| file.stamp).max_by_key(|&stamp| rank(stamp));
        let given_up = ones.clone().any(|file| file.flags.given_up) && !ones.clone().any(|file| file.status == Status::Failed && !file.flags.given_up);
        let started = ones.clone().any(|file| file.flags.started);
        let remade = ones.clone().any(|file| file.flags.remade);
        let absent = ones.clone().any(|file| file.flags.absent);
        let pretended = ones.clone().any(|file| file.flags.pretended);
        let found = ones.clone().find_map(|file| file.found.clone());
        let file = &mut self.files[id];
        file.stamp = newest.unwrap_or(Stamp::New);
        file.flags.given_up = given_up;
        (file.flags.started, file.flags.remade, file.flags.absent, file.flags.pretended) = (started, remade, absent, pretended);
        file.found = found;
        self.done(id, status);
        self.say_considered(id, self.files[id].depth);
        Ok(Next::Leave)
    }

    /// The variables of a target, which begins under the one that it is made for.
    fn scope(&mut self, id: FileId) {
        let parent = self.files[id].parent.and_then(|parent| self.files[parent].scope.clone());
        let name = self.files[id].name.clone();
        let own = std::mem::take(&mut self.files[id].own);
        let scope = self.scope_for(&name, &own, parent);
        self.files[id].own = own;
        self.files[id].scope = scope;
        self.files[id].flags.scoped = true;
    }

    /// Put together the prerequisites that the rules of a file give it.
    pub fn settle(&mut self, id: FileId) -> Res<()> {
        if std::mem::replace(&mut self.files[id].flags.settled, true) {
            return Ok(());
        }
        let items = self.files[id].items.clone();
        if items.iter().all(|item| matches!(item, Added::Deps(_))) {
            let mut deps = Vec::new();
            for item in items {
                if let Added::Deps(some) = item {
                    if deps.is_empty() {
                        deps = some;
                    } else {
                        deps.extend(some);
                    }
                }
            }
            self.files[id].deps = deps;
            return Ok(());
        }
        // What is known already comes first. Then each of the others sees that and what those
        // before it gave, and its own names go to the place of its rule.
        let known = items.iter().filter_map(|item| match item {
            Added::Deps(deps) => Some(deps),
            Added::Later { .. } => None,
        });
        self.files[id].deps = known.flatten().copied().collect();
        let mut at = 0;
        for item in &items {
            at += match item {
                Added::Deps(deps) => deps.len(),
                Added::Later { text, stem, place } => {
                    let part = self.expand_later(id, text, stem.as_ref(), place.clone())?;
                    let length = part.len();
                    self.files[id].deps.splice(at..at, part);
                    length
                }
            };
        }
        Ok(())
    }

    fn expand_later(&mut self, id: FileId, text: &Str, stem: Option<&Str>, place: Option<Place>) -> Res<Vec<Dep>> {
        let mut automatic = self.automatic_for(id);
        let mut filled = None;
        if let Some(stem) = stem {
            if self.files[id].stem.is_none() {
                automatic.star = stem.clone();
            }
            // The stem goes into the text before that is expanded.
            filled = Some(crate::reader::fill_first(text, stem));
        }
        let scope = self.files[id].scope.clone();
        self.frames.push(Frame::Target(Box::new(automatic), scope));
        let kept = std::mem::replace(&mut self.place, place);
        let expanded = self.expand(filled.as_deref().unwrap_or(text));
        self.place = kept;
        self.frames.pop();
        Ok(self.deps_of(&expanded?))
    }

    /// The prerequisites of `.EXTRA_PREREQS`, which no automatic variable shows.
    fn extra_deps(&mut self, id: FileId) -> Res<()> {
        let name = b".EXTRA_PREREQS";
        // The one of the target that this one is made for does not count.
        let outer = self.files[id].parent.and_then(|parent| self.files[parent].scope.as_ref());
        let own = self.files[id].scope.clone().filter(|scope| !outer.is_some_and(|outer| Rc::ptr_eq(outer, scope)));
        let scope = own.filter(|scope| scope.vars.iter().any(|(other, _)| **other == name[..]));
        if (scope.is_none() && !self.vars.contains_key(&name[..])) || !(self.files[id].flags.target || self.files[id].recipe.is_some()) {
            return Ok(());
        }
        let automatic = self.automatic_for(id);
        self.frames.push(Frame::Target(Box::new(automatic), scope));
        let text = self.expand_name(name);
        self.frames.pop();
        let mut deps = self.deps_of(&text?);
        deps.retain(|dep| dep.file != id);
        deps.iter_mut().for_each(|dep| dep.hidden = true);
        self.files[id].deps.extend(deps);
        Ok(())
    }

    /// The automatic variables of a target.
    pub fn automatic_for(&self, id: FileId) -> Automatic {
        let file = &self.files[id];
        let path = file.path();
        let empty: Str = Rc::from(&b""[..]);
        let (at, percent) = match crate::archive::parts(path) {
            Some((library, member)) => (Str::from(library), Str::from(member)),
            None => (path.clone(), empty.clone()),
        };
        let star = match &file.stem {
            Some(stem) => stem.clone(),
            None => self.plain_stem(if percent.is_empty() { &file.name } else { &percent }),
        };
        let mut first = file.deps.iter().filter(|dep| !dep.hidden && !dep.order);
        let less = match first.next() {
            _ if file.flags.by_default => at.clone(),
            Some(dep) => self.files[dep.file].path().clone(),
            None => empty,
        };
        Automatic { file: Some(id), at, percent, star, less, ..Automatic::default() }
    }

    /// When the file changed last. This looks once, and again only after its recipe.
    pub fn stamp(&mut self, id: FileId) -> Stamp {
        let known = self.files[id].stamp;
        if known != Stamp::Unknown {
            return known;
        }
        let stamp = if self.files[id].flags.phony { Stamp::Missing } else { self.look(id) };
        self.files[id].stamp = stamp;
        stamp
    }

    fn look(&mut self, id: FileId) -> Stamp {
        let name = self.files[id].path().clone();
        if crate::archive::parts(&name).is_some() {
            self.files[id].flags.low_resolution = true;
            return self.member(&name).map_or(Stamp::Missing, Stamp::At);
        }
        let mut time = self.time_of(&name);
        if time.is_none() && !self.files[id].flags.local {
            let found = if name.starts_with(b"-l") { self.library(&name) } else { self.search_paths(&name) };
            if let Some((found, kept)) = found {
                time = self.time_of(&found);
                if time.is_some() {
                    self.files[id].found = Some(found);
                    self.files[id].flags.kept = kept;
                }
            }
        }
        match time {
            Some(time) => {
                self.check_clock(id, time);
                Stamp::At(time)
            }
            None => Stamp::Missing,
        }
    }

    fn time_of(&self, name: &[u8]) -> Option<Time> {
        changed(name, self.options.links).ok().flatten()
    }

    fn member(&mut self, name: &[u8]) -> Option<Time> {
        let (library, member) = crate::archive::parts(name)?;
        let round = self.work.started;
        if !self.work.archives.get(library).is_some_and(|known| known.0 == round) {
            let members = crate::archive::members(library).ok().flatten();
            self.work.archives.insert(library.into(), (round, members));
        }
        let (_, members) = self.work.archives.get(library)?;
        let base = crate::text::split_directory(member).1;
        // ar writes no time unless it is told to, and what has none counts as missing.
        members.as_ref()?.get(base).copied().filter(|&time| time > 0)
    }

    /// A file from the future will look new for ever, which is worth a word.
    fn check_clock(&mut self, id: FileId, time: Time) {
        if time <= self.work.clock {
            return;
        }
        self.work.clock = now();
        let ahead = time.saturating_sub(self.work.clock);
        // The clock of the file system runs a little behind the one of the program.
        if ahead <= 0 || std::mem::replace(&mut self.files[id].flags.ahead, true) {
            return;
        }
        let seconds = ahead as f64 / 1e9;
        let shown = if seconds >= 99.5 { format!("{}", seconds as u64) } else { two_digits(seconds) };
        let shown = if (99.5..100.0).contains(&seconds) { "1e+02".to_owned() } else { shown };
        let text = tr_bytes!("Warning: File '%s' has modification time %s s in the future", self.files[id].path(), shown);
        self.say(&text);
        self.work.skewed = true;
    }

    /// Remove the files in between that this run made.
    pub fn remove_intermediates(&mut self) {
        let mut said = false;
        let mut names = Vec::new();
        for id in std::mem::take(&mut self.work.made) {
            let file = &self.files[id];
            let flags = file.flags;
            // A makefile that was just made is about to be read.
            let kept = flags.secondary || flags.precious || flags.goal || flags.makefile || flags.not_intermediate;
            if !flags.intermediate || kept || self.options.question || self.options.touch {
                continue;
            }
            if !self.options.just_print {
                match remove(&file.name, Maker::Between) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(error) => {
                        let text = [b"unlink: ", &file.name[..], b": ", crate::functions::reason_of(&error).as_bytes()].concat();
                        self.say(&text);
                        continue;
                    }
                }
            }
            if !std::mem::replace(&mut said, true) {
                self.debug(0, 'b', || tr_bytes!("Removing intermediate files..."));
            }
            names.push(self.files[id].name.clone());
        }
        if !names.is_empty() && !self.is_silent() {
            let mut line = b"rm".to_vec();
            for name in names {
                line.push(b' ');
                line.extend_from_slice(&name);
            }
            line.push(b'\n');
            self.out.write(&line);
        }
    }

    /// Whether the recipes are not shown.
    pub fn is_silent(&self) -> bool {
        self.options.silent
    }
}

/// A number below 100 with two digits that count, as `%.2g` has it.
fn two_digits(number: f64) -> String {
    if number >= 9.95 {
        return format!("{number:.0}");
    }
    let mut digits = 1;
    let mut limit = 0.995;
    while number < limit && digits < 12 {
        digits += 1;
        limit /= 10.0;
    }
    if digits > 5 {
        let text = format!("{number:.1e}");
        return match text.split_once("e-") {
            Some((head, tail)) => format!("{}e-{tail:0>2}", head.trim_end_matches(".0")),
            None => text,
        };
    }
    let text = format!("{number:.digits$}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_goal_that_nothing_finishes_is_no_success() {
        let mut make = Make::new(b"make");
        let (goal, other) = (make.file(b"goal"), make.file(b"other"));
        for (id, needed) in [(goal, other), (other, goal)] {
            make.files[id].phase = 1;
            make.wait_on(id, needed);
            make.leave_waiting(id);
        }
        assert!(matches!(make.update_goals(&[goal]), Ok(Status::Failed)));
    }

    #[test]
    fn a_short_time_has_two_digits() {
        for (number, text) in [(2.04, "2"), (30.2, "30"), (0.051, "0.051"), (1.26, "1.3"), (0.000_012, "1.2e-05")] {
            assert_eq!(two_digits(number), text);
        }
    }
}
