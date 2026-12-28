//! The directives of the documentation that are not done, so that whoever writes one learns
//! that it is not a mistake of theirs.
#[rustfmt::skip]
pub const DIRECTIVES: &[&str] = &[
    "ancient_browser", "ancient_browser_value", "flv", "modern_browser", "modern_browser_value", "mp4",
    "mp4_buffer_size", "mp4_max_buffer_size", "mp4_start_key_frame",
    "ssl_ocsp", "ssl_ocsp_cache", "ssl_ocsp_responder", "ssl_stapling_responder",
];

#[test]
fn the_search_finds_them() {
    assert!(DIRECTIVES.is_sorted());
}
