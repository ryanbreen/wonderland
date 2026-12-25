//! Threads that take jobs as they get free, and results in the order of the
//! jobs. Handing out a round of jobs and waiting for all of them would leave
//! most threads idle at the end of each round.
use super::*;
use std::{
    collections::BTreeMap,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex, PoisonError,
    },
    thread::{Builder, Scope},
};

pub struct Pool<'scope, 'env, J, R> {
    scope: &'scope Scope<'scope, 'env>,
    run: &'env (dyn Fn(J) -> R + Sync),
    threads: usize,
    most: usize,
    send: Sender<(u64, J)>,
    jobs: Arc<Mutex<Receiver<(u64, J)>>>,
    done: Sender<(u64, Option<R>)>,
    results: Receiver<(u64, Option<R>)>,
    /// Results whose turn has not come.
    early: BTreeMap<u64, Option<R>>,
    sent: u64,
    taken: u64,
}
impl<'scope, 'env, J: Send + 'scope, R: Send + 'scope> Pool<'scope, 'env, J, R> {
    /// Start up to `most` threads in `scope`, each when there is work for it.
    pub fn new(
        scope: &'scope Scope<'scope, 'env>,
        most: usize,
        run: &'env (dyn Fn(J) -> R + Sync),
    ) -> Self {
        let (send, jobs) = channel();
        let (done, results) = channel();
        Self {
            scope,
            run,
            threads: 0,
            most,
            send,
            jobs: Arc::new(Mutex::new(jobs)),
            done,
            results,
            early: BTreeMap::new(),
            sent: 0,
            taken: 0,
        }
    }
    /// The jobs whose results nobody has taken.
    pub fn waiting(&self) -> usize {
        (self.sent - self.taken) as usize
    }
    pub fn submit(&mut self, job: J) -> io::Result<()> {
        if self.threads < self.most && self.threads <= self.waiting() {
            let (run, jobs, done) = (self.run, self.jobs.clone(), self.done.clone());
            Builder::new().spawn_scoped(self.scope, move || loop {
                let next = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
                let Ok((number, job)) = next else { return };
                let result = catch_unwind(AssertUnwindSafe(|| run(job))).ok();
                if done.send((number, result)).is_err() {
                    return;
                }
            })?;
            self.threads += 1;
        }
        // This end keeps the receiver, so nothing can be lost.
        let _ = self.send.send((self.sent, job));
        self.sent += 1;
        Ok(())
    }
    /// Wait for the result of the oldest job. None if there is no job.
    pub fn next(&mut self) -> io::Result<Option<R>> {
        if self.waiting() == 0 {
            return Ok(None);
        }
        let failed = || error("Worker thread failed");
        loop {
            if let Some(result) = self.early.remove(&self.taken) {
                self.taken += 1;
                return result.ok_or_else(failed).map(Some);
            }
            let (number, result) = self.results.recv().map_err(|_| failed())?;
            self.early.insert(number, result);
        }
    }
}
