//! POSIXMQ: the message queues of mq_overview(7), a message for each block.
use super::{
    address::{owners, Address, Cleanup, Kind, Use},
    channel::{End, Reader, Shut, Way, Writer},
    log::*,
    options::Options,
    socket::{accept, retrying},
    Context,
};
use bu_sys::posix_ipc::{self, Making, Named, Queue};
use std::{
    fs::File,
    io,
    os::{fd::AsFd, unix::fs::fchown},
    rc::Rc,
};

pub(super) fn remove(name: &[u8]) {
    let _ = posix_ipc::remove(Named::Queue, name);
}

/// The limits of a new queue. A record holds both, so where an option names only one, the other is
/// the system's own.
fn limits(o: &Options) -> Option<(i64, i64)> {
    let usual = |name: &str, other: i64| {
        let text = std::fs::read(format!("/proc/sys/fs/mqueue/{name}")).ok();
        let number = text.and_then(|t| super::options::integer(t.trim_ascii()));
        number.unwrap_or(other)
    };
    match (o.number("posixmq-maxmsg"), o.number("posixmq-msgsize")) {
        (None, None) => None,
        (messages, size) => Some((
            messages.unwrap_or_else(|| usual("msg_default", 10)),
            size.unwrap_or_else(|| usual("msgsize_default", 8192)),
        )),
    }
}

/// What happens to a queue that is there already, once and before anything else.
fn prepare(a: &Address) -> Result<()> {
    let (o, name) = (&a.options, &a.words[0]);
    if o.on("unlink-early") || o.on("unlink") {
        remove(name);
    }
    if o.on("posixmq-flush") {
        // Only as many as there are now, for others may go on sending.
        match Queue::open(name, true, false, None) {
            Ok(old) => {
                let (size, count) = old.state()?;
                let mut buffer = vec![0; size];
                for _ in 0..count {
                    if old.receive(&mut buffer).is_err() {
                        break;
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(failure(a, &e)),
        }
    }
    Ok(())
}

fn queue(a: &Address, reads: bool, writes: bool) -> Result<Queue> {
    let (o, name) = (&a.options, &a.words[0]);
    let making = Making {
        mode: o.number("mode").map_or(0o666, |mode| mode as u32),
        is_new: o.on("excl"),
        limits: limits(o),
    };
    let making = Some(making).filter(|_| o.number("creat") != Some(0));
    let queue = Queue::open(name, reads, writes, making).map_err(|e| failure(a, &e))?;
    let (user, group) = owners(o)?;
    if user.is_some() || group.is_some() {
        fchown(File::from(queue.as_fd().try_clone_to_owned()?), user, group)?;
    }
    Ok(queue)
}
fn failure(a: &Address, e: &io::Error) -> Failure {
    let reason = bu_inet::reason(e);
    fail(format!("{}: mq_open(\"{}\"): {reason}", a.name, show(&a.words[0])))
}

pub(super) fn open(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    let (reads, writes) = match a.kind {
        Kind::Queue => (way.reading, way.writing),
        Kind::QueueSend => (false, true),
        _ => (true, false),
    };
    if (way.reading && !reads) || (way.writing && !writes) {
        let mode = match (way.reading, way.writing) {
            (true, true) => "read-write",
            (true, _) => "read-only",
            _ => "write-only",
        };
        let only = if reads { "read-only" } else { "write-only" };
        let text = format!("address is opened in {mode} mode but only supports {only}");
        if !(way.reading && reads || way.writing && writes) {
            return Err(fail(text));
        }
        ctx.log.say(Warning, text);
    }
    let priority = o.number("posixmq-priority");
    if priority.is_some() && !writes {
        // It shows only once a message has left the queue, and then nobody else can get it.
        return Err(fail(format!(
            "option \"posixmq-priority\": {} takes messages of every priority",
            a.name
        )));
    }
    let priority = u32::try_from(priority.unwrap_or(0))
        .map_err(|_| fail("option \"posixmq-priority\": a priority is not below 0"))?;
    // The process that goes on for others removes the queue, and theirs do not.
    let mut is_marked = !o.on("unlink-close");
    let mut mark = |ctx: &mut Context| {
        if !std::mem::replace(&mut is_marked, true) {
            ctx.cleanups.push(Cleanup::Queue(a.words[0].clone()));
        }
    };
    prepare(a)?;
    let mut one = None;
    let queue = if a.kind == Kind::QueueReceive {
        // Fork goes on from each message, and not from opening the queue.
        let queue = super::socket::trying(ctx, o, || queue(a, reads, writes))?;
        mark(ctx);
        // The system refuses a block that is too small for the queue, and keeps the message.
        let mut buffer = vec![0; ctx.block];
        let mut next = |_: &mut Context| match queue.receive(&mut buffer) {
            Ok(size) => Ok(Some(buffer[..size].to_vec())),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(fail(format!("mq_receive(): {}", bu_inet::reason(&e)))),
        };
        one = Some(if o.on("nonblock") && !o.on("fork") {
            next(ctx)?.unwrap_or_default()
        } else {
            let here = format!("queue \"{}\"", show(&a.words[0]));
            accept(ctx, a, queue.as_fd(), &here, next)?
        });
        queue
    } else {
        retrying(ctx, a, |ctx| queue(a, reads, writes).inspect(|_| mark(ctx)))?
    };
    let queue = Rc::new(queue);
    let mut end = End::default();
    if way.reading {
        let mut reader = Reader::new(Way::Queue(Rc::clone(&queue), 0));
        (reader.once, reader.first) = (one.is_some(), one);
        end.reader = Some(reader);
    }
    if way.writing {
        end.writer = Some(Writer::new(Way::Queue(queue, priority), Shut::Nothing));
    }
    Ok(end)
}
