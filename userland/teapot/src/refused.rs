//! The directives of the documentation that are not done, so that whoever writes one learns
//! that it is not a mistake of theirs.
#[rustfmt::skip]
pub const DIRECTIVES: &[&str] = &[
    "accept_mutex_delay", "aio_write", "ancient_browser", "ancient_browser_value", "auth_delay",
    "charset_map", "connection_pool_size", "debug_connection", "debug_points", "directio_alignment",
    "env", "fastcgi_allow_upstream", "fastcgi_bind_dynamic", "fastcgi_cache_purge",
    "fastcgi_request_dynamic", "fastcgi_socket_rcvbuf", "fastcgi_socket_sndbuf",
    "fastcgi_store_access", "flv", "grpc_allow_upstream", "grpc_bind_dynamic",
    "grpc_request_dynamic", "grpc_socket_rcvbuf", "grpc_socket_sndbuf",
    "grpc_ssl_certificate_cache", "grpc_ssl_conf_command", "grpc_ssl_key_log", "http2_pool_size",
    "http2_streams_index_size", "http3", "http3_hq", "http3_max_concurrent_streams",
    "http3_stream_buffer_size", "least_time", "load_module", "memcached_allow_upstream",
    "memcached_bind", "memcached_bind_dynamic", "memcached_buffer_size",
    "memcached_connect_timeout", "memcached_gzip_flag", "memcached_next_upstream",
    "memcached_next_upstream_timeout", "memcached_next_upstream_tries", "memcached_pass",
    "memcached_read_timeout", "memcached_send_timeout", "memcached_socket_keepalive",
    "modern_browser", "modern_browser_value", "mp4", "mp4_buffer_size", "mp4_limit_rate",
    "mp4_limit_rate_after", "mp4_max_buffer_size", "mp4_start_key_frame", "msie_refresh", "ntlm",
    "open_file_cache_errors", "open_file_cache_min_uses", "open_file_cache_valid", "output_buffers",
    "override_charset", "postpone_output", "proxy_allow_upstream", "proxy_bind_dynamic",
    "proxy_cache_purge", "proxy_pass_trailers", "proxy_request_dynamic", "proxy_socket_rcvbuf",
    "proxy_socket_sndbuf", "proxy_ssl_certificate_cache", "proxy_ssl_conf_command",
    "proxy_ssl_key_log", "proxy_store_access", "queue", "quic_active_connection_id_limit",
    "quic_bpf", "quic_gso", "quic_host_key", "quic_retry", "read_ahead", "request_pool_size",
    "scgi_allow_upstream", "scgi_bind_dynamic", "scgi_cache_purge", "scgi_request_dynamic",
    "scgi_socket_rcvbuf", "scgi_socket_sndbuf", "scgi_store_access", "send_lowat", "source_charset",
    "ssi", "ssi_last_modified", "ssi_min_file_chunk", "ssi_silent_errors", "ssi_types",
    "ssi_value_length", "ssl", "ssl_certificate_cache", "ssl_certificate_compression",
    "ssl_client_certificate", "ssl_conf_command", "ssl_crl", "ssl_ech_file", "ssl_engine",
    "ssl_key_log", "ssl_ocsp", "ssl_ocsp_cache", "ssl_ocsp_responder", "ssl_stapling_responder",
    "ssl_trusted_certificate", "ssl_verify_depth", "state", "sticky",
    "subrequest_output_buffer_size", "thread_pool", "timer_resolution", "uwsgi_allow_upstream",
    "uwsgi_bind_dynamic", "uwsgi_cache_purge", "uwsgi_request_dynamic", "uwsgi_socket_rcvbuf",
    "uwsgi_socket_sndbuf", "uwsgi_ssl_certificate_cache", "uwsgi_ssl_conf_command",
    "uwsgi_ssl_key_log", "uwsgi_store_access", "uwsgi_string", "worker_aio_requests",
];

#[test]
fn the_search_finds_them() {
    assert!(DIRECTIVES.is_sorted());
}
