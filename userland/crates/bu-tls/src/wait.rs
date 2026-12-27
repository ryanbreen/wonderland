//! What lets one handshake serve a stream that blocks and one that does not: it is a future that
//! is pending while the stream has nothing to read.
use std::{
    future::{poll_fn, Future},
    io::{self, ErrorKind, Read},
    pin::pin,
    task::{Context, Poll, Waker},
};

/// Drive a future whose stream blocks. One that would have to wait even so has run out of the
/// time that its owner gave it.
pub(super) fn now<T>(future: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    let mut context = Context::from_waker(Waker::noop());
    match pin!(future).poll(&mut context) {
        Poll::Ready(result) => result,
        Poll::Pending => Err(ErrorKind::WouldBlock.into()),
    }
}
/// Fill all of `out`, and wait whenever nothing is there.
pub(super) async fn fill(r: &mut impl Read, out: &mut [u8]) -> io::Result<()> {
    let mut at = 0;
    poll_fn(|_| {
        while at < out.len() {
            match r.read(&mut out[at..]) {
                Ok(0) => {
                    let text = "failed to fill whole buffer";
                    return Poll::Ready(Err(io::Error::new(ErrorKind::UnexpectedEof, text)));
                }
                Ok(count) => at += count,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => return Poll::Pending,
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
        Poll::Ready(Ok(()))
    })
    .await
}
