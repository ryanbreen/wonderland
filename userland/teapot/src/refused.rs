//! The directives of the documentation that are not done, so that whoever writes one learns
//! that it is not a mistake of theirs.
#[rustfmt::skip]
pub const DIRECTIVES: &[&str] = &[
    "ancient_browser", "ancient_browser_value", "flv", "grpc_ssl_conf_command",
    "http3", "http3_hq", "http3_max_concurrent_streams", "http3_stream_buffer_size",
    "modern_browser", "modern_browser_value", "mp4", "mp4_buffer_size", "mp4_max_buffer_size",
    "mp4_start_key_frame", "proxy_ssl_conf_command", "quic_active_connection_id_limit", "quic_bpf",
    "quic_gso", "quic_host_key", "quic_retry", "ssl_client_certificate", "ssl_conf_command",
    "ssl_crl", "ssl_ocsp", "ssl_ocsp_cache", "ssl_ocsp_responder", "ssl_stapling_responder",
    "ssl_trusted_certificate", "ssl_verify_depth", "uwsgi_ssl_conf_command",
];

#[test]
fn the_search_finds_them() {
    assert!(DIRECTIVES.is_sorted());
}
