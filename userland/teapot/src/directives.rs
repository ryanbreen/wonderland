//! Each directive: where it may stand, how many words it takes, and what it does.
mod answers;
mod cache;
mod charset;
mod client;
mod files;
mod logs;
pub mod mail;
mod pictures;
mod process;
mod program;
pub mod proxy;
pub mod stream;
mod styles;
mod userid;

use crate::{
    callers::Demand,
    commands,
    conf::{place::*, *},
    lex::{End, Source},
    limits::{Requests, Use},
    listen,
    log::failure,
    names::{self, ServerNames},
    outward::Named,
    quic::Seed,
    read::{duplicate, invalid, Fault, Outcome, Reader, ServerName},
    sessions::Declared,
    tls::Cache,
    units,
    upstream::Way,
    value::{self, target, variable_name, Pattern, Value},
};
use bu_sys::accounts;
use bu_tls::{server::Asks, Version};
pub use charset::check as check_charsets;
pub use process::check_pools;
use std::{ffi::OsStr, net::IpAddr, os::unix::ffi::OsStrExt, rc::Rc, time::Duration};

pub use proxy::local_address;
type Words<'a> = &'a [Vec<u8>];
/// Where a value of the settings goes.
type Slot<T> = fn(&mut Said) -> &mut Option<T>;

pub enum Does {
    Block(fn(&mut Reader<'_>, &mut Source, Words<'_>) -> Outcome),
    Simple(fn(&mut Reader<'_>, &Source, Words<'_>) -> Outcome),
    Flag(Slot<bool>),
    Bytes(Slot<usize>),
    Number(Slot<usize>),
    Time(Slot<Duration>),
    /// One of each kind of other server.
    Shared(fn(&mut Reader<'_>, &Source, Words<'_>, &Of<'_>) -> Outcome),
    /// One without an effect that anybody could see.
    Nothing,
}
pub struct Directive {
    pub name: &'static str,
    pub places: u16,
    pub least: usize,
    pub most: usize,
    pub does: Does,
}

const ANY: usize = usize::MAX;
const TOP: u16 = HTTP | SERVER;
const ALL_PLACES: u16 = HTTP | SERVER | LOCATION;
const WITH_IF: u16 = ALL_PLACES | IF;
/// A stream block and its servers.
const STREAMS: u16 = STREAM | STREAM_SERVER;
const MAILS: u16 = MAIL | MAIL_SERVER;
const OTHERS: u16 = STREAMS | MAILS;
const STEPS: u16 = SERVER | LOCATION | SERVER_IF | IF;

macro_rules! table {
    ($table:ident $($name:literal $places:expr, $least:literal..$most:expr, $does:expr;)*) => {
        const $table: &[Directive] = &[$(Directive {
            name: $name,
            places: $places,
            least: $least,
            most: $most,
            does: $does,
        }),*];
    };
}
use Does::{Block, Bytes, Flag, Nothing, Number, Shared, Simple, Time};
table! {
    ALL
    // The top.
    "daemon" MAIN, 1..1, Simple(|r, _, w| main_flag(&mut r.main.daemon, "daemon", w));
    "master_process" MAIN, 1..1, Simple(|r, _, w| main_flag(&mut r.main.master, "master_process", w));
    "worker_processes" MAIN, 1..1, Simple(worker_processes);
    "worker_cpu_affinity" MAIN, 1..ANY, Simple(worker_cpu_affinity);
    "worker_priority" MAIN, 1..1, Simple(worker_priority);
    "worker_rlimit_nofile" MAIN, 1..1, Simple(worker_files);
    "worker_rlimit_core" MAIN, 1..1, Simple(worker_core);
    "worker_shutdown_timeout" MAIN, 1..1, Simple(shutdown_timeout);
    "working_directory" MAIN, 1..1, Simple(working_directory);
    "pid" MAIN, 1..1, Simple(pid);
    "user" MAIN, 1..2, Simple(user);
    "error_log" MAIN | ALL_PLACES | OTHERS, 1..ANY, Simple(logs::error_log);
    // The original uses the file of this one only where a processor lacks what it needs.
    "lock_file" MAIN, 1..1, Nothing;
    // Patterns and libraries here have nothing to turn on, and no debugger waits.
    "pcre_jit" MAIN, 1..1, Simple(|r, _, w| process::once(r, "pcre_jit", w, |w| flag("pcre_jit", w).map(drop)));
    "debug_points" MAIN, 1..1, Simple(|r, _, w| process::once(r, "debug_points", w, |w| {
        choice(w, &[("stop", ()), ("abort", ())])
    }));
    "env" MAIN, 1..1, Nothing;
    "timer_resolution" MAIN, 1..1, Simple(|r, _, w| process::once(r, "timer_resolution", w, |w| {
        units::time(w).map(drop).ok_or_else(|| invalid("timer_resolution"))
    }));
    "load_module" MAIN, 1..1, Simple(process::load_module);
    "ssl_engine" MAIN, 1..1, Simple(process::ssl_engine);
    "events" MAIN, 0..0, Block(|r, s, _| r.events(s));
    "http" MAIN, 0..0, Block(|r, s, _| r.http(s));
    "worker_connections" EVENTS, 1..1, Simple(worker_connections);
    "multi_accept" EVENTS, 1..1, Simple(|r, _, w| main_flag(&mut r.main.multi_accept, "multi_accept", w));
    // The system wakes one worker for each connection, so that none has to wait for its turn.
    "accept_mutex" EVENTS, 1..1, Simple(|r, _, w| process::once(r, "accept_mutex", w, |w| {
        flag("accept_mutex", w).map(drop)
    }));
    "accept_mutex_delay" EVENTS, 1..1, Simple(|r, _, w| process::once(r, "accept_mutex_delay", w, |w| {
        units::time(w).map(drop).ok_or_else(|| invalid("accept_mutex_delay"))
    }));
    "worker_aio_requests" EVENTS, 1..1, Simple(|r, _, w| process::once(r, "worker_aio_requests", w, |w| {
        proxy::number("worker_aio_requests", w).map(drop)
    }));
    "debug_connection" EVENTS, 1..1, Simple(process::debug_connection);
    "use" EVENTS, 1..1, Simple(method);

    // Servers and locations.
    "server" HTTP | STREAM | MAIL, 0..0, Block(|r, s, _| r.server(s));
    "listen" SERVER | STREAM_SERVER | MAIL_SERVER, 1..ANY, Simple(listen);
    "server_name" SERVER | STREAM_SERVER, 1..ANY, Simple(server_name);
    "location" SERVER | LOCATION, 1..2, Block(location);
    "limit_except" LOCATION, 1..ANY, Block(limit_except);
    "root" WITH_IF, 1..1, Simple(|r, _, w| root(r, w, false));
    "alias" LOCATION, 1..1, Simple(|r, _, w| root(r, w, true));
    "internal" LOCATION, 0..0, Simple(internal);
    "try_files" SERVER | LOCATION, 2..ANY, Simple(try_files);
    "index" ALL_PLACES, 1..ANY, Simple(index);
    "types" ALL_PLACES, 0..0, Block(types);
    "default_type" ALL_PLACES, 1..1, Simple(default_type);
    "error_page" WITH_IF, 2..ANY, Simple(error_page);
    "satisfy" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let any = choice(&w[0], &[("all", false), ("any", true)])?;
        put(&mut r.said().satisfy_any, "satisfy", any)
    });
    "allow" ALL_PLACES | LIMIT | STREAMS, 1..1, Simple(|r, s, w| rule(r, s, &w[0], true));
    "deny" ALL_PLACES | LIMIT | STREAMS, 1..1, Simple(|r, s, w| rule(r, s, &w[0], false));
    "set_real_ip_from" ALL_PLACES | OTHERS, 1..1, Simple(client::set_real_ip_from);
    "real_ip_header" ALL_PLACES, 1..1, Simple(client::real_ip_header);
    "real_ip_recursive" ALL_PLACES, 1..1, Flag(|s| &mut s.real_ip_recursive);
    "valid_referers" SERVER | LOCATION, 1..ANY, Simple(client::valid_referers);
    "referer_hash_max_size" SERVER | LOCATION, 1..1, Simple(|_, _, w| table_size("referer_hash_max_size", w));
    "referer_hash_bucket_size" SERVER | LOCATION, 1..1, Simple(|_, _, w| table_size("referer_hash_bucket_size", w));
    "geo" HTTP | STREAM, 1..2, Block(client::geo);
    "stub_status" SERVER | LOCATION, 0..1, Simple(|r, _, _| answers::makes(r, Maker::Tally));
    "secure_link" ALL_PLACES, 1..1, Simple(|r, _, w| {
        answers::link(r, "secure_link", w, |s| &mut s.secure_link)
    });
    "secure_link_md5" ALL_PLACES, 1..1, Simple(|r, _, w| {
        answers::link(r, "secure_link_md5", w, |s| &mut s.secure_link_md5)
    });
    "secure_link_secret" ALL_PLACES, 1..1, Simple(answers::link_word);
    "split_clients" HTTP | STREAM, 2..2, Block(answers::split_clients);
    "auth_basic" ALL_PLACES | LIMIT, 1..1, Simple(auth_basic);
    "auth_basic_user_file" ALL_PLACES | LIMIT, 1..1, Simple(|r, _, w| {
        let path = r.path_value(&w[0], true)?;
        put(&mut r.said().auth_basic_user_file, "auth_basic_user_file", Some(path))
    });
    "auth_delay" ALL_PLACES, 1..1, Time(|s| &mut s.auth_delay);
    "auth_request" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let path = (w[0] != b"off").then(|| Rc::new(w[0].clone()));
        put(&mut r.said().auth_request, "auth_request", path)
    });
    "auth_request_set" ALL_PLACES, 2..2, Simple(|r, _, w| {
        let name = variable_name(&w[0])?;
        let to = target(name, &mut r.names)?;
        let value = Value::parse(&w[1], &mut r.names)?;
        proxy::push(&mut r.said().auth_request_set, (to, value))
    });
    "mirror" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let slot = &mut r.said().mirror;
        let is_off = w[0] == b"off";
        match slot {
            Some(paths) if is_off || paths.is_empty() => Err(duplicate("mirror").into()),
            None if is_off => {
                *slot = Some(Rc::default());
                Ok(())
            }
            slot => proxy::push(slot, w[0].clone()),
        }
    });
    "mirror_request_body" ALL_PLACES, 1..1, Flag(|s| &mut s.mirror_request_body);
    "add_before_body" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().add_before_body, "add_before_body", Rc::new(w[0].clone()))
    });
    "add_after_body" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().add_after_body, "add_after_body", Rc::new(w[0].clone()))
    });
    "addition_types" ALL_PLACES, 1..ANY, Simple(|r, s, w| {
        kinds(r, s, w, |s| &mut s.addition_types)
    });
    "userid" ALL_PLACES, 1..1, Simple(userid::userid);
    "userid_name" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().userid_name, "userid_name", Rc::new(w[0].clone()))
    });
    "userid_domain" ALL_PLACES, 1..1, Simple(|r, _, w| {
        userid::or_none(r, "userid_domain", w, |s| &mut s.userid_domain)
    });
    "userid_path" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().userid_path, "userid_path", Rc::new(w[0].clone()))
    });
    "userid_p3p" ALL_PLACES, 1..1, Simple(|r, _, w| {
        userid::or_none(r, "userid_p3p", w, |s| &mut s.userid_p3p)
    });
    "userid_expires" ALL_PLACES, 1..1, Simple(userid::expires);
    "userid_mark" ALL_PLACES, 1..1, Simple(userid::mark);
    "userid_service" ALL_PLACES, 1..1, Simple(|r, _, w| {
        // The original keeps 32 bits of it as well.
        let number = proxy::number("userid_service", &w[0])? as u32;
        put(&mut r.said().userid_service, "userid_service", Some(number))
    });
    "userid_flags" ALL_PLACES, 1..3, Simple(userid::flags);
    "slice" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let size = units::size(&w[0]).ok_or(invalid("slice"))?;
        put(&mut r.said().slice, "slice", size)
    });

    // Requests, connections, and their limits.
    "absolute_redirect" ALL_PLACES, 1..1, Flag(|s| &mut s.absolute_redirect);
    "port_in_redirect" ALL_PLACES, 1..1, Flag(|s| &mut s.port_in_redirect);
    "server_name_in_redirect" ALL_PLACES, 1..1, Flag(|s| &mut s.server_name_in_redirect);
    "chunked_transfer_encoding" ALL_PLACES, 1..1, Flag(|s| &mut s.chunked_transfer_encoding);
    "client_body_timeout" ALL_PLACES, 1..1, Time(|s| &mut s.client_body_timeout);
    "client_header_timeout" TOP, 1..1, Time(|s| &mut s.client_header_timeout);
    "client_header_buffer_size" TOP, 1..1, Bytes(|s| &mut s.client_header_buffer_size);
    "large_client_header_buffers" TOP, 2..2, Simple(|r, _, w| {
        let buffers = buffers("large_client_header_buffers", w)?;
        put(&mut r.said().large_client_header_buffers, "large_client_header_buffers", buffers)
    });
    "client_max_body_size" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let size = units::offset(&w[0]).ok_or(invalid("client_max_body_size"))?;
        put(&mut r.said().client_max_body_size, "client_max_body_size", size)
    });
    "client_body_buffer_size" ALL_PLACES, 1..1, Bytes(|s| &mut s.client_body_buffer_size);
    "client_body_temp_path" ALL_PLACES, 1..4, Simple(|r, _, w| {
        let folder = proxy::folder(r, "client_body_temp_path", w)?;
        put(&mut r.said().client_body_temp_path, "client_body_temp_path", folder)
    });
    "client_body_in_file_only" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let filed = choice(&w[0], &[("off", Filed::Off), ("on", Filed::On), ("clean", Filed::Clean)])?;
        put(&mut r.said().client_body_in_file_only, "client_body_in_file_only", filed)
    });
    // Memory here has a body in one piece in any case.
    "client_body_in_single_buffer" ALL_PLACES, 1..1, Simple(|_, _, w| {
        flag("client_body_in_single_buffer", &w[0]).map(drop).map_err(Into::into)
    });
    "resolver" ALL_PLACES | OTHERS, 1..ANY, Simple(proxy::resolver);
    "resolver_timeout" ALL_PLACES | OTHERS, 1..1, Time(|s| &mut s.resolver_timeout);
    "if_modified_since" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let kinds = [("off", Since::Off), ("exact", Since::Exact), ("before", Since::Before)];
        put(&mut r.said().if_modified_since, "if_modified_since", choice(&w[0], &kinds)?)
    });
    "etag" ALL_PLACES, 1..1, Flag(|s| &mut s.etag);
    "ignore_invalid_headers" TOP, 1..1, Flag(|s| &mut s.ignore_invalid_headers);
    "underscores_in_headers" TOP, 1..1, Flag(|s| &mut s.underscores_in_headers);
    "merge_slashes" TOP, 1..1, Flag(|s| &mut s.merge_slashes);
    "keepalive_disable" ALL_PLACES, 1..ANY, Simple(keepalive_disable);
    "keepalive_requests" ALL_PLACES, 1..1, Number(|s| &mut s.keepalive_requests);
    "keepalive_time" ALL_PLACES, 1..1, Time(|s| &mut s.keepalive_time);
    "keepalive_timeout" ALL_PLACES, 1..2, Simple(keepalive_timeout);
    "limit_rate" WITH_IF, 1..1, Simple(|r, _, w| rate(r, "limit_rate", &w[0], |s| &mut s.limit_rate));
    "limit_rate_after" WITH_IF, 1..1, Simple(|r, _, w| {
        rate(r, "limit_rate_after", &w[0], |s| &mut s.limit_rate_after)
    });
    "limit_req_zone" HTTP, 3..3, Simple(limit_req_zone);
    "limit_req" ALL_PLACES, 1..3, Simple(limit_req);
    "limit_req_status" ALL_PLACES, 1..1, Simple(|r, _, w| refusal(r, "limit_req_status", w, |s| &mut s.limit_req_status));
    "limit_req_log_level" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().limit_req_log_level, "limit_req_log_level", choice(&w[0], &LEVELS)?)
    });
    "limit_req_dry_run" ALL_PLACES, 1..1, Flag(|s| &mut s.limit_req_dry_run);
    "limit_conn_zone" HTTP | STREAM, 2..2, Simple(limit_conn_zone);
    "limit_conn" ALL_PLACES | STREAMS, 2..2, Simple(limit_conn);
    "limit_conn_status" ALL_PLACES, 1..1, Simple(|r, _, w| refusal(r, "limit_conn_status", w, |s| &mut s.limit_conn_status));
    "limit_conn_log_level" ALL_PLACES | STREAMS, 1..1, Simple(|r, _, w| {
        put(&mut r.said().limit_conn_log_level, "limit_conn_log_level", choice(&w[0], &LEVELS)?)
    });
    "limit_conn_dry_run" ALL_PLACES | STREAMS, 1..1, Flag(|s| &mut s.limit_conn_dry_run);
    "http2" TOP, 1..1, Flag(|s| &mut s.http2);
    "http2_max_concurrent_streams" TOP, 1..1, Simple(|r, _, w| {
        let name = "http2_max_concurrent_streams";
        let count = units::number(&w[0]).ok_or(format!("\"{name}\" directive invalid number"))?;
        put(&mut r.said().http2_max_concurrent_streams, name, count as usize)
    });
    "http2_chunk_size" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let size = units::size(&w[0]).ok_or(invalid("http2_chunk_size"))?;
        if size == 0 {
            return Err("the http2 chunk size cannot be zero".into());
        }
        put(&mut r.said().http2_chunk_size, "http2_chunk_size", size as usize)
    });
    "http2_body_preread_size" TOP, 1..1, Simple(|r, _, w| {
        let size = units::size(&w[0]).ok_or(invalid("http2_body_preread_size"))?;
        if size > i32::MAX as u64 {
            return Err("the maximum body preread buffer size is 2147483647".into());
        }
        put(&mut r.said().http2_body_preread_size, "http2_body_preread_size", size as usize)
    });
    "http2_recv_buffer_size" HTTP, 1..1, Simple(|r, _, w| {
        let size = units::size(&w[0]).ok_or(invalid("http2_recv_buffer_size"))?;
        if size == 0 {
            return Err("\"http2_recv_buffer_size\" directive value is too small".into());
        }
        put(&mut r.said().http2_recv_buffer_size, "http2_recv_buffer_size", size as usize)
    });
    // The original has other directives in their place too, or none.
    "http2_idle_timeout" TOP, 1..1, Simple(|r, s, _| obsolete(r, s, "http2_idle_timeout", "keepalive_timeout"));
    "http2_recv_timeout" TOP, 1..1, Simple(|r, s, _| obsolete(r, s, "http2_recv_timeout", "client_header_timeout"));
    "http2_max_field_size" TOP, 1..1, Simple(|r, s, _| obsolete(r, s, "http2_max_field_size", "large_client_header_buffers"));
    "http2_max_header_size" TOP, 1..1, Simple(|r, s, _| obsolete(r, s, "http2_max_header_size", "large_client_header_buffers"));
    "http2_max_requests" TOP, 1..1, Simple(|r, s, _| obsolete(r, s, "http2_max_requests", "keepalive_requests"));
    "http2_push" ALL_PLACES, 1..1, Simple(|r, s, _| obsolete(r, s, "http2_push", ""));
    "http2_push_preload" ALL_PLACES, 1..1, Simple(|r, s, _| obsolete(r, s, "http2_push_preload", ""));
    "http2_max_concurrent_pushes" TOP, 1..1, Simple(|r, s, _| obsolete(r, s, "http2_max_concurrent_pushes", ""));
    "http3" TOP, 1..1, Flag(|s| &mut s.http3);
    "http3_hq" TOP, 1..1, Flag(|s| &mut s.http3_hq);
    "http3_max_concurrent_streams" TOP, 1..1, Number(|s| &mut s.http3_max_concurrent_streams);
    "http3_stream_buffer_size" TOP, 1..1, Bytes(|s| &mut s.http3_stream_buffer_size);
    "quic_retry" TOP, 1..1, Flag(|s| &mut s.quic_retry);
    "quic_gso" TOP, 1..1, Flag(|s| &mut s.quic_gso);
    "quic_active_connection_id_limit" TOP, 1..1, Number(|s| &mut s.quic_active_connection_id_limit);
    "quic_host_key" TOP, 1..1, Simple(|r, _, w| {
        let path = r.path(&w[0], true);
        put(&mut r.said().quic_host_key, "quic_host_key", Some(Rc::new(Seed::read(&path)?)))
    });
    // A connection ID says here whose the connection is, so that no program in the kernel has to.
    "quic_bpf" MAIN, 1..1, Simple(|r, _, w| process::once(r, "quic_bpf", w, |w| flag("quic_bpf", w).map(drop)));
    "lingering_close" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().lingering_close, "lingering_close", extent(&w[0])?)
    });
    "lingering_time" ALL_PLACES, 1..1, Time(|s| &mut s.lingering_time);
    "lingering_timeout" ALL_PLACES, 1..1, Time(|s| &mut s.lingering_timeout);
    "log_not_found" ALL_PLACES, 1..1, Flag(|s| &mut s.log_not_found);
    "log_subrequest" ALL_PLACES, 1..1, Flag(|s| &mut s.log_subrequest);
    "max_ranges" ALL_PLACES, 1..1, Number(|s| &mut s.max_ranges);
    "msie_refresh" ALL_PLACES, 1..1, Flag(|s| &mut s.msie_refresh);
    "msie_padding" ALL_PLACES, 1..1, Flag(|s| &mut s.msie_padding);
    "recursive_error_pages" ALL_PLACES, 1..1, Flag(|s| &mut s.recursive_error_pages);
    "reset_timedout_connection" ALL_PLACES, 1..1, Flag(|s| &mut s.reset_timedout_connection);
    "send_timeout" ALL_PLACES, 1..1, Time(|s| &mut s.send_timeout);
    "sendfile" WITH_IF, 1..1, Flag(|s| &mut s.sendfile);
    "sendfile_max_chunk" ALL_PLACES, 1..1, Bytes(|s| &mut s.sendfile_max_chunk);
    "server_tokens" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let kinds = [("off", Tokens::Off), ("on", Tokens::On), ("build", Tokens::Build)];
        put(&mut r.said().server_tokens, "server_tokens", choice(&w[0], &kinds)?)
    });
    "tcp_nodelay" ALL_PLACES | STREAMS, 1..1, Flag(|s| &mut s.tcp_nodelay);
    "tcp_nopush" ALL_PLACES, 1..1, Flag(|s| &mut s.tcp_nopush);
    "aio" ALL_PLACES, 1..1, Simple(files::aio);
    "aio_write" ALL_PLACES, 1..1, Simple(|r, _, w| process::once(r, "aio_write", w, |w| {
        flag("aio_write", w).map(drop)
    }));
    "thread_pool" MAIN, 2..3, Simple(process::thread_pool);
    "directio" ALL_PLACES, 1..1, Simple(files::directio);
    "directio_alignment" ALL_PLACES, 1..1, Simple(files::directio_alignment);
    "disable_symlinks" ALL_PLACES, 1..2, Simple(files::disable_symlinks);
    "open_file_cache" ALL_PLACES, 1..2, Simple(files::open_file_cache);
    "open_file_cache_valid" ALL_PLACES, 1..1, Time(|s| &mut s.open_file_cache_valid);
    "open_file_cache_min_uses" ALL_PLACES, 1..1, Number(|s| &mut s.open_file_cache_min_uses);
    "open_file_cache_errors" ALL_PLACES, 1..1, Flag(|s| &mut s.open_file_cache_errors);
    "output_buffers" ALL_PLACES, 2..2, Simple(|r, _, w| {
        let buffers = buffers("output_buffers", w)?;
        put(&mut r.said().output_buffers, "output_buffers", buffers)
    });
    "postpone_output" ALL_PLACES, 1..1, Bytes(|s| &mut s.postpone_output);
    "read_ahead" ALL_PLACES, 1..1, Bytes(|s| &mut s.read_ahead);
    "send_lowat" ALL_PLACES, 1..1, Simple(|r, s, w| {
        units::size(&w[0]).ok_or(invalid("send_lowat"))?;
        r.warn(s, "\"send_lowat\" is not supported, ignored");
        Ok(())
    });
    // Memory comes from the system here as it is needed.
    "connection_pool_size" TOP, 1..1, Simple(|r, _, w| process::pool(r, "connection_pool_size", w));
    "request_pool_size" TOP, 1..1, Simple(|r, _, w| process::pool(r, "request_pool_size", w));
    "http2_pool_size" TOP, 1..1, Simple(|r, _, w| process::pool(r, "http2_pool_size", w));
    "http2_streams_index_size" TOP, 1..1, Simple(|r, _, w| process::once(r, "http2_streams_index_size", w, |w| {
        let name = "http2_streams_index_size";
        match proxy::number(name, w)?.is_power_of_two() {
            true => Ok(()),
            false => Err(format!("\"{name}\" directive must be a power of two")),
        }
    }));
    // The tables here grow as they need to.
    "types_hash_max_size" ALL_PLACES, 1..1, Simple(|_, _, w| table_size("types_hash_max_size", w));
    "types_hash_bucket_size" ALL_PLACES, 1..1, Simple(|_, _, w| table_size("types_hash_bucket_size", w));
    "server_names_hash_max_size" HTTP | STREAM, 1..1, Simple(|_, _, w| table_size("server_names_hash_max_size", w));
    "server_names_hash_bucket_size" HTTP | STREAM, 1..1, Simple(|_, _, w| table_size("server_names_hash_bucket_size", w));
    "variables_hash_max_size" HTTP | STREAM, 1..1, Simple(|_, _, w| table_size("variables_hash_max_size", w));
    "variables_hash_bucket_size" HTTP | STREAM, 1..1, Simple(|_, _, w| table_size("variables_hash_bucket_size", w));
    "map_hash_max_size" HTTP | STREAM, 1..1, Simple(|_, _, w| table_size("map_hash_max_size", w));
    "map_hash_bucket_size" HTTP | STREAM, 1..1, Simple(|_, _, w| table_size("map_hash_bucket_size", w));

    // Answers.
    "empty_gif" LOCATION, 0..0, Simple(|r, _, _| answers::makes(r, Maker::Pixel));
    "random_index" LOCATION, 1..1, Flag(|s| &mut s.random_index);
    "mp4" LOCATION, 0..0, Simple(|r, _, _| answers::makes(r, Maker::Mp4));
    "mp4_buffer_size" ALL_PLACES, 1..1, Bytes(|s| &mut s.mp4_buffer_size);
    "mp4_max_buffer_size" ALL_PLACES, 1..1, Bytes(|s| &mut s.mp4_max_buffer_size);
    "mp4_start_key_frame" ALL_PLACES, 1..1, Flag(|s| &mut s.mp4_start_key_frame);
    "flv" LOCATION, 0..0, Simple(|r, _, _| answers::makes(r, Maker::Flv));
    "autoindex" ALL_PLACES, 1..1, Flag(|s| &mut s.autoindex);
    "autoindex_exact_size" ALL_PLACES, 1..1, Flag(|s| &mut s.autoindex_exact_size);
    "autoindex_localtime" ALL_PLACES, 1..1, Flag(|s| &mut s.autoindex_localtime);
    "autoindex_format" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let kinds = [("html", Listing::Html), ("xml", Listing::Xml), ("json", Listing::Json), ("jsonp", Listing::Jsonp)];
        put(&mut r.said().autoindex_format, "autoindex_format", choice(&w[0], &kinds)?)
    });
    "dav_methods" ALL_PLACES, 1..ANY, Simple(answers::dav_methods);
    "dav_access" ALL_PLACES, 1..3, Simple(|r, _, w| {
        let mode = answers::access(w)?;
        put(&mut r.said().dav_access, "dav_access", mode)
    });
    "create_full_put_path" ALL_PLACES, 1..1, Flag(|s| &mut s.create_full_put_path);
    "min_delete_depth" ALL_PLACES, 1..1, Number(|s| &mut s.min_delete_depth);
    "add_header" WITH_IF, 2..3, Simple(|r, _, w| add(r, w, |s| &mut s.add_header));
    "add_trailer" WITH_IF, 2..3, Simple(|r, _, w| add(r, w, |s| &mut s.add_trailer));
    "expires" WITH_IF, 1..2, Simple(expires);
    "charset" WITH_IF, 1..1, Simple(charset::charset);
    "source_charset" WITH_IF, 1..1, Simple(charset::source);
    "override_charset" WITH_IF, 1..1, Flag(|s| &mut s.override_charset);
    "charset_map" HTTP, 2..2, Block(charset::map);
    "charset_types" ALL_PLACES, 1..ANY, Simple(|r, s, w| kinds(r, s, w, |s| &mut s.charset_types));
    "gzip" WITH_IF, 1..1, Flag(|s| &mut s.gzip);
    "gzip_static" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().gzip_static, "gzip_static", extent(&w[0])?)
    });
    "image_filter" LOCATION, 1..3, Simple(pictures::filter);
    "image_filter_buffer" ALL_PLACES, 1..1, Bytes(|s| &mut s.image_filter_buffer);
    "image_filter_interlace" ALL_PLACES, 1..1, Flag(|s| &mut s.image_filter_interlace);
    "image_filter_jpeg_quality" ALL_PLACES, 1..1, Simple(|r, _, w| {
        pictures::value(r, w, true, |s| &mut s.image_filter_jpeg_quality)
    });
    "image_filter_max_memory" ALL_PLACES, 1..1, Bytes(|s| &mut s.image_filter_max_memory);
    "image_filter_max_pixels" ALL_PLACES, 1..1, Number(|s| &mut s.image_filter_max_pixels);
    "image_filter_sharpen" ALL_PLACES, 1..1, Simple(|r, _, w| {
        pictures::value(r, w, false, |s| &mut s.image_filter_sharpen)
    });
    "image_filter_transparency" ALL_PLACES, 1..1, Flag(|s| &mut s.image_filter_transparency);
    "image_filter_webp_quality" ALL_PLACES, 1..1, Simple(|r, _, w| {
        pictures::value(r, w, true, |s| &mut s.image_filter_webp_quality)
    });
    "xml_entities" ALL_PLACES, 1..1, Simple(styles::entities);
    "xslt_documents" ALL_PLACES, 1..1, Simple(styles::documents);
    "xslt_last_modified" ALL_PLACES, 1..1, Flag(|s| &mut s.xslt_last_modified);
    "xslt_max_memory" ALL_PLACES, 1..1, Bytes(|s| &mut s.xslt_max_memory);
    "xslt_max_size" ALL_PLACES, 1..1, Bytes(|s| &mut s.xslt_max_size);
    "xslt_max_time" ALL_PLACES, 1..1, Time(|s| &mut s.xslt_max_time);
    "xslt_param" ALL_PLACES, 2..2, Simple(|r, _, w| styles::param(r, w, false));
    "xslt_string_param" ALL_PLACES, 2..2, Simple(|r, _, w| styles::param(r, w, true));
    "xslt_stylesheet" LOCATION, 1..ANY, Simple(styles::stylesheet);
    "xslt_types" ALL_PLACES, 1..ANY, Simple(|r, s, w| {
        kinds_beside(r, s, w, |s| &mut s.xslt_types, b"text/xml")
    });
    "gzip_buffers" ALL_PLACES, 2..2, Simple(|r, _, w| {
        let buffers = buffers("gzip_buffers", w)?;
        put(&mut r.said().gzip_buffers, "gzip_buffers", buffers)
    });
    "gunzip" ALL_PLACES, 1..1, Flag(|s| &mut s.gunzip);
    "gunzip_buffers" ALL_PLACES, 2..2, Simple(|r, _, w| {
        let buffers = buffers("gunzip_buffers", w)?;
        put(&mut r.said().gunzip_buffers, "gunzip_buffers", buffers)
    });
    "gzip_comp_level" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let level = proxy::number("gzip_comp_level", &w[0])?;
        if !(1..=9).contains(&level) {
            return Err("value must be between 1 and 9".into());
        }
        put(&mut r.said().gzip_comp_level, "gzip_comp_level", level as u8)
    });
    "gzip_min_length" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let size = units::size(&w[0]).ok_or(invalid("gzip_min_length"))?;
        put(&mut r.said().gzip_min_length, "gzip_min_length", size)
    });
    "gzip_http_version" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let version = choice(&w[0], &[("1.0", 10), ("1.1", 11)])?;
        put(&mut r.said().gzip_http_version, "gzip_http_version", version)
    });
    "gzip_proxied" ALL_PLACES, 1..ANY, Simple(gzip_proxied);
    "gzip_vary" ALL_PLACES, 1..1, Flag(|s| &mut s.gzip_vary);
    "gzip_disable" ALL_PLACES, 1..ANY, Simple(gzip_disable);
    "modern_browser" ALL_PLACES, 1..2, Simple(client::modern_browser);
    "ancient_browser" ALL_PLACES, 1..ANY, Simple(|r, _, w| {
        w.iter().try_for_each(|word| proxy::push(&mut r.said().ancient_browser, word.clone()))
    });
    // The last one of a block counts.
    "modern_browser_value" ALL_PLACES, 1..1, Simple(|r, _, w| {
        r.said().modern_browser_value = Some(Rc::new(w[0].clone()));
        Ok(())
    });
    "ancient_browser_value" ALL_PLACES, 1..1, Simple(|r, _, w| {
        r.said().ancient_browser_value = Some(Rc::new(w[0].clone()));
        Ok(())
    });
    "sub_filter" ALL_PLACES, 2..2, Simple(|r, _, w| {
        if w[0].is_empty() {
            return Err("empty search pattern".into());
        }
        let rule = (Value::parse(&w[0], &mut r.names)?, Value::parse(&w[1], &mut r.names)?);
        proxy::push(&mut r.said().sub_filter, rule)
    });
    "sub_filter_once" ALL_PLACES, 1..1, Flag(|s| &mut s.sub_filter_once);
    "sub_filter_last_modified" ALL_PLACES, 1..1, Flag(|s| &mut s.sub_filter_last_modified);
    "sub_filter_types" ALL_PLACES, 1..ANY, Simple(|r, s, w| {
        kinds(r, s, w, |s| &mut s.sub_filter_types)
    });
    "ssi" WITH_IF, 1..1, Flag(|s| &mut s.ssi);
    "ssi_silent_errors" ALL_PLACES, 1..1, Flag(|s| &mut s.ssi_silent_errors);
    "ssi_last_modified" ALL_PLACES, 1..1, Flag(|s| &mut s.ssi_last_modified);
    "ssi_types" ALL_PLACES, 1..ANY, Simple(|r, s, w| kinds(r, s, w, |s| &mut s.ssi_types));
    // No part of a page goes out from its file here.
    "ssi_min_file_chunk" ALL_PLACES, 1..1, Simple(|_, _, w| {
        units::size(&w[0]).ok_or(invalid("ssi_min_file_chunk"))?;
        Ok(())
    });
    "ssi_value_length" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let size = units::size(&w[0]).ok_or(invalid("ssi_value_length"))?;
        put(&mut r.said().ssi_value_length, "ssi_value_length", size as usize)
    });
    "subrequest_output_buffer_size" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let name = "subrequest_output_buffer_size";
        let size = units::size(&w[0]).ok_or(invalid(name))?;
        put(&mut r.said().subrequest_output_buffer_size, name, size as usize)
    });
    "gzip_types" ALL_PLACES, 1..ANY, Simple(|r, s, w| kinds(r, s, w, |s| &mut s.gzip_types));

    // Other servers.
    "upstream" HTTP | STREAM, 1..1, Block(proxy::upstream);
    "server" UPSTREAM | STREAM_UPSTREAM, 1..ANY, Simple(proxy::server);
    "least_conn" UPSTREAM | STREAM_UPSTREAM, 0..0, Simple(|r, s, _| proxy::way(r, s, Way::Least));
    "random" UPSTREAM | STREAM_UPSTREAM, 0..2, Simple(proxy::random);
    "zone" UPSTREAM | STREAM_UPSTREAM, 1..2, Simple(proxy::zone);
    "ip_hash" UPSTREAM, 0..0, Simple(|r, s, _| proxy::way(r, s, Way::Address));
    "hash" UPSTREAM | STREAM_UPSTREAM, 1..2, Simple(proxy::hash);
    "keepalive" UPSTREAM, 1..1, Simple(proxy::keepalive);
    "keepalive_requests" UPSTREAM, 1..1, Simple(proxy::keepalive_requests);
    "keepalive_time" UPSTREAM, 1..1, Simple(proxy::keepalive_time);
    "keepalive_timeout" UPSTREAM, 1..1, Simple(proxy::keepalive_timeout);
    "proxy_pass" LOCATION | IF | LIMIT, 1..1, Simple(proxy::pass);
    "proxy_http_version" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let version = choice(&w[0], &[("1.0", 10), ("1.1", 11)])?;
        put(&mut r.said().proxy_http_version, "proxy_http_version", version)
    });
    "proxy_method" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let method = Value::parse(&w[0], &mut r.names)?;
        put(&mut r.said().proxy_method, "proxy_method", Some(method))
    });
    "proxy_set_body" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let body = Value::parse(&w[0], &mut r.names)?;
        put(&mut r.said().proxy_set_body, "proxy_set_body", Some(body))
    });
    "proxy_redirect" ALL_PLACES, 1..2, Simple(proxy::redirect);
    "proxy_cookie_domain" ALL_PLACES, 1..2, Simple(|r, _, w| {
        proxy::cookie(r, "proxy_cookie_domain", w, |s| &mut s.proxy_cookie_domain)
    });
    "proxy_cookie_path" ALL_PLACES, 1..2, Simple(|r, _, w| {
        proxy::cookie(r, "proxy_cookie_path", w, |s| &mut s.proxy_cookie_path)
    });
    "proxy_cookie_flags" ALL_PLACES, 1..4, Simple(proxy::cookie_flags);
    "proxy_headers_hash_max_size" ALL_PLACES, 1..1, Simple(|_, _, w| table_size("proxy_headers_hash_max_size", w));
    "proxy_headers_hash_bucket_size" ALL_PLACES, 1..1, Simple(|_, _, w| table_size("proxy_headers_hash_bucket_size", w));
    "proxy_cache_convert_head" ALL_PLACES, 1..1, Flag(|s| &mut s.proxy_cache_convert_head);
    "fastcgi_index" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().fastcgi_index, "fastcgi_index", Some(w[0].clone()))
    });
    "fastcgi_split_path_info" ALL_PLACES, 1..1, Simple(program::split_path_info);
    "fastcgi_keep_conn" ALL_PLACES, 1..1, Flag(|s| &mut s.fastcgi_keep_conn);
    "fastcgi_catch_stderr" ALL_PLACES, 1..1, Simple(|r, _, w| {
        proxy::push(&mut r.said().fastcgi_catch_stderr, w[0].clone())
    });
    "uwsgi_modifier1" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let number = program::modifier("uwsgi_modifier1", w)?;
        put(&mut r.said().uwsgi_modifier1, "uwsgi_modifier1", number)
    });
    "uwsgi_modifier2" ALL_PLACES, 1..1, Simple(|r, _, w| {
        let number = program::modifier("uwsgi_modifier2", w)?;
        put(&mut r.said().uwsgi_modifier2, "uwsgi_modifier2", number)
    });
    "uwsgi_string" ALL_PLACES, 1..1, Simple(|r, _, w| {
        put(&mut r.said().uwsgi_string, "uwsgi_string", w[0].clone())
    });
    "memcached_gzip_flag" ALL_PLACES, 1..1, Number(|s| &mut s.memcached_gzip_flag);

    // TLS.
    "ssl_certificate" TOP | OTHERS, 1..1, Simple(|r, _, w| secret(r, "ssl_certificate", w, |s| &mut s.ssl_certificate));
    "ssl_certificate_key" TOP | OTHERS, 1..1, Simple(|r, _, w| secret(r, "ssl_certificate_key", w, |s| &mut s.ssl_certificate_key));
    "ssl_password_file" TOP | OTHERS, 1..1, Simple(|r, _, w| {
        let path = passwords(r, w)?;
        put(&mut r.said().ssl_password_file, "ssl_password_file", Some(path))
    });
    "ssl_protocols" TOP | OTHERS, 1..ANY, Simple(|r, _, w| {
        put(&mut r.said().ssl_protocols, "ssl_protocols", protocols("ssl_protocols", w)?)
    });
    "ssl_ciphers" TOP | OTHERS, 1..1, Simple(|r, _, w| {
        put(&mut r.said().ssl_ciphers, "ssl_ciphers", Rc::new(w[0].clone()))
    });
    "ssl_prefer_server_ciphers" TOP | OTHERS, 1..1, Flag(|s| &mut s.ssl_prefer_server_ciphers);
    "ssl_conf_command" TOP | OTHERS, 2..2, Simple(|r, _, w| {
        let own = command(r, w);
        Rc::make_mut(r.said().ssl_conf_command.get_or_insert_default()).push(own);
        Ok(())
    });
    "ssl_ecdh_curve" TOP | OTHERS, 1..1, Simple(|r, _, w| {
        put(&mut r.said().ssl_ecdh_curve, "ssl_ecdh_curve", Rc::new(w[0].clone()))
    });
    "ssl_dhparam" TOP | OTHERS, 1..1, Simple(|r, _, w| file(r, "ssl_dhparam", w, |s| &mut s.ssl_dhparam));
    "ssl_buffer_size" TOP, 1..1, Bytes(|s| &mut s.ssl_buffer_size);
    "ssl_reject_handshake" TOP | STREAMS, 1..1, Flag(|s| &mut s.ssl_reject_handshake);
    "ssl_session_cache" TOP | OTHERS, 1..2, Simple(ssl_session_cache);
    "ssl_session_tickets" TOP | OTHERS, 1..1, Flag(|s| &mut s.ssl_session_tickets);
    "ssl_session_ticket_key" TOP | OTHERS, 1..1, Simple(|r, _, w| {
        let path = r.path(&w[0], true);
        more(&mut r.said().ssl_session_ticket_key, path)
    });
    "ssl_session_timeout" TOP | OTHERS, 1..1, Time(|s| &mut s.ssl_session_timeout);
    "ssl_stapling" TOP, 1..1, Flag(|s| &mut s.ssl_stapling);
    "ssl_stapling_file" TOP, 1..1, Simple(|r, _, w| file(r, "ssl_stapling_file", w, |s| &mut s.ssl_stapling_file));
    "ssl_stapling_responder" TOP, 1..1, Simple(|r, _, w| {
        let url = Some(w[0].clone());
        put(&mut r.said().ssl_stapling_responder, "ssl_stapling_responder", url)
    });
    // As in the original, nobody looks at an answer from a file.
    "ssl_stapling_verify" TOP, 1..1, Flag(|s| &mut s.ssl_stapling_verify);
    "ssl_ocsp" TOP, 1..1, Simple(|r, _, w| {
        let asks = choice(&w[0], &[("off", Asks::None), ("on", Asks::All), ("leaf", Asks::First)])?;
        put(&mut r.said().ssl_ocsp, "ssl_ocsp", asks)
    });
    "ssl_ocsp_responder" TOP, 1..1, Simple(|r, _, w| {
        put(&mut r.said().ssl_ocsp_responder, "ssl_ocsp_responder", Some(w[0].clone()))
    });
    "ssl_ocsp_cache" TOP, 1..1, Simple(ssl_ocsp_cache);
    "ssl_early_data" TOP, 1..1, Flag(|s| &mut s.ssl_early_data);
    "ssl_verify_client" TOP | OTHERS, 1..1, Simple(|r, _, w| {
        let demand = choice(&w[0], &[
            ("off", Demand::Off),
            ("on", Demand::On),
            ("optional", Demand::Optional),
            ("optional_no_ca", Demand::Unknown),
        ])?;
        put(&mut r.said().ssl_verify_client, "ssl_verify_client", demand)
    });
    "ssl_verify_depth" TOP | OTHERS, 1..1, Simple(|r, _, w| {
        let depth = proxy::number("ssl_verify_depth", &w[0])?;
        put(&mut r.said().ssl_verify_depth, "ssl_verify_depth", depth)
    });
    "ssl_client_certificate" TOP | OTHERS, 1..1, Simple(|r, _, w| file(r, "ssl_client_certificate", w, |s| &mut s.ssl_client_certificate));
    "ssl_trusted_certificate" TOP | OTHERS, 1..1, Simple(|r, _, w| file(r, "ssl_trusted_certificate", w, |s| &mut s.ssl_trusted_certificate));
    "ssl_crl" TOP | OTHERS, 1..1, Simple(|r, _, w| file(r, "ssl_crl", w, |s| &mut s.ssl_crl));

    // The access log.
    "log_format" HTTP | STREAM, 2..ANY, Simple(logs::log_format);
    "access_log" WITH_IF | LIMIT | STREAMS, 1..ANY, Simple(logs::access_log);
    "open_log_file_cache" ALL_PLACES | STREAMS, 1..4, Simple(logs::open_log_file_cache);

    // Variables and new URIs.
    "map" HTTP | STREAM, 2..2, Block(map);
    "set" STEPS | STREAM_SERVER, 2..2, Simple(set);
    "if" SERVER | LOCATION, 1..ANY, Block(condition);
    "return" STEPS, 1..2, Simple(give_back);
    "rewrite" STEPS, 2..3, Simple(rewrite);
    "break" STEPS, 0..0, Simple(|r, _, _| step(r, Step::Break));
    "rewrite_log" HTTP | STEPS, 1..1, Flag(|s| &mut s.rewrite_log);
    "uninitialized_variable_warn" HTTP | STEPS, 1..1, Flag(|s| &mut s.uninitialized_variable_warn);

    // What only the servers of a stream block have.
    "stream" MAIN, 0..0, Block(|r, s, _| r.other_world(s, World::Stream));
    "preread_buffer_size" STREAMS, 1..1, Bytes(|s| &mut s.stream.preread_buffer_size);
    "preread_timeout" STREAMS, 1..1, Time(|s| &mut s.stream.preread_timeout);
    "proxy_protocol_timeout" STREAMS, 1..1, Time(|s| &mut s.stream.proxy_protocol_timeout);
    "ssl_handshake_timeout" STREAMS, 1..1, Time(|s| &mut s.stream.ssl_handshake_timeout);
    "ssl_preread" STREAMS, 1..1, Flag(|s| &mut s.stream.ssl_preread);
    "ssl_alpn" STREAMS, 1..ANY, Simple(stream::protocols);
    "proxy_pass" STREAM_SERVER, 1..1, Simple(stream::proxy_pass);
    "return" STREAM_SERVER, 1..1, Simple(stream::give_back);
    "pass" STREAM_SERVER, 1..1, Simple(stream::pass);
    "proxy_buffer_size" STREAMS, 1..1, Simple(|r, _, w| stream::buffer(r, "proxy_buffer_size", w));
    "proxy_downstream_buffer" STREAMS, 1..1, Simple(|r, s, w| stream::old_buffer(r, s, "proxy_downstream_buffer", w));
    "proxy_upstream_buffer" STREAMS, 1..1, Simple(|r, s, w| stream::old_buffer(r, s, "proxy_upstream_buffer", w));
    "proxy_download_rate" STREAMS, 1..1, Simple(|r, _, w| {
        rate(r, "proxy_download_rate", &w[0], |s| &mut s.stream.download_rate)
    });
    "proxy_upload_rate" STREAMS, 1..1, Simple(|r, _, w| {
        rate(r, "proxy_upload_rate", &w[0], |s| &mut s.stream.upload_rate)
    });
    "proxy_half_close" STREAMS, 1..1, Flag(|s| &mut s.stream.half_close);
    "proxy_next_upstream" STREAMS, 1..1, Flag(|s| &mut s.stream.next_upstream);
    "proxy_protocol" STREAMS, 1..1, Flag(|s| &mut s.stream.says_who);
    "proxy_requests" STREAMS, 1..1, Number(|s| &mut s.stream.requests);
    "proxy_responses" STREAMS, 1..1, Simple(|r, _, w| {
        let count = proxy::number("proxy_responses", &w[0])?;
        put(&mut r.said().stream.responses, "proxy_responses", Some(count))
    });
    "proxy_ssl" STREAMS, 1..1, Flag(|s| &mut s.stream.has_tls);
    "proxy_timeout" STREAMS, 1..1, Time(|s| &mut s.stream.timeout);

    // What only the servers of a mail block have.
    "mail" MAIN, 0..0, Block(|r, s, _| r.other_world(s, World::Mail));
    "protocol" MAIL_SERVER, 1..1, Simple(mail::protocol);
    "server_name" MAILS, 1..1, Simple(|r, _, w| {
        put(&mut r.said().mail.server_name, "server_name", Some(Rc::new(w[0].clone())))
    });
    "max_errors" MAILS, 1..1, Number(|s| &mut s.mail.max_errors);
    "timeout" MAILS, 1..1, Time(|s| &mut s.mail.timeout);
    "auth_http" MAILS, 1..1, Simple(mail::auth_http);
    "auth_http_header" MAILS, 2..2, Simple(|r, _, w| {
        proxy::push(&mut r.said().mail.auth_http_header, (w[0].clone(), w[1].clone()))
    });
    "auth_http_pass_client_cert" MAILS, 1..1, Flag(|s| &mut s.mail.auth_http_pass_client_cert);
    "auth_http_timeout" MAILS, 1..1, Time(|s| &mut s.mail.auth_http_timeout);
    // Nothing here would do without it.
    "proxy" MAILS, 1..1, Simple(|r, _, w| process::once(r, "proxy", w, |w| flag("proxy", w).map(drop)));
    "proxy_buffer" MAILS, 1..1, Bytes(|s| &mut s.mail.proxy_buffer);
    "proxy_pass_error_message" MAILS, 1..1, Flag(|s| &mut s.mail.proxy_pass_error_message);
    "proxy_protocol" MAILS, 1..1, Flag(|s| &mut s.mail.proxy_protocol);
    "proxy_smtp_auth" MAILS, 1..1, Flag(|s| &mut s.mail.proxy_smtp_auth);
    "proxy_timeout" MAILS, 1..1, Time(|s| &mut s.mail.proxy_timeout);
    "xclient" MAILS, 1..1, Flag(|s| &mut s.mail.xclient);
    "imap_auth" MAILS, 1..ANY, Simple(|r, s, w| mail::ways(r, s, Mailing::Imap, w));
    "imap_capabilities" MAILS, 1..ANY, Simple(|r, _, w| mail::abilities(r, w, |s| &mut s.mail.imap_capabilities));
    "imap_client_buffer" MAILS, 1..1, Bytes(|s| &mut s.mail.imap_client_buffer);
    "pop3_auth" MAILS, 1..ANY, Simple(|r, s, w| mail::ways(r, s, Mailing::Pop3, w));
    "pop3_capabilities" MAILS, 1..ANY, Simple(|r, _, w| mail::abilities(r, w, |s| &mut s.mail.pop3_capabilities));
    "smtp_auth" MAILS, 1..ANY, Simple(|r, s, w| mail::ways(r, s, Mailing::Smtp, w));
    "smtp_capabilities" MAILS, 1..ANY, Simple(|r, _, w| mail::abilities(r, w, |s| &mut s.mail.smtp_capabilities));
    "smtp_client_buffer" MAILS, 1..1, Bytes(|s| &mut s.mail.smtp_client_buffer);
    "smtp_greeting_delay" MAILS, 1..1, Time(|s| &mut s.mail.smtp_greeting_delay);
    "starttls" MAILS, 1..1, Simple(|r, s, w| {
        let kinds = [("off", Upgrade::Never), ("on", Upgrade::Can), ("only", Upgrade::Must)];
        r.said().mail.starttls_place.get_or_insert_with(|| s.place().into());
        put(&mut r.said().mail.starttls, "starttls", choice(&w[0], &kinds)?)
    });
}

// What each kind of other server has, behind a prefix of its own.
table! {
    ONWARD
    "pass" LOCATION | IF, 1..1, Shared(program::pass);
    "param" ALL_PLACES, 2..3, Shared(program::param);
    "set_header" ALL_PLACES, 2..2, Shared(proxy::set_header);
    "ssl_protocols" ALL_PLACES | STREAMS, 1..ANY, Shared(|r, _, w, of| {
        put(&mut of.said(r).ssl_protocols, of.name, protocols(of.name, w)?)
    });
    "ssl_ciphers" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        put(&mut of.said(r).ssl_ciphers, of.name, Rc::new(w[0].clone()))
    });
    "ssl_conf_command" ALL_PLACES | STREAMS, 2..2, Shared(|r, _, w, of| {
        let own = command(r, w);
        Rc::make_mut(of.said(r).ssl_conf_command.get_or_insert_default()).push(own);
        Ok(())
    });
    "ssl_name" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        let name = Value::parse(&w[0], &mut r.names)?;
        put(&mut of.said(r).ssl_name, of.name, Some(name))
    });
    "ssl_server_name" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.ssl_server_name));
    "ssl_session_reuse" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.ssl_session_reuse));
    "ssl_verify" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.ssl_verify));
    "ssl_verify_depth" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        put(&mut of.said(r).ssl_verify_depth, of.name, proxy::number(of.name, &w[0])?)
    });
    "ssl_trusted_certificate" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        let path = r.path(&w[0], true);
        put(&mut of.said(r).ssl_trusted_certificate, of.name, Some(path))
    });
    "ssl_crl" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        let path = r.path(&w[0], true);
        put(&mut of.said(r).ssl_crl, of.name, Some(path))
    });
    "ssl_certificate" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        let named = proxy::secret(r, of.name, w)?;
        put(&mut of.said(r).ssl_certificate, of.name, named)
    });
    "ssl_certificate_key" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        let named = proxy::secret(r, of.name, w)?;
        put(&mut of.said(r).ssl_certificate_key, of.name, named)
    });
    "ssl_password_file" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        let path = passwords(r, w)?;
        put(&mut of.said(r).ssl_password_file, of.name, Some(path))
    });
    "pass_request_headers" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.pass_request_headers));
    "pass_request_body" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.pass_request_body));
    "hide_header" ALL_PLACES, 1..1, Shared(|r, _, w, of| proxy::push(&mut of.said(r).hide_header, w[0].clone()));
    "pass_header" ALL_PLACES, 1..1, Shared(|r, _, w, of| proxy::push(&mut of.said(r).pass_header, w[0].clone()));
    "ignore_headers" ALL_PLACES, 1..ANY, Shared(proxy::ignore_headers);
    "connect_timeout" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| of.time(r, w, |s| &mut s.connect_timeout));
    "send_timeout" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.time(r, w, |s| &mut s.send_timeout));
    "read_timeout" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.time(r, w, |s| &mut s.read_timeout));
    "buffering" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.buffering));
    "request_buffering" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.request_buffering));
    "buffer_size" ALL_PLACES, 1..1, Shared(|r, _, w, of| {
        let size = of.size(w)? as usize;
        put(&mut of.said(r).buffer_size, of.name, size)
    });
    "buffers" ALL_PLACES, 2..2, Shared(|r, _, w, of| put(&mut of.said(r).buffers, of.name, buffers(of.name, w)?));
    "busy_buffers_size" ALL_PLACES, 1..1, Shared(|r, _, w, of| {
        let size = of.size(w)? as usize;
        put(&mut of.said(r).busy_buffers_size, of.name, Some(size))
    });
    "max_temp_file_size" ALL_PLACES, 1..1, Shared(|r, _, w, of| {
        put(&mut of.said(r).max_temp_file_size, of.name, of.size(w)?)
    });
    "temp_file_write_size" ALL_PLACES, 1..1, Shared(|r, _, w, of| {
        let size = of.size(w)? as usize;
        put(&mut of.said(r).temp_file_write_size, of.name, Some(size))
    });
    "temp_path" ALL_PLACES, 1..4, Shared(|r, _, w, of| {
        let folder = proxy::folder(r, of.name, w)?;
        put(&mut of.said(r).temp_path, of.name, folder)
    });
    "intercept_errors" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.intercept_errors));
    "ignore_client_abort" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.ignore_client_abort));
    "limit_rate" ALL_PLACES, 1..1, Shared(|r, _, w, of| put(&mut of.said(r).limit_rate, of.name, of.size(w)?));
    "bind" ALL_PLACES | STREAMS, 1..2, Shared(proxy::bind);
    "socket_keepalive" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.socket_keepalive));
    "force_ranges" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.force_ranges));
    "next_upstream" ALL_PLACES, 1..ANY, Shared(proxy::next_upstream);
    "next_upstream_tries" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| {
        put(&mut of.said(r).next_upstream_tries, of.name, proxy::number(of.name, &w[0])?)
    });
    "next_upstream_timeout" ALL_PLACES | STREAMS, 1..1, Shared(|r, _, w, of| of.time(r, w, |s| &mut s.next_upstream_timeout));
    "send_lowat" ALL_PLACES, 1..1, Shared(|r, s, w, of| {
        of.size(w)?;
        r.warn(s, &format!("\"{}\" is not supported, ignored", of.name));
        Ok(())
    });
    "cache_path" HTTP, 2..ANY, Shared(cache::path);
    "cache" ALL_PLACES, 1..1, Shared(cache::cache);
    "cache_key" ALL_PLACES, 1..1, Shared(|r, _, w, of| {
        let key = Value::parse(&w[0], &mut r.names)?;
        put(&mut of.said(r).cache_key, of.name, Some(key))
    });
    "cache_valid" ALL_PLACES, 1..ANY, Shared(cache::valid);
    "cache_methods" ALL_PLACES, 1..ANY, Shared(cache::methods);
    "cache_min_uses" ALL_PLACES, 1..1, Shared(|r, _, w, of| {
        put(&mut of.said(r).cache_min_uses, of.name, proxy::number(of.name, &w[0])?)
    });
    "cache_use_stale" ALL_PLACES, 1..ANY, Shared(cache::use_stale);
    "cache_background_update" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.cache_background_update));
    "cache_revalidate" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.cache_revalidate));
    "cache_lock" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.flag(r, w, |s| &mut s.cache_lock));
    "cache_lock_age" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.time(r, w, |s| &mut s.cache_lock_age));
    "cache_lock_timeout" ALL_PLACES, 1..1, Shared(|r, _, w, of| of.time(r, w, |s| &mut s.cache_lock_timeout));
    "cache_max_range_offset" ALL_PLACES, 1..1, Shared(|r, _, w, of| {
        let size = units::offset(&w[0]).ok_or_else(|| invalid(of.name))?;
        put(&mut of.said(r).cache_max_range_offset, of.name, Some(size))
    });
    "cache_bypass" ALL_PLACES, 1..ANY, Shared(|r, _, w, of| cache::values(r, w, of, |s| &mut s.cache_bypass));
    "no_cache" ALL_PLACES, 1..ANY, Shared(|r, _, w, of| cache::values(r, w, of, |s| &mut s.no_cache));
    "store" ALL_PLACES, 1..1, Shared(cache::store);
    "store_access" ALL_PLACES, 1..3, Shared(|r, _, w, of| {
        let mode = answers::access(w)?;
        put(&mut of.said(r).store_access, of.name, mode)
    });
}

/// The directive that is carried out, and the kind of other server that it is about.
pub struct Of<'a> {
    pub name: &'a str,
    pub protocol: Protocol,
}
type Part<T> = fn(&mut SaidOnward) -> &mut Option<T>;
impl Of<'_> {
    fn said<'b>(&self, reader: &'b mut Reader<'_>) -> &'b mut SaidOnward {
        reader.said().onward(self.protocol)
    }
    fn flag(&self, reader: &mut Reader<'_>, words: Words<'_>, part: Part<bool>) -> Outcome {
        put(
            part(self.said(reader)),
            self.name,
            flag(self.name, &words[0])?,
        )
    }
    fn time(&self, reader: &mut Reader<'_>, words: Words<'_>, part: Part<Duration>) -> Outcome {
        let time = units::time(&words[0]).ok_or_else(|| invalid(self.name))?;
        put(part(self.said(reader)), self.name, time)
    }
    fn size(&self, words: Words<'_>) -> Result<u64, String> {
        units::size(&words[0]).ok_or_else(|| invalid(self.name))
    }
}
/// Whether servers of this kind have this one of the directives that others have, too.
fn is_for(protocol: Protocol, name: &str) -> bool {
    let is_about_tls = name.starts_with("ssl_");
    match protocol {
        // This one has a rule of its own for the address.
        Protocol::Http => !matches!(name, "pass" | "param"),
        Protocol::FastCgi => !is_about_tls && name != "set_header",
        Protocol::Uwsgi => !matches!(name, "set_header" | "send_lowat"),
        Protocol::Scgi => !is_about_tls && !matches!(name, "set_header" | "send_lowat"),
        Protocol::Grpc => {
            is_about_tls
                || matches!(
                    name,
                    "pass"
                        | "set_header"
                        | "hide_header"
                        | "pass_header"
                        | "ignore_headers"
                        | "connect_timeout"
                        | "send_timeout"
                        | "read_timeout"
                        | "buffer_size"
                        | "intercept_errors"
                        | "bind"
                        | "socket_keepalive"
                        | "next_upstream"
                        | "next_upstream_tries"
                        | "next_upstream_timeout"
                )
        }
        Protocol::Memcached => matches!(
            name,
            "pass"
                | "connect_timeout"
                | "send_timeout"
                | "read_timeout"
                | "buffer_size"
                | "bind"
                | "socket_keepalive"
                | "next_upstream"
                | "next_upstream_tries"
                | "next_upstream_timeout"
        ),
    }
}
/// The directives of a name, which can mean different things in different places, and the kind
/// of other server that they are about.
pub fn named(name: &str) -> impl Iterator<Item = (&'static Directive, Protocol)> + use<'_> {
    let own = ALL.iter().filter(move |known| known.name == name);
    let shared = Protocol::ALL.into_iter().filter_map(move |protocol| {
        let rest = name.strip_prefix(protocol.prefix())?.strip_prefix('_')?;
        let known = ONWARD.iter().find(|known| known.name == rest)?;
        is_for(protocol, rest).then_some((known, protocol))
    });
    own.map(|known| (known, Protocol::Http)).chain(shared)
}

impl Directive {
    pub fn carry_out(
        &self,
        reader: &mut Reader<'_>,
        source: &mut Source,
        words: Words<'_>,
        of: &Of<'_>,
    ) -> Outcome {
        let said = &mut reader.nodes[reader.at].said;
        let bad = || invalid(self.name);
        match self.does {
            Does::Block(run) => run(reader, source, words),
            Does::Simple(run) => run(reader, source, words),
            Does::Shared(run) => run(reader, source, words, of),
            Does::Flag(slot) => put(slot(said), self.name, flag(self.name, &words[0])?),
            Does::Bytes(slot) => {
                let size = units::size(&words[0]).ok_or_else(bad)?;
                put(slot(said), self.name, size as usize)
            }
            Does::Number(slot) => {
                let number = proxy::number(self.name, &words[0])?;
                put(slot(said), self.name, number)
            }
            Does::Time(slot) => put(
                slot(said),
                self.name,
                units::time(&words[0]).ok_or_else(bad)?,
            ),
            Does::Nothing => Ok(()),
        }
    }
}

fn text(word: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(word)
}
/// Set what no directive of this block has set yet.
fn put<T>(slot: &mut Option<T>, name: &str, value: T) -> Outcome {
    match slot.replace(value) {
        Some(_) => Err(duplicate(name).into()),
        None => Ok(()),
    }
}
fn flag(name: &str, word: &[u8]) -> Result<bool, String> {
    match word {
        word if word.eq_ignore_ascii_case(b"on") => Ok(true),
        word if word.eq_ignore_ascii_case(b"off") => Ok(false),
        word => Err(format!(
            "invalid value \"{}\" in \"{name}\" directive, it must be \"on\" or \"off\"",
            text(word)
        )),
    }
}
fn main_flag(slot: &mut Option<bool>, name: &str, words: Words<'_>) -> Outcome {
    put(slot, name, flag(name, &words[0])?)
}
fn choice<T: Copy>(word: &[u8], choices: &[(&str, T)]) -> Result<T, String> {
    let found = choices
        .iter()
        .find(|(name, _)| word.eq_ignore_ascii_case(name.as_bytes()));
    let wrong = || format!("invalid value \"{}\"", text(word));
    found.map(|(_, value)| *value).ok_or_else(wrong)
}
fn extent(word: &[u8]) -> Result<Extent, String> {
    choice(
        word,
        &[
            ("off", Extent::Off),
            ("on", Extent::On),
            ("always", Extent::Always),
        ],
    )
}

/// One more of a list.
fn more(slot: &mut Option<Paths>, path: Vec<u8>) -> Outcome {
    Rc::make_mut(slot.get_or_insert_default()).push(path);
    Ok(())
}
/// One more command for TLS. What it says is looked at once the certificates are there.
fn command(reader: &Reader<'_>, words: Words<'_>) -> [Vec<u8>; 2] {
    let value = match words[0].eq_ignore_ascii_case(commands::FIELD) {
        true => reader.path(&words[1], true),
        false => words[1].clone(),
    };
    [words[0].clone(), value]
}
/// The file of a directive that comes once.
fn file(
    reader: &mut Reader<'_>,
    name: &str,
    words: Words<'_>,
    slot: Slot<Option<Vec<u8>>>,
) -> Outcome {
    let path = reader.path(&words[0], true);
    put(slot(reader.said()), name, Some(path))
}
/// A file with passwords, which has to be there even if no key needs one.
fn passwords(reader: &Reader<'_>, words: Words<'_>) -> Result<Vec<u8>, Fault> {
    let path = reader.path(&words[0], true);
    match std::fs::File::open(OsStr::from_bytes(&path)) {
        Ok(_) => Ok(path),
        Err(error) => Err(failure("open()", &path, &error).into()),
    }
}
/// A certificate or a key, of which a server can have several.
fn secret(
    reader: &mut Reader<'_>,
    name: &str,
    words: Words<'_>,
    slot: Slot<Rc<Vec<Named>>>,
) -> Outcome {
    match proxy::secret(reader, name, words)? {
        Some(named) => proxy::push(slot(reader.said()), named),
        None => Err(format!("empty name in \"{name}\"").into()),
    }
}
/// The versions to take. Those of SSL have a name, but no client gets one.
fn protocols(name: &str, words: Words<'_>) -> Result<Rc<Vec<Version>>, String> {
    let kinds = [
        ("SSLv2", None),
        ("SSLv3", None),
        ("TLSv1", Some(Version::Tls10)),
        ("TLSv1.1", Some(Version::Tls11)),
        ("TLSv1.2", Some(Version::Tls12)),
        ("TLSv1.3", Some(Version::Tls13)),
    ];
    let mut versions = Vec::new();
    for word in words {
        versions.extend(choice(word, &kinds)?);
    }
    if versions.is_empty() {
        return Err(format!("\"{name}\" needs a version of TLS"));
    }
    Ok(Rc::new(versions))
}
fn ssl_session_cache(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let mut cache = Cache::Off;
    for word in words {
        let wrong = || format!("invalid session cache \"{}\"", text(word));
        let parts: Vec<&[u8]> = word.split(|byte| *byte == b':').collect();
        match &parts[..] {
            [b"off"] => cache = Cache::Off,
            [b"none"] => cache = Cache::None,
            [b"builtin", rest @ ..] => {
                let count = match rest {
                    [] => Some(20480),
                    [count] => units::number(count).filter(|count| *count > 0),
                    _ => None,
                };
                let count = count.ok_or_else(wrong)?.min(1 << 24) as usize;
                if !matches!(cache, Cache::Zone(_)) {
                    cache = Cache::Own(count * 160);
                }
            }
            [b"shared", name, size] if !name.is_empty() => {
                let size = units::size(size).ok_or_else(wrong)?;
                if size < 8 * 4096 {
                    return Err(format!("session cache \"{}\" is too small", text(word)).into());
                }
                zone(reader, name, Some(size as usize), Use::Sessions)?;
                cache = Cache::Zone(name.to_vec());
            }
            _ => return Err(wrong().into()),
        }
    }
    put(
        &mut reader.said().ssl_session_cache,
        "ssl_session_cache",
        cache,
    )
}
fn ssl_ocsp_cache(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let word = &words[0];
    let wrong = || format!("invalid OCSP cache \"{}\"", text(word));
    let parts: Vec<&[u8]> = word.split(|byte| *byte == b':').collect();
    let cache = match &parts[..] {
        [b"off"] => None,
        [b"shared", name, size] if !name.is_empty() => {
            let size = units::size(size).ok_or_else(wrong)?;
            if size < 8 * 4096 {
                return Err(format!("OCSP cache \"{}\" is too small", text(word)).into());
            }
            zone(reader, name, Some(size as usize), Use::Statuses)?;
            Some(name.to_vec())
        }
        _ => return Err(wrong().into()),
    };
    put(&mut reader.said().ssl_ocsp_cache, "ssl_ocsp_cache", cache)
}
/// Memory that the workers share, which more than one directive can name. The answer is its
/// number.
fn zone(
    reader: &mut Reader<'_>,
    name: &[u8],
    size: Option<usize>,
    kind: Use,
) -> Result<usize, Fault> {
    let place = reader.zones.iter().position(|zone| zone.name == name);
    let Some(place) = place else {
        reader.zones.push(Declared {
            world: reader.world,
            name: name.to_vec(),
            kind,
            size,
            key: None,
        });
        return Ok(reader.zones.len() - 1);
    };
    let zone = &mut reader.zones[place];
    if zone.kind != kind || zone.world != reader.world {
        return Err(format!(
            "the shared memory zone \"{}\" is already declared for a different use",
            text(name)
        )
        .into());
    }
    match (zone.size, size) {
        (Some(known), Some(size)) if known != size => {
            return Err(format!(
                "the size {size} of shared memory zone \"{}\" conflicts with already declared \
                 size {known}",
                text(name)
            )
            .into())
        }
        (known, size) => zone.size = known.or(size),
    }
    Ok(place)
}

fn listen(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let listen = listen::parse(words, reader.world)?;
    for word in words[1..]
        .iter()
        .filter(|word| word.starts_with(b"accept_filter="))
    {
        // Only the systems that this server does not run on have any.
        let text = format!(
            "accept filters \"{}\" are not supported on this platform, ignored",
            text(word)
        );
        reader.warn(source, &text);
    }
    if listen.has_h2 {
        let text =
            "the \"listen ... http2\" directive is deprecated, use the \"http2\" directive instead";
        reader.warn(source, text);
    }
    reader.listen(listen)
}
/// One that the original takes with a warning, and does nothing for.
fn obsolete(reader: &mut Reader<'_>, source: &Source, name: &str, other: &str) -> Outcome {
    let end = match other {
        "" => "ignored".into(),
        other => format!("use the \"{other}\" directive instead"),
    };
    let text = format!("the \"{name}\" directive is obsolete, {end}");
    reader.warn(source, &text);
    Ok(())
}

/// The levels that a limit can have.
const LEVELS: [(&str, Level); 4] = [
    ("info", Level::Info),
    ("notice", Level::Notice),
    ("warn", Level::Warn),
    ("error", Level::Error),
];
/// The code for what a limit refuses.
fn refusal(reader: &mut Reader<'_>, name: &str, words: Words<'_>, slot: Slot<u16>) -> Outcome {
    let code = units::number(&words[0]);
    let code = code.ok_or_else(|| format!("\"{name}\" directive invalid number"))?;
    if !(400..=599).contains(&code) {
        return Err("value must be between 400 and 599".into());
    }
    put(slot(reader.said()), name, code as u16)
}
/// The memory and the key of a limit.
fn limit_zone(
    reader: &mut Reader<'_>,
    directive: &str,
    words: Words<'_>,
    kind: Use,
    period: u64,
) -> Outcome {
    let [key, zone_word] = words else {
        return Err(format!("\"{directive}\" must have \"zone\" parameter").into());
    };
    let wrong = || format!("invalid zone size \"{}\"", text(zone_word));
    let parameter = zone_word.strip_prefix(b"zone=").unwrap_or_default();
    let colon = parameter.iter().position(|byte| *byte == b':');
    let (name, size) = parameter.split_at(colon.ok_or_else(wrong)?);
    if name.is_empty() {
        return Err(format!("\"{directive}\" must have \"zone\" parameter").into());
    }
    let size = units::size(&size[1..]).ok_or_else(wrong)?;
    if size < 8 * 4096 {
        return Err(format!("zone \"{}\" is too small", text(zone_word)).into());
    }
    let value = Value::parse(key, &mut reader.names)?;
    let number = zone(reader, name, Some(size as usize), kind)?;
    match &mut reader.zones[number].key {
        Some((known, ..)) => Err(format!(
            "{directive} \"{}\" is already bound to key \"{}\"",
            text(name),
            text(known)
        )
        .into()),
        own => {
            *own = Some((key.clone(), value, period));
            Ok(())
        }
    }
}
fn limit_req_zone(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let mut zone = vec![words[0].clone()];
    let mut period = None;
    for word in &words[1..] {
        if let Some(rate) = word.strip_prefix(b"rate=") {
            let (rate, time) = match rate.strip_suffix(b"r/m") {
                Some(rate) => (rate, 60_000_000_000),
                None => (rate.strip_suffix(b"r/s").unwrap_or(rate), 1_000_000_000),
            };
            let rate = units::number(rate).filter(|rate| *rate > 0 && i64::try_from(*rate).is_ok());
            let rate = rate.ok_or_else(|| format!("invalid rate \"{}\"", text(word)))?;
            period = Some((time / rate).max(1));
        } else if word.starts_with(b"zone=") {
            zone.truncate(1);
            zone.push(word.clone());
        } else {
            return Err(format!("invalid parameter \"{}\"", text(word)).into());
        }
    }
    let period = period.unwrap_or(1_000_000_000);
    limit_zone(reader, "limit_req_zone", &zone, Use::Requests, period)
}
fn limit_conn_zone(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    if !words[1].starts_with(b"zone=") {
        return Err(format!("invalid parameter \"{}\"", text(&words[1])).into());
    }
    limit_zone(reader, "limit_conn_zone", words, Use::Connections, 0)
}
fn limit_req(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let (mut name, mut burst, mut delay) = (None, 0, 0);
    for word in words {
        let number = |digits: &[u8], what: &str| {
            let number = units::number(digits);
            let number = number.filter(|number| *number > 0 && i64::try_from(*number).is_ok());
            number.ok_or_else(|| format!("invalid {what} value \"{}\"", text(word)))
        };
        if let Some(zone) = word.strip_prefix(b"zone=") {
            name = Some(zone);
        } else if let Some(digits) = word.strip_prefix(b"burst=") {
            burst = number(digits, "burst")?;
        } else if let Some(digits) = word.strip_prefix(b"delay=") {
            delay = number(digits, "delay")?;
        } else if word == b"nodelay" {
            delay = u64::MAX;
        } else {
            return Err(format!("invalid parameter \"{}\"", text(word)).into());
        }
    }
    let name = name.ok_or("\"limit_req\" must have \"zone\" parameter")?;
    let zone = zone(reader, name, None, Use::Requests)?;
    let limits = Rc::make_mut(reader.said().limit_req.get_or_insert_default());
    if limits.iter().any(|limit| limit.zone == zone) {
        return Err(duplicate("limit_req").into());
    }
    limits.push(Requests { zone, burst, delay });
    Ok(())
}
fn limit_conn(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let zone = zone(reader, &words[0], None, Use::Connections)?;
    let limits = Rc::make_mut(reader.said().limit_conn.get_or_insert_default());
    if limits.iter().any(|(known, _)| *known == zone) {
        return Err(duplicate("limit_conn").into());
    }
    let count = units::number(&words[1]).filter(|count| *count > 0);
    let count = count.filter(|count| i64::try_from(*count).is_ok());
    let wrong = || format!("invalid number of connections \"{}\"", text(&words[1]));
    let count = count.ok_or_else(wrong)?;
    let count = u16::try_from(count).map_err(|_| "connection limit must be less 65536")?;
    limits.push((zone, count));
    Ok(())
}
fn table_size(name: &str, words: Words<'_>) -> Outcome {
    proxy::number(name, &words[0]).map(drop).map_err(Into::into)
}
fn buffers(name: &str, words: Words<'_>) -> Result<(usize, usize), String> {
    let count = units::number(&words[0]).filter(|count| *count > 0);
    let size = units::size(&words[1]).filter(|size| *size > 0);
    match (count, size) {
        (Some(count), Some(size)) => Ok((count as usize, size as usize)),
        _ => Err(invalid(name)),
    }
}

fn worker_processes(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    if reader.main.workers.is_some() {
        return Err(duplicate("worker_processes").into());
    }
    let count = match &words[0][..] {
        b"auto" => Some(bu_sys::processor_count(false) as u64),
        // Without a worker nobody would answer the clients that come.
        word => units::number(word).filter(|count| *count > 0),
    };
    let count = count.ok_or_else(|| invalid("worker_processes"))?;
    reader.main.workers = Some(count.min(1024) as usize);
    Ok(())
}
/// Masks of processors, one for each worker, or auto with a mask of those to use.
fn worker_cpu_affinity(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    if !cfg!(any(target_os = "linux", target_os = "breenix")) {
        let text = "\"worker_cpu_affinity\" is not supported on this platform, ignored";
        reader.warn(source, text);
        return Ok(());
    }
    if reader.main.processors.is_some() {
        return Err(duplicate("worker_cpu_affinity").into());
    }
    let mask = |word: &Vec<u8>| {
        let is_mask = word.len() <= 1024 && word.iter().all(|digit| b"01".contains(digit));
        let bits = word.iter().rev().map(|digit| *digit == b'1');
        match is_mask {
            true => Ok(bits.collect::<Vec<bool>>()),
            false => Err(format!(
                "invalid character in worker_cpu_affinity mask \"{}\"",
                text(word)
            )),
        }
    };
    let masks = match words {
        [first, rest @ ..] if first == b"auto" => {
            let all = match rest {
                [] => vec![true; bu_sys::processor_count(true)],
                [word] => mask(word)?,
                _ => return Err(crate::read::wrong_count("worker_cpu_affinity").into()),
            };
            // A mask of its own for each processor that may be used.
            let used = (0..all.len()).filter(|&number| all[number]);
            used.map(|number| (0..=number).map(|bit| bit == number).collect())
                .collect()
        }
        words => words.iter().map(mask).collect::<Result<Vec<_>, _>>()?,
    };
    reader.main.processors = Some(masks);
    Ok(())
}
fn worker_priority(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let number = std::str::from_utf8(&words[0])
        .ok()
        .and_then(|word| word.parse().ok());
    let number = number.ok_or("\"worker_priority\" directive invalid number")?;
    put(&mut reader.main.priority, "worker_priority", number)
}
fn worker_files(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "worker_rlimit_nofile";
    let number = units::number(&words[0]);
    let number = number.ok_or_else(|| format!("\"{name}\" directive invalid number"))?;
    put(&mut reader.main.files, name, number)
}
fn worker_core(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let size = units::offset(&words[0]).ok_or_else(|| invalid("worker_rlimit_core"))?;
    put(&mut reader.main.core, "worker_rlimit_core", size)
}
fn shutdown_timeout(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let time = units::time(&words[0]).ok_or_else(|| invalid("worker_shutdown_timeout"))?;
    put(&mut reader.main.shutdown, "worker_shutdown_timeout", time)
}
fn working_directory(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    put(
        &mut reader.main.directory,
        "working_directory",
        words[0].clone(),
    )
}
fn pid(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let path = reader.path(&words[0], false);
    put(&mut reader.main.pid, "pid", path)
}
fn user(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    if reader.main.user.is_some() {
        return Err(duplicate("user").into());
    }
    if bu_sys::user_ids().1 != 0 {
        let text = "the \"user\" directive makes sense only if the master process runs with \
                    super-user privileges, ignored";
        reader.warn(source, text);
        return Ok(());
    }
    let name = &words[0];
    let found = accounts::user(name);
    let found = found.ok_or_else(|| format!("getpwnam(\"{}\") failed", text(name)))?;
    let group_name = words.get(1).unwrap_or(name);
    let group = accounts::group(group_name);
    let group = group.ok_or_else(|| format!("getgrnam(\"{}\") failed", text(group_name)))?;
    let mut groups = vec![group.gid];
    groups.extend(
        found
            .group_ids()
            .into_iter()
            .skip(1)
            .filter(|gid| *gid != group.gid),
    );
    reader.main.user = Some(User {
        name: name.clone(),
        uid: found.uid,
        gid: group.gid,
        groups,
    });
    Ok(())
}
/// The user of the workers where the configuration names none.
pub fn nobody() -> Result<User, String> {
    let name = b"nobody";
    let found = accounts::user(name).ok_or("getpwnam(\"nobody\") failed")?;
    Ok(User {
        name: name.to_vec(),
        uid: found.uid,
        gid: found.gid,
        groups: vec![found.gid],
    })
}
fn worker_connections(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let number = units::number(&words[0])
        .ok_or_else(|| format!("invalid number \"{}\"", text(&words[0])))?;
    put(
        &mut reader.main.connections,
        "worker_connections",
        number as usize,
    )
}
fn method(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let uses_poll = match &words[0][..] {
        b"epoll" if cfg!(any(target_os = "linux", target_os = "breenix")) => false,
        b"poll" if !cfg!(target_os = "breenix") => true,
        b"select" => return Err("event type \"select\" is not supported".into()),
        word => return Err(format!("invalid event type \"{}\"", text(word)).into()),
    };
    put(&mut reader.main.uses_poll, "use", uses_poll)
}

fn server_name(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let server = reader.servers.len() - 1;
    for word in words {
        let name = match word.strip_prefix(b"~") {
            Some(pattern) => ServerName {
                text: word.clone(),
                // Names are compared without regard to case.
                pattern: Some(Pattern::new(pattern, true, &mut reader.names)?),
            },
            None if word == b"$hostname" => ServerName {
                text: reader.hostname.clone(),
                pattern: None,
            },
            None => ServerName {
                text: word.to_ascii_lowercase(),
                pattern: None,
            },
        };
        if name.text.contains(&b'/') && name.pattern.is_none() {
            let text = format!("server name \"{}\" has suspicious symbols", text(word));
            reader.warn(source, &text);
        }
        reader.server_names[server].push(name);
    }
    Ok(())
}
fn location(reader: &mut Reader<'_>, source: &mut Source, words: Words<'_>) -> Outcome {
    let first = &words[0][..];
    let modifiers: [&[u8]; 4] = [b"=", b"^~", b"~*", b"~"];
    let (modifier, name) = match words.get(1) {
        Some(name) if modifiers.contains(&first) => (first, &name[..]),
        Some(_) => return Err(format!("invalid location modifier \"{}\"", text(first)).into()),
        None => {
            let glued = modifiers.iter().find(|known| first.starts_with(known));
            glued.map_or((&b""[..], first), |known| (*known, &first[known.len()..]))
        }
    };
    let kind = match modifier {
        b"=" => Kind::Exact(name.into()),
        b"~" | b"~*" => Kind::Like(Pattern::new(name, modifier == b"~*", &mut reader.names)?),
        b"" if name.starts_with(b"@") => Kind::Named(name.into()),
        _ => Kind::Prefix(name.into(), modifier == b"^~"),
    };
    let outer = reader.at;
    let shown = text(name);
    let within = |name: &[u8], what: &str| {
        Err(format!(
            "location \"{shown}\" cannot be inside the {what} location \"{}\"",
            text(name)
        ))
    };
    match &reader.nodes[outer].kind {
        Kind::Block => (),
        Kind::Exact(name) => within(name, "exact")?,
        Kind::Named(name) => within(name, "named")?,
        around if matches!(kind, Kind::Named(_)) => {
            let _ = around;
            let text = format!("named location \"{shown}\" can be on the server level only");
            return Err(text.into());
        }
        Kind::Prefix(around, _) => {
            if !matches!(kind, Kind::Like(_)) && !name.starts_with(around) {
                let around = text(around);
                return Err(
                    format!("location \"{shown}\" is outside location \"{around}\"").into(),
                );
            }
        }
        Kind::Like(around) if !matches!(kind, Kind::Like(_)) => {
            let around = text(&around.text);
            return Err(format!("location \"{shown}\" is outside location \"{around}\"").into());
        }
        Kind::Like(_) => (),
    }
    let number = reader.nodes.len();
    let around = &mut reader.nodes[outer];
    let is_new = match &kind {
        Kind::Exact(name) => around.exact.insert(name.clone(), number).is_none(),
        Kind::Prefix(name, _) => {
            let is_new = !around.prefixes.iter().any(|(known, _)| known == name);
            around.prefixes.push((name.clone(), number));
            is_new
        }
        Kind::Like(_) => {
            around.patterns.push(number);
            true
        }
        Kind::Named(name) => {
            around.named.entry(name.clone()).or_insert(number);
            true
        }
        Kind::Block => true,
    };
    let server = around.server;
    reader.nodes.push(Node::new(kind, Some(outer), server));
    reader.enter(source, number, LOCATION)?;
    match is_new {
        true => Ok(()),
        false => Err(format!("duplicate location \"{shown}\"").into()),
    }
}
/// The block for the methods that are not named.
fn limit_except(reader: &mut Reader<'_>, source: &mut Source, words: Words<'_>) -> Outcome {
    if reader.nodes[reader.at].limit.is_some() {
        return Err(duplicate("limit_except").into());
    }
    let mut methods = Vec::new();
    for word in words {
        const KNOWN: [&[u8]; 15] = [
            b"GET",
            b"HEAD",
            b"POST",
            b"PUT",
            b"DELETE",
            b"MKCOL",
            b"COPY",
            b"MOVE",
            b"OPTIONS",
            b"PROPFIND",
            b"PROPPATCH",
            b"LOCK",
            b"UNLOCK",
            b"PATCH",
            b"TRACE",
        ];
        let name = word.to_ascii_uppercase();
        if !KNOWN.contains(&&name[..]) {
            return Err(format!("invalid method \"{}\"", text(word)).into());
        }
        if name == b"GET" {
            methods.push(b"HEAD".to_vec());
        }
        methods.push(name);
    }
    let (outer, number) = (reader.at, reader.nodes.len());
    let server = reader.nodes[outer].server;
    reader
        .nodes
        .push(Node::new(Kind::Block, Some(outer), server));
    reader.nodes[outer].limit = Some((methods, number));
    reader.enter(source, number, LIMIT)
}
fn root(reader: &mut Reader<'_>, words: Words<'_>, is_alias: bool) -> Outcome {
    let (name, other) = match is_alias {
        true => ("alias", "root"),
        false => ("root", "alias"),
    };
    if let Some(root) = &reader.nodes[reader.at].said.root {
        if is_alias != matches!(root.strip, Strip::Nothing) {
            return Err(duplicate(name).into());
        }
        let text = format!(
            "{}, \"{other}\" directive was specified earlier",
            duplicate(name)
        );
        return Err(text.into());
    }
    let mut value = reader.path_value(&words[0], false)?;
    let strip = match &reader.nodes[reader.at].kind {
        _ if !is_alias => {
            // The URI begins with a slash of its own.
            let mut parts = value.0.to_vec();
            if let Some(value::Part::Text(text)) = parts.last_mut() {
                text.pop_if(|byte| *byte == b'/');
            }
            value = Value(parts.into());
            Strip::Nothing
        }
        Kind::Exact(name) | Kind::Prefix(name, _) => Strip::Prefix(name.len()),
        Kind::Named(_) => {
            return Err("the \"alias\" directive cannot be used inside the named location".into())
        }
        _ => Strip::Whole,
    };
    // Both are made of the root itself.
    for part in value.0.iter() {
        let own = match part {
            value::Part::Var(value::Var::DocumentRoot) => "document_root",
            value::Part::Var(value::Var::RealpathRoot) => "realpath_root",
            _ => continue,
        };
        let text = format!("the ${own} variable cannot be used in the \"{name}\" directive");
        return Err(text.into());
    }
    reader.said().root = Some(Root { value, strip });
    Ok(())
}
fn internal(reader: &mut Reader<'_>, _: &Source, _: Words<'_>) -> Outcome {
    let node = &mut reader.nodes[reader.at];
    match std::mem::replace(&mut node.internal, true) {
        true => Err(duplicate("internal").into()),
        false => Ok(()),
    }
}
fn try_files(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    if reader.nodes[reader.at].tries.is_some() {
        return Err(duplicate("try_files").into());
    }
    let (last, words) = words.split_last().ok_or("no files")?;
    let mut tries = Vec::new();
    for word in words {
        tries.push(match word.strip_suffix(b"/") {
            Some(path) => Try::Directory(Value::parse(path, &mut reader.names)?),
            None => Try::File(Value::parse(word, &mut reader.names)?),
        });
    }
    let last = match last.strip_prefix(b"=") {
        Some(code) => {
            let code = units::number(code).filter(|code| *code <= 999);
            Fallback::Code(code.ok_or_else(|| format!("invalid code \"{}\"", text(last)))? as u16)
        }
        None => Fallback::To(Value::parse(last, &mut reader.names)?),
    };
    reader.nodes[reader.at].tries = Some(Tries { tries, last });
    Ok(())
}
fn index(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let mut list = reader
        .said()
        .index
        .take()
        .map_or(Vec::new(), |list| list.to_vec());
    for (place, word) in words.iter().enumerate() {
        if word.starts_with(b"/") && place + 1 != words.len() {
            let text = "only the last index in \"index\" directive should be absolute";
            reader.warn(source, text);
        }
        if word.is_empty() {
            return Err("index \"\" in \"index\" directive is invalid".into());
        }
        list.push(Value::parse(word, &mut reader.names)?);
    }
    reader.said().index = Some(Rc::new(list));
    Ok(())
}
fn types(reader: &mut Reader<'_>, source: &mut Source, _: Words<'_>) -> Outcome {
    // A block of the same level adds to what is there, and hides what is further out.
    let mut types = reader
        .said()
        .types
        .take()
        .map_or(Types::new(), |types| (*types).clone());
    reader.read(source, true, &mut |reader, source, words, end| {
        if end == End::Open {
            return Err("unexpected \"{\"".into());
        }
        for ending in &words[1..] {
            let ending = ending.to_ascii_lowercase();
            if let Some(before) = types.insert(ending.clone(), words[0].clone()) {
                reader.warn(source, &format!(
                    "duplicate extension \"{}\", content type: \"{}\", previous content type: \"{}\"",
                    text(&ending), text(&words[0]), text(&before)
                ));
            }
        }
        Ok(())
    })?;
    reader.said().types = Some(Rc::new(types));
    Ok(())
}
fn default_type(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    put(
        &mut reader.said().default_type,
        "default_type",
        Rc::new(words[0].clone()),
    )
}
fn error_page(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let (page, words) = words.split_last().ok_or("no page")?;
    let (answer, words) = match words.split_last() {
        Some((last, before)) if last.starts_with(b"=") && !before.is_empty() => {
            let code = &last[1..];
            let answer = match code {
                b"" => Answer::Own,
                code => {
                    let code = units::number(code).filter(|code| *code <= 999);
                    let wrong = || format!("invalid value \"{}\"", text(last));
                    Answer::Code(code.ok_or_else(wrong)? as u16)
                }
            };
            (answer, before)
        }
        _ => (Answer::Same, words),
    };
    let mut codes = Vec::new();
    for word in words {
        let code = units::number(word).filter(|code| *code != 499);
        let code = code.ok_or_else(|| format!("invalid value \"{}\"", text(word)))?;
        if !(300..=599).contains(&code) {
            return Err(format!("value \"{}\" must be between 300 and 599", text(word)).into());
        }
        // 495 to 497 and 494 stand for a bad request, whose page they have too.
        codes.push(code as u16);
    }
    let to = Value::parse(page, &mut reader.names)?;
    let slot = &mut reader.said().error_page;
    let mut pages = slot.take().map_or(Vec::new(), |pages| {
        Rc::try_unwrap(pages).unwrap_or_default()
    });
    pages.push(ErrorPage { codes, answer, to });
    *slot = Some(Rc::new(pages));
    Ok(())
}
fn rule(reader: &mut Reader<'_>, source: &Source, word: &[u8], allows: bool) -> Outcome {
    let wrong = || format!("invalid parameter \"{}\"", text(word));
    let whom = match word {
        b"all" => Whom::All,
        b"unix:" => Whom::Local,
        word => {
            let ((net, bits), is_whole) = crate::access::parse_network(word).ok_or_else(wrong)?;
            if !is_whole {
                let text = format!("low address bits of {} are meaningless", text(word));
                reader.warn(source, &text);
            }
            Whom::Net(net, bits)
        }
    };
    let slot = &mut reader.said().access;
    let mut rules = slot.take().map_or(Vec::new(), |rules| {
        Rc::try_unwrap(rules).unwrap_or_default()
    });
    rules.push(Rule { allows, whom });
    *slot = Some(Rc::new(rules));
    Ok(())
}
fn auth_basic(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let realm = match &words[0][..] {
        b"off" => None,
        word => Some(Value::parse(word, &mut reader.names)?),
    };
    put(&mut reader.said().auth_basic, "auth_basic", realm)
}
fn keepalive_disable(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let mut found = (false, false);
    for word in words {
        match &word[..] {
            b"none" => found = (false, false),
            b"msie6" => found.0 = true,
            b"safari" => found.1 = true,
            _ => return Err(format!("invalid value \"{}\"", text(word)).into()),
        }
    }
    put(
        &mut reader.said().keepalive_disable,
        "keepalive_disable",
        found,
    )
}
fn keepalive_timeout(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let wrong = || invalid("keepalive_timeout");
    let time = units::time(&words[0]).ok_or_else(wrong)?;
    let header = match words.get(1) {
        Some(word) => Some(units::seconds(word).ok_or_else(wrong)? as u64),
        None => None,
    };
    put(
        &mut reader.said().keepalive_timeout,
        "keepalive_timeout",
        (time, header),
    )
}
fn rate(reader: &mut Reader<'_>, name: &str, word: &[u8], slot: Slot<Value>) -> Outcome {
    let value = Value::parse(word, &mut reader.names)?;
    if value
        .plain()
        .is_some_and(|plain| units::size(plain).is_none())
    {
        return Err(invalid(name).into());
    }
    put(slot(reader.said()), name, value)
}

fn add(reader: &mut Reader<'_>, words: Words<'_>, slot: Slot<Rc<Vec<Added>>>) -> Outcome {
    if words.get(2).is_some_and(|word| word != b"always") {
        return Err(format!("invalid parameter \"{}\"", text(&words[2])).into());
    }
    let value = Value::parse(&words[1], &mut reader.names)?;
    let slot = slot(reader.said());
    let mut list = slot
        .take()
        .map_or(Vec::new(), |list| Rc::try_unwrap(list).unwrap_or_default());
    list.push(Added {
        name: text(&words[0]).into_owned(),
        value,
        always: words.len() == 3,
    });
    *slot = Some(Rc::new(list));
    Ok(())
}
/// What the word of expires says, or nothing for one that says nothing.
pub fn expiry(word: &[u8], is_modified: bool) -> Result<Expires, String> {
    let wrong = || invalid("expires");
    match word {
        b"epoch" if !is_modified => return Ok(Expires::Epoch),
        b"max" if !is_modified => return Ok(Expires::Max),
        b"off" if !is_modified => return Ok(Expires::Off),
        _ => (),
    }
    if let Some(time) = word.strip_prefix(b"@") {
        if is_modified {
            return Err(format!(
                "daily time \"{}\" cannot be used with \"modified\" parameter",
                text(word)
            ));
        }
        let time = units::seconds(time).ok_or_else(wrong)?;
        if time > 86_400 {
            return Err("\"expires\" directive daily time value must be less than 24 hours".into());
        }
        return Ok(Expires::Daily(time));
    }
    let (sign, digits) = match word.split_first() {
        Some((b'-', digits)) => (-1, digits),
        Some((b'+', digits)) => (1, digits),
        _ => (1, word),
    };
    let time = sign * units::seconds(digits).ok_or_else(wrong)?;
    Ok(match is_modified {
        true => Expires::Modified(time),
        false => Expires::After(time),
    })
}
fn expires(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let expires = match words {
        [word] if word.contains(&b'$') => Expires::Variable(Value::parse(word, &mut reader.names)?),
        [word] => expiry(word, false)?,
        [first, word] if first == b"modified" => expiry(word, true)?,
        _ => return Err(invalid("expires").into()),
    };
    put(&mut reader.said().expires, "expires", expires)
}
/// The types of a body that something is for, pages in every case. Each line adds to the one
/// before it.
fn kinds(
    reader: &mut Reader<'_>,
    source: &Source,
    words: Words<'_>,
    slot: Slot<Rc<Kinds>>,
) -> Outcome {
    kinds_beside(reader, source, words, slot, b"text/html")
}
/// The same with another one that is always there.
fn kinds_beside(
    reader: &mut Reader<'_>,
    source: &Source,
    words: Words<'_>,
    slot: Slot<Rc<Kinds>>,
    usual: &[u8],
) -> Outcome {
    let mut list = match slot(reader.said()).as_deref() {
        Some(Kinds::All) => return Ok(()),
        Some(Kinds::These(list)) => list.clone(),
        None => vec![usual.to_vec()],
    };
    let mut all = false;
    for word in words {
        if word == b"*" {
            all = true;
            continue;
        }
        let word = word.to_ascii_lowercase();
        if list.contains(&word) {
            reader.warn(source, &format!("duplicate MIME type \"{}\"", text(&word)));
            continue;
        }
        list.push(word);
    }
    let kinds = if all { Kinds::All } else { Kinds::These(list) };
    *slot(reader.said()) = Some(Rc::new(kinds));
    Ok(())
}
fn gzip_proxied(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let mut set = 0;
    for word in words {
        let bit = [
            ("off", 0),
            ("expired", proxied::EXPIRED),
            ("no-cache", proxied::NO_CACHE),
            ("no-store", proxied::NO_STORE),
            ("private", proxied::PRIVATE),
            ("no_last_modified", proxied::NO_LAST_MODIFIED),
            ("no_etag", proxied::NO_ETAG),
            ("auth", proxied::AUTH),
            ("any", proxied::ANY),
        ];
        set |= choice(word, &bit)?;
    }
    put(&mut reader.said().gzip_proxied, "gzip_proxied", set)
}
fn gzip_disable(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let mut list = Vec::new();
    for word in words {
        list.push(match &word[..] {
            b"msie6" => Browsers::Msie6,
            word => Browsers::Like(Pattern::new(word, true, &mut reader.names)?),
        });
    }
    put(
        &mut reader.said().gzip_disable,
        "gzip_disable",
        Rc::new(list),
    )
}

fn map(reader: &mut Reader<'_>, source: &mut Source, words: Words<'_>) -> Outcome {
    let of = Value::parse(&words[0], &mut reader.names)?;
    let name = variable_name(&words[1])?.to_vec();
    let mut map = Map {
        of,
        names: ServerNames::default(),
        default: Value::text(b""),
        is_volatile: false,
    };
    let (mut has_hostnames, mut has_default) = (false, false);
    reader.read(source, true, &mut |reader, _, words, end| {
        if end == End::Open {
            return Err("unexpected \"{\"".into());
        }
        match words {
            [word] if word == b"hostnames" => {
                has_hostnames = true;
                return Ok(());
            }
            [word] if word == b"volatile" => {
                map.is_volatile = true;
                return Ok(());
            }
            [_, _] => (),
            _ => return Err("invalid number of the map parameters".into()),
        }
        let value = Value::parse(&words[1], &mut reader.names)?;
        let key = &words[0][..];
        if key == b"default" {
            if std::mem::replace(&mut has_default, true) {
                return Err("duplicate default map parameter".into());
            }
            map.default = value;
            return Ok(());
        }
        if let Some(pattern) = key.strip_prefix(b"~") {
            let (pattern, icase) = match pattern.strip_prefix(b"*") {
                Some(pattern) => (pattern, true),
                None => (pattern, false),
            };
            map.names
                .add_pattern(Pattern::new(pattern, icase, &mut reader.names)?, value);
            return Ok(());
        }
        let is_mask = has_hostnames && (key.contains(&b'*') || key.starts_with(b"."));
        // A backslash is for a value that looks like one of the special words.
        let plain = key.strip_prefix(b"\\").unwrap_or(key).to_ascii_lowercase();
        let is_new = match is_mask {
            true if !names::is_valid(&plain) => {
                return Err(format!("invalid hostname or wildcard \"{}\"", text(key)).into())
            }
            true => map.names.add(&plain, value),
            false => map.names.add_exact(plain, value),
        };
        match is_new {
            true => Ok(()),
            false => Err(format!("conflicting parameter \"{}\"", text(key)).into()),
        }
    })?;
    let number = reader.maps.len();
    reader.names.define(&name, value::Source::Map(number))?;
    reader.maps.push(Lookup::Map(map));
    Ok(())
}

fn step(reader: &mut Reader<'_>, step: Step) -> Outcome {
    reader.nodes[reader.at].steps.push(step);
    Ok(())
}
fn set(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = variable_name(&words[0])?;
    let to = target(name, &mut reader.names)?;
    let value = Value::parse(&words[1], &mut reader.names)?;
    step(reader, Step::Set(to, value))
}
fn is_elsewhere(word: &[u8]) -> bool {
    [&b"http://"[..], b"https://", b"$scheme"]
        .iter()
        .any(|start| word.starts_with(start))
}
fn give_back(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let code = units::number(&words[0]).filter(|code| *code <= 999);
    let (code, word) = match (code, words) {
        (Some(code), [_]) => (code as u16, None),
        (Some(code), [_, word]) => (code as u16, Some(word)),
        (None, [word]) if is_elsewhere(word) => (302, Some(word)),
        _ => return Err(format!("invalid return code \"{}\"", text(&words[0])).into()),
    };
    let value = word
        .map(|word| Value::parse(word, &mut reader.names))
        .transpose()?;
    step(reader, Step::Return(code, value))
}
fn rewrite(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let pattern = Pattern::new(&words[0], false, &mut reader.names)?;
    let mut then = match is_elsewhere(&words[1]) {
        true => Then::Redirect(302),
        false => Then::Next,
    };
    if let Some(word) = words.get(2) {
        then = match (&word[..], then) {
            (b"redirect", _) => Then::Redirect(302),
            (b"permanent", _) => Then::Redirect(301),
            (b"last" | b"break", Then::Redirect(_)) => then,
            (b"last", _) => Then::Last,
            (b"break", _) => Then::Break,
            _ => return Err(format!("invalid parameter \"{}\"", text(word)).into()),
        };
    }
    let word = &words[1][..];
    // A question mark at the end keeps the arguments of the request away.
    let (word, keeps_args) = match word.strip_suffix(b"?") {
        Some(word) => (word, false),
        None => (word, true),
    };
    let (path, args) = match word.iter().position(|byte| *byte == b'?') {
        Some(place) => (&word[..place], Some(&word[place + 1..])),
        None => (word, None),
    };
    let to = Value::parse(path, &mut reader.names)?;
    let args = args
        .map(|args| Value::parse(args, &mut reader.names))
        .transpose()?;
    step(
        reader,
        Step::Rewrite(Rewrite {
            pattern,
            to,
            args,
            keeps_args,
            then,
        }),
    )
}
fn condition(reader: &mut Reader<'_>, source: &mut Source, words: Words<'_>) -> Outcome {
    let condition = parse_condition(reader, words)?;
    let (outer, number) = (reader.at, reader.nodes.len());
    let server = reader.nodes[outer].server;
    let inside = match reader.place {
        SERVER => SERVER_IF,
        _ => IF,
    };
    step(reader, Step::If(condition, number))?;
    reader
        .nodes
        .push(Node::new(Kind::Block, Some(outer), server));
    reader.enter(source, number, inside)
}
fn parse_condition(reader: &mut Reader<'_>, words: Words<'_>) -> Result<Condition, String> {
    let wrong = |word: &[u8]| Err(format!("invalid condition \"{}\"", text(word)));
    let mut words = words.to_vec();
    let Some(first) = words[0].strip_prefix(b"(").map(<[u8]>::to_vec) else {
        return wrong(&words[0]);
    };
    match first.is_empty() {
        true => drop(words.remove(0)),
        false => words[0] = first,
    }
    let Some(last) = words.pop() else {
        return wrong(b"(");
    };
    let Some(rest) = last.strip_suffix(b")") else {
        return wrong(&last);
    };
    if !rest.is_empty() {
        words.push(rest.into());
    }
    let Some(first) = words.first() else {
        return wrong(b")");
    };
    let names = &mut reader.names;
    if let Some(name) = first.strip_prefix(b"$") {
        let bare = Value::parse(&[b"$", name].concat(), names)?;
        return match &words[..] {
            [_] => Ok(Condition::True(bare)),
            [_, operator, what] => match &operator[..] {
                b"=" => Ok(Condition::Equal(bare, Value::parse(what, names)?, false)),
                b"!=" => Ok(Condition::Equal(bare, Value::parse(what, names)?, true)),
                b"~" | b"~*" | b"!~" | b"!~*" => {
                    let is_not = operator.starts_with(b"!");
                    let pattern = Pattern::new(what, operator.ends_with(b"*"), names)?;
                    Ok(Condition::Like(bare, pattern, is_not))
                }
                _ => Err(format!("unexpected \"{}\" in condition", text(operator))),
            },
            _ => wrong(first),
        };
    }
    let (is_not, name) = match first.strip_prefix(b"!") {
        Some(name) => (true, name),
        None => (false, &first[..]),
    };
    let test = match name {
        b"-f" => Test::File,
        b"-d" => Test::Directory,
        b"-e" => Test::Exists,
        b"-x" => Test::Executable,
        _ => return wrong(first),
    };
    match &words[..] {
        [_, path] => Ok(Condition::File(
            test,
            reader.path_value(path, false)?,
            is_not,
        )),
        _ => wrong(first),
    }
}
