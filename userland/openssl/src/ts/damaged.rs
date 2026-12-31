//! Requests and answers that are damaged: none ends the program, runs on, or takes much memory.
use super::{
    super::damaged::of,
    data::{first, Answer, Request, Token},
};
use bu_damage::run;

#[test]
fn damaged_stamps() {
    let good = of(
        include_str!("../../suite/fixtures/stamps.json"),
        &[
            "query.tsq",
            "full.tsq",
            "reply.tsr",
            "full.tsr",
            "token.der",
            "no.tsr",
        ],
    );
    run("time stamps", 400, 1 << 20, &good, |raw| {
        if let Some(own) = first(raw).and_then(Request::read) {
            own.show();
            assert!(Request::read(&own.der()).is_some());
        }
        if let Some(own) = first(raw).and_then(Answer::read) {
            own.show();
            own.status.line();
        }
        if let Some(own) = first(raw).and_then(Token::read) {
            own.granted();
            own.stamp.der();
        }
    });
}
