//! Wonderland's network fixtures: servers that answer the same way
//! on each run and listen only on the address they are given.
//!
//! `fixture` serves a fixture directory (HTTP, FTP, TFTP, telnet, DNS,
//! whois, and raw TCP for nc) for the integration batteries and for
//! fixtured(1). `peer` holds the scripted per-case peers that the network
//! client suites use in breplay, in bcapture, and in btest, the runner in the
//! Breenix repository. `acme` is an authority that waxseal asks for certificates. `relay` is a
//! bad network for QUIC.
#![forbid(unsafe_code)]
pub mod acme;
mod dns;
pub mod fixture;
mod ftp;
mod http;
pub mod peer;
pub mod relay;
mod tftp;
