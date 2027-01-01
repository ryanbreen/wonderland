//! What a configuration says, as the server uses it.
use crate::{
    browser::Modern,
    callers::Demand,
    cgi::Param,
    charset::Table,
    commands::Commands,
    geo::Geo,
    limits::Requests,
    listen::Listener,
    log::{self, Format, LogFile},
    names::ServerNames,
    opened::{self, Links},
    outward::{Named, Outward},
    owned::Owned,
    proxy::{next, Flags, Pass, Swap, To},
    quic::Seed,
    referer::Referers,
    resolver::Resolver,
    sessions::Memory,
    split::Shares,
    status::Staplers,
    tls::Cache,
    upstream::Group,
    userid,
    value::{Names, Pattern, Value, Var},
};
use bu_time::Zone;
use bu_tls::{server::Asks, Version};
use std::{
    cell::RefCell, collections::HashMap, net::IpAddr, ops::RangeInclusive, rc::Rc, time::Duration,
};

/// Where a directive may stand, and what a block is.
pub mod place {
    pub const MAIN: u16 = 1;
    pub const EVENTS: u16 = 2;
    pub const HTTP: u16 = 4;
    pub const SERVER: u16 = 8;
    pub const LOCATION: u16 = 0x10;
    /// An if block of a server, and one of a location.
    pub const SERVER_IF: u16 = 0x20;
    pub const IF: u16 = 0x40;
    pub const LIMIT: u16 = 0x80;
    pub const UPSTREAM: u16 = 0x100;
    pub const STREAM: u16 = 0x200;
    pub const STREAM_SERVER: u16 = 0x400;
    pub const STREAM_UPSTREAM: u16 = 0x800;
    pub const MAIL: u16 = 0x1000;
    pub const MAIL_SERVER: u16 = 0x2000;
}

/// What the servers of a block at the top speak. Each of the three has servers, variables, and
/// formats of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum World {
    #[default]
    Http,
    Stream,
    Mail,
}
impl World {
    /// The places of its servers, and of the servers that its groups have.
    pub fn places(self) -> [u16; 2] {
        match self {
            Self::Http => [place::SERVER, place::UPSTREAM],
            Self::Stream => [place::STREAM_SERVER, place::STREAM_UPSTREAM],
            Self::Mail => [place::MAIL_SERVER, 0],
        }
    }
}

/// How a path comes out of a request.
#[derive(Clone)]
pub enum Strip {
    /// root: the whole of the URI goes behind the value.
    Nothing,
    /// alias: the URI without the first bytes, which the location named.
    Prefix(usize),
    /// alias under a pattern: nothing of the URI goes behind it.
    Whole,
}
#[derive(Clone)]
pub struct Root {
    /// The prefix is a part of it, unless it begins with a variable.
    pub value: Value,
    pub strip: Strip,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Listing {
    Html,
    Xml,
    Json,
    Jsonp,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Since {
    Off,
    Exact,
    Before,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Tokens {
    Off,
    On,
    Build,
}
/// Off, on, or in every case.
#[derive(Clone, Copy, PartialEq)]
pub enum Extent {
    Off,
    On,
    Always,
}

pub struct ErrorPage {
    pub codes: Vec<u16>,
    /// The code of the answer: another one, or what the page itself gives for `=` alone.
    pub answer: Answer,
    pub to: Value,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Answer {
    Same,
    Own,
    Code(u16),
}

/// The addresses of an access rule.
pub enum Whom {
    All,
    Local,
    Net(IpAddr, u8),
}
pub struct Rule {
    pub allows: bool,
    pub whom: Whom,
}

/// The field that says who the client is, in small letters.
pub enum RealHeader {
    /// X-Forwarded-For, all of whose lines count.
    Forwarded,
    /// The header of the PROXY protocol, and no field.
    Proxied,
    Named(Vec<u8>),
}

pub struct Added {
    pub name: String,
    pub value: Value,
    pub always: bool,
}

#[derive(Clone)]
pub enum Expires {
    Off,
    Epoch,
    Max,
    /// So long after the request, or after the file changed.
    After(i64),
    Modified(i64),
    /// At this time of the day.
    Daily(i64),
    Variable(Value),
}

pub struct AccessLog {
    pub file: LogTarget,
    pub format: Rc<Format>,
    pub only: Option<Value>,
}
pub enum LogTarget {
    File(usize),
    /// A path with variables, which is opened for each line, unless open_log_file_cache keeps it.
    Named(Value),
}

/// The types that a filter works on.
#[derive(Clone)]
pub enum Kinds {
    All,
    These(Vec<Vec<u8>>),
}
impl Kinds {
    pub fn has(&self, kind: &[u8]) -> bool {
        // What follows a semicolon belongs to no type.
        let kind = kind.split(|byte| *byte == b';').next().unwrap_or_default();
        match self {
            Self::All => true,
            Self::These(kinds) => kinds
                .iter()
                .any(|known| known.eq_ignore_ascii_case(kind.trim_ascii_end())),
        }
    }
}

pub type Types = HashMap<Vec<u8>, Vec<u8>>;
/// Files that a directive names, which can come more than once.
pub type Paths = Rc<Vec<Vec<u8>>>;

/// What image_filter does with a picture.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PictureWork {
    #[default]
    Off,
    Test,
    Size,
    Rotate,
    Resize,
    Crop,
}
#[derive(Clone, Default)]
pub struct Pictures {
    pub does: PictureWork,
    pub width: Value,
    pub height: Value,
    pub angle: Option<Value>,
}

/// The style sheets that a document goes through, one after the other.
#[derive(Default)]
pub struct Styles(pub Vec<Style>);
#[derive(Clone)]
pub struct Style {
    pub sheet: Rc<bu_xslt::Sheet>,
    /// Its path, for messages.
    pub shown: String,
    /// Words with parameters in them.
    pub params: Vec<Value>,
}
/// A parameter for all style sheets: an expression, or a text as it is.
#[derive(Clone)]
pub struct StyleParam {
    pub name: String,
    pub value: Value,
    pub is_text: bool,
}

macro_rules! settings {
    (
        $said:ident, $settings:ident;
        [$($part:ident: $part_said:ident, $part_settings:ident = $settle:expr;)*]
        $($name:ident: $type:ty = $default:expr;)*
    ) => {
        /// What a block says itself.
        #[derive(Default, Clone)]
        pub struct $said { $(pub $part: $part_said,)* $(pub $name: Option<$type>,)* }
        impl $said {
            /// The same, with what is missing from the block around it.
            pub fn under(&self, outer: &Self) -> Self {
                Self {
                    $($part: self.$part.under(&outer.$part),)*
                    $($name: self.$name.clone().or_else(|| outer.$name.clone()),)*
                }
            }
            pub fn settle(self) -> $settings {
                $settings {
                    $($part: Rc::new($settle(self.$part)),)*
                    $($name: self.$name.unwrap_or_else(|| $default),)*
                }
            }
        }
        pub struct $settings { $(pub $part: Rc<$part_settings>,)* $(pub $name: $type,)* }
    };
}

const fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}
fn kinds(list: &[&str]) -> Rc<Kinds> {
    let list = list.iter().map(|kind| kind.as_bytes().to_vec());
    Rc::new(Kinds::These(list.collect()))
}

// What there is to say of every kind of other server.
settings! {
    SaidOnward, Onward; []
    keeper: Option<Keeper> = None;
    store: Stored = Stored::Nowhere;
    store_access: u32 = 0o600;
    pass_request_headers: bool = true;
    pass_request_body: bool = true;
    hide_header: Rc<Vec<Vec<u8>>> = Rc::default();
    pass_header: Rc<Vec<Vec<u8>>> = Rc::default();
    ignore_headers: u16 = 0;
    connect_timeout: Duration = seconds(60);
    send_timeout: Duration = seconds(60);
    read_timeout: Duration = seconds(60);
    buffering: bool = true;
    request_buffering: bool = true;
    buffer_size: usize = 4096;
    buffers: (usize, usize) = (8, 4096);
    busy_buffers_size: Option<usize> = None;
    max_temp_file_size: u64 = 1 << 30;
    temp_file_write_size: Option<usize> = None;
    temp_path: Folder = Folder::of("");
    intercept_errors: bool = false;
    ignore_client_abort: bool = false;
    limit_rate: u64 = 0;
    bind: Option<(Value, bool)> = None;
    socket_keepalive: bool = false;
    force_ranges: bool = false;
    next_upstream: u16 = next::ERROR | next::TIMEOUT;
    next_upstream_tries: usize = 0;
    next_upstream_timeout: Duration = Duration::ZERO;
    set_header: Rc<Vec<(Vec<u8>, Value)>> = Rc::default();
    param: Rc<Vec<Param>> = Rc::default();
    ssl_protocols: Rc<Vec<Version>> = Rc::new(vec![Version::Tls12, Version::Tls13]);
    ssl_ciphers: Rc<Vec<u8>> = Rc::new(b"DEFAULT".to_vec());
    ssl_conf_command: Commands = Rc::default();
    ssl_name: Option<Value> = None;
    ssl_server_name: bool = false;
    ssl_session_reuse: bool = true;
    ssl_verify: bool = false;
    ssl_verify_depth: usize = 1;
    ssl_trusted_certificate: Option<Vec<u8>> = None;
    ssl_crl: Option<Vec<u8>> = None;
    ssl_certificate: Option<Named> = None;
    ssl_certificate_key: Option<Named> = None;
    ssl_password_file: Option<Vec<u8>> = None;
    tls: Option<Rc<Outward>> = None;
    cache: Option<Value> = None;
    cache_key: Option<Value> = None;
    cache_valid: Rc<Vec<(RangeInclusive<u16>, Duration)>> = Rc::default();
    cache_methods: Rc<Vec<Vec<u8>>> = Rc::new(vec![b"GET".to_vec(), b"HEAD".to_vec()]);
    cache_min_uses: usize = 1;
    cache_use_stale: u16 = 0;
    cache_background_update: bool = false;
    cache_revalidate: bool = false;
    cache_lock: bool = false;
    cache_lock_age: Duration = seconds(5);
    cache_lock_timeout: Duration = seconds(5);
    cache_max_range_offset: Option<u64> = None;
    cache_bypass: Rc<Vec<Value>> = Rc::default();
    no_cache: Rc<Vec<Value>> = Rc::default();
}
// What only the servers of a stream block have.
settings! {
    SaidStream, Stream; []
    preread_buffer_size: usize = 16384;
    preread_timeout: Duration = seconds(30);
    proxy_protocol_timeout: Duration = seconds(30);
    ssl_handshake_timeout: Duration = seconds(60);
    ssl_preread: bool = false;
    ssl_alpn: Rc<Vec<Vec<u8>>> = Rc::default();
    timeout: Duration = seconds(600);
    download_rate: Value = Value::text(b"0");
    upload_rate: Value = Value::text(b"0");
    requests: usize = 0;
    responses: Option<usize> = None;
    half_close: bool = false;
    next_upstream: bool = true;
    has_tls: bool = false;
    says_who: bool = false;
}
/// What a client of a mail server speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mailing {
    Imap,
    Pop3,
    Smtp,
}
/// Whether a client can begin TLS itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upgrade {
    Never,
    Can,
    Must,
}
/// The ways to say who one is, one bit each.
pub mod login {
    pub const PLAIN: u16 = 1;
    pub const LOGIN: u16 = 2;
    pub const APOP: u16 = 4;
    pub const CRAM: u16 = 8;
    pub const EXTERNAL: u16 = 16;
    pub const NONE: u16 = 32;
}
/// The HTTP server that knows the users of a mail server.
pub struct Authority {
    pub address: crate::listen::Address,
    pub host: Vec<u8>,
    pub uri: Vec<u8>,
}
fn words(list: &[&str]) -> Rc<Vec<Vec<u8>>> {
    Rc::new(list.iter().map(|word| word.as_bytes().to_vec()).collect())
}
// What only the servers of a mail block have.
settings! {
    SaidMail, Mail; []
    protocol: Option<Mailing> = None;
    server_name: Option<Rc<Vec<u8>>> = None;
    max_errors: usize = 5;
    timeout: Duration = seconds(60);
    auth_http: Option<Rc<Authority>> = None;
    auth_http_header: Rc<Vec<(Vec<u8>, Vec<u8>)>> = Rc::default();
    auth_http_pass_client_cert: bool = false;
    auth_http_timeout: Duration = seconds(60);
    proxy_buffer: usize = 4096;
    proxy_pass_error_message: bool = false;
    proxy_protocol: bool = false;
    proxy_smtp_auth: bool = false;
    proxy_timeout: Duration = seconds(24 * 3600);
    xclient: bool = true;
    imap_auth: u16 = login::PLAIN;
    imap_capabilities: Rc<Vec<Vec<u8>>> = words(&["IMAP4", "IMAP4rev1", "UIDPLUS"]);
    imap_client_buffer: usize = 4096;
    pop3_auth: u16 = login::PLAIN;
    pop3_capabilities: Rc<Vec<Vec<u8>>> = words(&["TOP", "USER", "UIDL"]);
    smtp_auth: u16 = login::PLAIN | login::LOGIN;
    smtp_capabilities: Rc<Vec<Vec<u8>>> = Rc::default();
    smtp_client_buffer: usize = 4096;
    smtp_greeting_delay: Duration = seconds(0);
    starttls: Upgrade = Upgrade::Never;
    // Where it was said, for a mistake that only shows later.
    starttls_place: Rc<str> = Rc::from("");
}
settings! {
    Said, Settings; [
        mail: SaidMail, Mail = SaidMail::settle;
        stream: SaidStream, Stream = SaidStream::settle;
        proxy: SaidOnward, Onward = |said| settled(said, crate::ANSWERS);
        fastcgi: SaidOnward, Onward = |said| settled(said, crate::FASTCGI);
        uwsgi: SaidOnward, Onward = |said| settled(said, crate::UWSGI);
        scgi: SaidOnward, Onward = |said| settled(said, crate::SCGI);
        grpc: SaidOnward, Onward = |said| settled(as_it_comes(said), crate::ANSWERS);
        memcached: SaidOnward, Onward = |said| settled(only_a_key(said), crate::ANSWERS);
    ]
    root: Root = Root { value: Value::text(b"html"), strip: Strip::Nothing };
    index: Rc<Vec<Value>> = Rc::new(vec![Value::text(b"index.html")]);
    dav_methods: u8 = 0;
    dav_access: u32 = 0o600;
    create_full_put_path: bool = false;
    min_delete_depth: usize = 0;
    default_type: Rc<Vec<u8>> = Rc::new(b"text/plain".to_vec());
    types: Rc<Types> = Rc::new(default_types());
    random_index: bool = false;
    mp4_buffer_size: usize = 512 << 10;
    mp4_max_buffer_size: usize = 10 << 20;
    mp4_start_key_frame: bool = false;
    autoindex: bool = false;
    secure_link: Option<Value> = None;
    secure_link_md5: Option<Value> = None;
    secure_link_secret: Option<Vec<u8>> = None;
    autoindex_exact_size: bool = true;
    autoindex_localtime: bool = false;
    autoindex_format: Listing = Listing::Html;
    etag: bool = true;
    if_modified_since: Since = Since::Exact;
    max_ranges: usize = usize::MAX;
    disable_symlinks: Option<Rc<Links>> = None;
    open_file_cache: Option<Rc<opened::Cache>> = None;
    open_file_cache_valid: Duration = seconds(60);
    open_file_cache_min_uses: usize = 1;
    open_file_cache_errors: bool = false;
    aio: Option<Value> = None;
    directio: Option<u64> = None;
    directio_alignment: usize = 4096;
    read_ahead: usize = 0;
    output_buffers: (usize, usize) = (2, 32768);
    postpone_output: usize = 1460;
    sendfile: bool = false;
    sendfile_max_chunk: usize = 2 << 20;
    tcp_nopush: bool = false;
    tcp_nodelay: bool = true;
    keepalive_timeout: (Duration, Option<u64>) = (seconds(75), None);
    keepalive_requests: usize = 1000;
    keepalive_time: Duration = seconds(3600);
    keepalive_disable: (bool, bool) = (true, false);
    send_timeout: Duration = seconds(60);
    client_header_timeout: Duration = seconds(60);
    client_header_buffer_size: usize = 1024;
    large_client_header_buffers: (usize, usize) = (4, 8192);
    client_max_body_size: u64 = 1 << 20;
    client_body_buffer_size: usize = 16384;
    client_body_timeout: Duration = seconds(60);
    client_body_temp_path: Folder = Folder::of(crate::BODIES);
    client_body_in_file_only: Filed = Filed::Off;
    resolver: Option<Rc<Resolver>> = None;
    resolver_timeout: Duration = seconds(30);
    proxy_http_version: u16 = 10;
    proxy_method: Option<Value> = None;
    proxy_set_body: Option<Value> = None;
    proxy_redirect: Rc<Vec<Swap>> = Rc::new(vec![Swap::Default]);
    proxy_cookie_domain: Rc<Vec<Swap>> = Rc::default();
    proxy_cookie_path: Rc<Vec<Swap>> = Rc::default();
    proxy_cookie_flags: Rc<Vec<Flags>> = Rc::default();
    proxy_cache_convert_head: bool = true;
    fastcgi_index: Option<Vec<u8>> = None;
    fastcgi_split_path_info: Option<Rc<Pattern>> = None;
    fastcgi_keep_conn: bool = false;
    fastcgi_catch_stderr: Paths = Rc::default();
    uwsgi_modifier1: u8 = 0;
    uwsgi_modifier2: u8 = 0;
    uwsgi_string: Vec<u8> = Vec::new();
    memcached_gzip_flag: usize = 0;
    ignore_invalid_headers: bool = true;
    underscores_in_headers: bool = false;
    merge_slashes: bool = true;
    lingering_close: Extent = Extent::On;
    lingering_time: Duration = seconds(30);
    lingering_timeout: Duration = seconds(5);
    reset_timedout_connection: bool = false;
    limit_rate: Value = Value::text(b"0");
    limit_rate_after: Value = Value::text(b"0");
    limit_req: Rc<Vec<Requests>> = Rc::default();
    limit_req_status: u16 = 503;
    limit_req_log_level: Level = Level::Error;
    limit_req_dry_run: bool = false;
    limit_conn: Rc<Vec<(usize, u16)>> = Rc::default();
    limit_conn_status: u16 = 503;
    limit_conn_log_level: Level = Level::Error;
    limit_conn_dry_run: bool = false;
    http2: bool = false;
    http2_max_concurrent_streams: usize = 128;
    http2_body_preread_size: usize = 65536;
    http2_recv_buffer_size: usize = 0;
    http2_chunk_size: usize = 8192;
    http3: bool = true;
    http3_hq: bool = false;
    http3_max_concurrent_streams: usize = 128;
    http3_stream_buffer_size: usize = 65536;
    quic_retry: bool = false;
    quic_gso: bool = false;
    quic_active_connection_id_limit: usize = 2;
    quic_host_key: Option<Rc<Seed>> = None;
    error_page: Rc<Vec<ErrorPage>> = Rc::default();
    recursive_error_pages: bool = false;
    log_not_found: bool = true;
    msie_padding: bool = true;
    msie_refresh: bool = false;
    server_tokens: Tokens = Tokens::On;
    absolute_redirect: bool = true;
    port_in_redirect: bool = true;
    server_name_in_redirect: bool = false;
    chunked_transfer_encoding: bool = true;
    satisfy_any: bool = false;
    auth_request: Option<Rc<Vec<u8>>> = None;
    auth_delay: Duration = Duration::ZERO;
    auth_request_set: Rc<Vec<(Var, Value)>> = Rc::default();
    mirror: Rc<Vec<Vec<u8>>> = Rc::default();
    mirror_request_body: bool = true;
    add_before_body: Rc<Vec<u8>> = Rc::default();
    add_after_body: Rc<Vec<u8>> = Rc::default();
    addition_types: Rc<Kinds> = kinds(&["text/html"]);
    slice: u64 = 0;
    log_subrequest: bool = false;
    access: Rc<Vec<Rule>> = Rc::default();
    set_real_ip_from: Rc<Vec<Rule>> = Rc::default();
    real_ip_header: Rc<RealHeader> = Rc::new(RealHeader::Named(b"x-real-ip".to_vec()));
    real_ip_recursive: bool = false;
    valid_referers: Option<Rc<Referers>> = None;
    auth_basic: Option<Value> = None;
    auth_basic_user_file: Option<Value> = None;
    userid: userid::Mode = userid::Mode::Off;
    userid_name: Rc<Vec<u8>> = Rc::new(b"uid".to_vec());
    userid_domain: Option<Rc<Vec<u8>>> = None;
    userid_path: Rc<Vec<u8>> = Rc::new(b"/".to_vec());
    userid_expires: userid::End = userid::End::Session;
    userid_p3p: Option<Rc<Vec<u8>>> = None;
    userid_mark: Option<u8> = None;
    userid_service: Option<u32> = None;
    userid_flags: userid::Flags = userid::Flags::default();
    uid_reset: Value = Value::default();
    add_header: Rc<Vec<Added>> = Rc::default();
    add_trailer: Rc<Vec<Added>> = Rc::default();
    expires: Expires = Expires::Off;
    charset: Option<Value> = None;
    source_charset: Option<Value> = None;
    override_charset: bool = false;
    charset_types: Rc<Kinds> = kinds(&["text/html", "text/xml", "text/plain",
        "text/vnd.wap.wml", "application/javascript", "application/rss+xml"]);
    image_filter: Option<Rc<Pictures>> = None;
    image_filter_buffer: usize = 1 << 20;
    image_filter_interlace: bool = false;
    image_filter_jpeg_quality: Value = Value::text(b"75");
    image_filter_max_memory: usize = 1 << 29;
    image_filter_max_pixels: usize = 1 << 26;
    image_filter_sharpen: Value = Value::text(b"0");
    image_filter_transparency: bool = true;
    image_filter_webp_quality: Value = Value::text(b"80");
    xml_entities: Option<Rc<bu_xslt::Entities>> = None;
    xslt_documents: Option<Rc<std::path::PathBuf>> = None;
    xslt_last_modified: bool = false;
    xslt_max_memory: usize = 1 << 28;
    xslt_max_size: usize = 10 << 20;
    xslt_max_time: Duration = Duration::from_secs(10);
    xslt_params: Rc<Vec<StyleParam>> = Rc::default();
    xslt_stylesheet: Rc<Styles> = Rc::default();
    xslt_types: Rc<Kinds> = kinds(&["text/xml"]);
    gzip: bool = false;
    gzip_static: Extent = Extent::Off;
    gzip_buffers: (usize, usize) = (32, 4096);
    gunzip: bool = false;
    gunzip_buffers: (usize, usize) = (32, 4096);
    gzip_comp_level: u8 = 1;
    gzip_min_length: u64 = 20;
    gzip_http_version: u16 = 11;
    gzip_proxied: u16 = 0;
    gzip_vary: bool = false;
    gzip_disable: Rc<Vec<Browsers>> = Rc::default();
    modern_browser: Rc<Modern> = Rc::default();
    ancient_browser: Rc<Vec<Vec<u8>>> = Rc::default();
    modern_browser_value: Rc<Vec<u8>> = Rc::new(b"1".to_vec());
    ancient_browser_value: Rc<Vec<u8>> = Rc::new(b"1".to_vec());
    gzip_types: Rc<Kinds> = kinds(&["text/html"]);
    sub_filter: Rc<Vec<(Value, Value)>> = Rc::default();
    sub_filter_once: bool = true;
    sub_filter_last_modified: bool = false;
    sub_filter_types: Rc<Kinds> = kinds(&["text/html"]);
    ssi: bool = false;
    ssi_silent_errors: bool = false;
    ssi_last_modified: bool = false;
    ssi_types: Rc<Kinds> = kinds(&["text/html"]);
    ssi_value_length: usize = 256;
    subrequest_output_buffer_size: usize = 4096;
    ssl_certificate: Rc<Vec<Named>> = Rc::default();
    ssl_certificate_key: Rc<Vec<Named>> = Rc::default();
    ssl_password_file: Option<Vec<u8>> = None;
    ssl_protocols: Rc<Vec<Version>> = Rc::new(vec![Version::Tls12, Version::Tls13]);
    ssl_ciphers: Rc<Vec<u8>> = Rc::new(b"HIGH:!aNULL:!MD5".to_vec());
    ssl_verify_client: Demand = Demand::Off;
    ssl_verify_depth: usize = 1;
    ssl_client_certificate: Option<Vec<u8>> = None;
    ssl_trusted_certificate: Option<Vec<u8>> = None;
    ssl_crl: Option<Vec<u8>> = None;
    ssl_prefer_server_ciphers: bool = false;
    ssl_early_data: bool = false;
    ssl_conf_command: Commands = Rc::default();
    ssl_ecdh_curve: Rc<Vec<u8>> = Rc::new(b"auto".to_vec());
    ssl_dhparam: Option<Vec<u8>> = None;
    ssl_buffer_size: usize = 16384;
    ssl_reject_handshake: bool = false;
    ssl_session_cache: Cache = Cache::None;
    ssl_session_tickets: bool = true;
    ssl_session_ticket_key: Paths = Rc::default();
    ssl_session_timeout: Duration = seconds(300);
    ssl_stapling: bool = false;
    ssl_stapling_file: Option<Vec<u8>> = None;
    ssl_stapling_responder: Option<Vec<u8>> = None;
    ssl_stapling_verify: bool = false;
    ssl_ocsp: Asks = Asks::None;
    ssl_ocsp_responder: Option<Vec<u8>> = None;
    ssl_ocsp_cache: Option<Vec<u8>> = None;
    access_log: Rc<Vec<AccessLog>> = Rc::default();
    open_log_file_cache: Option<Rc<log::Cache>> = None;
    error_log: Rc<Vec<(LogFile, Level)>> = Rc::default();
    rewrite_log: bool = false;
    uninitialized_variable_warn: bool = true;
}

/// The settings for one kind of other server, whose answers go to a folder of their own.
fn settled(mut said: SaidOnward, folder: &str) -> Onward {
    said.temp_path.get_or_insert_with(|| Folder::of(folder));
    said.settle()
}
/// What keeps the answers of another server. Of a cache and a file, the block that is closest to the
/// request has its say, and no block has both.
#[derive(Clone, Copy, PartialEq)]
pub enum Keeper {
    Cache,
    File,
}
/// The file that an answer becomes.
#[derive(Clone)]
pub enum Stored {
    Nowhere,
    /// The one that root or alias has for the request.
    Here,
    At(Value),
}
/// Whether the body of a request is in a file, however small it is.
#[derive(Clone, Copy, PartialEq)]
pub enum Filed {
    Off,
    On,
    /// The file goes when the request is over.
    Clean,
}
/// The settings for a server of gRPC, for which both bodies go on as they come. Only two of the
/// X-Accel fields count for it.
fn as_it_comes(mut said: SaidOnward) -> SaidOnward {
    use crate::proxy::ignored::{BUFFERING, LIMIT_RATE};
    (said.buffering, said.request_buffering) = (Some(false), Some(false));
    *said.ignore_headers.get_or_insert(0) |= BUFFERING | LIMIT_RATE;
    said
}
/// The settings for memcached, which gets a key and nothing else of a request.
fn only_a_key(mut said: SaidOnward) -> SaidOnward {
    said.pass_request_body = Some(false);
    as_it_comes(said)
}
/// How another server is spoken to.
#[derive(Clone, Copy, PartialEq)]
pub enum Protocol {
    Http,
    FastCgi,
    Uwsgi,
    Scgi,
    Grpc,
    Memcached,
}
impl Protocol {
    pub const ALL: [Self; 6] = [
        Self::Http,
        Self::FastCgi,
        Self::Uwsgi,
        Self::Scgi,
        Self::Grpc,
        Self::Memcached,
    ];
    /// Those with settings for answers in memory, in files, and in a cache.
    pub const KEEPING: [Self; 4] = [Self::Http, Self::FastCgi, Self::Uwsgi, Self::Scgi];
    /// What its directives begin with.
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Http => "proxy",
            Self::FastCgi => "fastcgi",
            Self::Uwsgi => "uwsgi",
            Self::Scgi => "scgi",
            Self::Grpc => "grpc",
            Self::Memcached => "memcached",
        }
    }
    /// What an address begins with in the log, without TLS and with it.
    pub fn schemes(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Http => ("http://", Some("https://")),
            Self::FastCgi => ("fastcgi://", None),
            Self::Uwsgi => ("uwsgi://", Some("suwsgi://")),
            Self::Scgi => ("scgi://", None),
            Self::Grpc => ("grpc://", Some("grpcs://")),
            Self::Memcached => ("memcached://", None),
        }
    }
    /// An address without its scheme, which may be missing, and whether that asks for TLS. Where
    /// TLS cannot be had, no address has one.
    pub fn without_scheme(self, word: &[u8]) -> (&[u8], bool) {
        let behind = |scheme: &str| {
            let (start, rest) = word.split_at_checked(scheme.len())?;
            start
                .eq_ignore_ascii_case(scheme.as_bytes())
                .then_some(rest)
        };
        let (plain, Some(safe)) = self.schemes() else {
            return (word, false);
        };
        match (behind(plain), behind(safe)) {
            (Some(rest), _) => (rest, false),
            (None, Some(rest)) => (rest, true),
            (None, None) => (word, false),
        }
    }
    /// The protocols that TLS offers: RFC 7301.
    pub fn offers(self) -> &'static [&'static [u8]] {
        match self {
            Self::Grpc => &[b"h2"],
            _ => &[],
        }
    }
}
impl Said {
    pub fn onward(&mut self, protocol: Protocol) -> &mut SaidOnward {
        match protocol {
            Protocol::Http => &mut self.proxy,
            Protocol::FastCgi => &mut self.fastcgi,
            Protocol::Uwsgi => &mut self.uwsgi,
            Protocol::Scgi => &mut self.scgi,
            Protocol::Grpc => &mut self.grpc,
            Protocol::Memcached => &mut self.memcached,
        }
    }
}

/// Where bodies go that are too large for memory, and whether a directive says so.
#[derive(Clone)]
pub struct Folder(pub Rc<Vec<u8>>, pub bool);
impl Folder {
    fn of(path: &str) -> Self {
        Self(Rc::new(path.into()), false)
    }
}
impl Settings {
    pub fn onward(&self, protocol: Protocol) -> &Rc<Onward> {
        match protocol {
            Protocol::Http => &self.proxy,
            Protocol::FastCgi => &self.fastcgi,
            Protocol::Uwsgi => &self.uwsgi,
            Protocol::Scgi => &self.scgi,
            Protocol::Grpc => &self.grpc,
            Protocol::Memcached => &self.memcached,
        }
    }
    /// The same while nothing but a block has them.
    pub fn onward_mut(&mut self, protocol: Protocol) -> Option<&mut Onward> {
        Rc::get_mut(match protocol {
            Protocol::Http => &mut self.proxy,
            Protocol::FastCgi => &mut self.fastcgi,
            Protocol::Uwsgi => &mut self.uwsgi,
            Protocol::Scgi => &mut self.scgi,
            Protocol::Grpc => &mut self.grpc,
            Protocol::Memcached => &mut self.memcached,
        })
    }
    /// Whether another server takes no body whose size is not known. An application learns the
    /// size from a parameter ahead of the body, and many, such as those in PHP, read no more of it
    /// than that says: RFC 3875 section 4.2.
    pub fn needs_size(&self, protocol: Protocol) -> bool {
        match protocol {
            Protocol::Http => self.proxy_http_version == 10,
            Protocol::FastCgi | Protocol::Uwsgi | Protocol::Scgi => {
                self.onward(protocol).pass_request_body
            }
            Protocol::Grpc | Protocol::Memcached => false,
        }
    }
    /// Whether another server can have the body of a request written to a file.
    pub fn keeps_bodies(&self, protocol: Protocol) -> bool {
        self.onward(protocol).request_buffering || self.needs_size(protocol)
    }
}
impl Onward {
    /// Whether a cache keeps answers. "off" is an empty name.
    pub fn has_cache(&self) -> bool {
        let has_name = self.cache.as_ref().is_some_and(|name| !name.0.is_empty());
        has_name && self.keeper == Some(Keeper::Cache)
    }
    /// Whether answers become files.
    pub fn has_store(&self) -> bool {
        !matches!(self.store, Stored::Nowhere) && self.keeper == Some(Keeper::File)
    }
    /// The same for that of an answer, where X-Accel-Buffering has a say.
    pub fn keeps_answers(&self) -> bool {
        let may_ask = self.ignore_headers & crate::proxy::ignored::BUFFERING == 0;
        let has_files = self.max_temp_file_size > 0 || self.has_cache() || self.has_store();
        has_files && (self.buffering || may_ask)
    }
}

/// The browsers that gzip_disable is about.
pub enum Browsers {
    /// Internet Explorer 4 to 6, but not the one with the first service pack of 2004.
    Msie6,
    Like(Rc<Pattern>),
}

/// The answers to a request with a Via field that gzip_proxied lets the server pack.
pub mod proxied {
    pub const EXPIRED: u16 = 1;
    pub const NO_CACHE: u16 = 2;
    pub const NO_STORE: u16 = 4;
    pub const PRIVATE: u16 = 8;
    pub const NO_LAST_MODIFIED: u16 = 0x10;
    pub const NO_ETAG: u16 = 0x20;
    pub const AUTH: u16 = 0x40;
    pub const ANY: u16 = 0x80;
}

pub fn default_types() -> Types {
    let known = [
        ("html", "text/html"),
        ("gif", "image/gif"),
        ("jpg", "image/jpeg"),
    ];
    let bytes = |text: &str| text.as_bytes().to_vec();
    known
        .iter()
        .map(|(end, kind)| (bytes(end), bytes(kind)))
        .collect()
}

/// The levels of the error log, the gravest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Emerg,
    Alert,
    Crit,
    Error,
    Warn,
    Notice,
    Info,
    Debug,
}
impl Level {
    pub const ALL: [(&'static str, Self); 8] = [
        ("emerg", Self::Emerg),
        ("alert", Self::Alert),
        ("crit", Self::Crit),
        ("error", Self::Error),
        ("warn", Self::Warn),
        ("notice", Self::Notice),
        ("info", Self::Info),
        ("debug", Self::Debug),
    ];
    pub fn name(self) -> &'static str {
        Self::ALL[self as usize].0
    }
}

/// One step of ngx_http_rewrite_module.
pub enum Step {
    Set(Var, Value),
    Return(u16, Option<Value>),
    Break,
    Rewrite(Rewrite),
    If(Condition, usize),
}
pub struct Rewrite {
    pub pattern: Rc<Pattern>,
    pub to: Value,
    /// The arguments of the new URI, if it has any of its own.
    pub args: Option<Value>,
    /// Whether the arguments of the request go behind those.
    pub keeps_args: bool,
    pub then: Then,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Then {
    Next,
    Last,
    Break,
    Redirect(u16),
}
pub enum Condition {
    True(Value),
    Equal(Value, Value, bool),
    Like(Value, Rc<Pattern>, bool),
    File(Test, Value, bool),
}
#[derive(Clone, Copy, PartialEq)]
pub enum Test {
    File,
    Directory,
    Exists,
    Executable,
}

pub enum Try {
    File(Value),
    Directory(Value),
}
pub struct Tries {
    pub tries: Vec<Try>,
    pub last: Fallback,
}
pub enum Fallback {
    Code(u16),
    To(Value),
}

/// What makes the answers of a location.
#[derive(Clone, Copy)]
pub enum Maker {
    /// stub_status.
    Tally,
    /// empty_gif.
    Pixel,
    /// A film in a file, or a part of one.
    Mp4,
    Flv,
}

/// What a server of a stream block does with a connection.
pub enum Content {
    Proxy(To),
    Return(Value),
    /// Give it to the server that listens at this address.
    Pass(Value),
}

/// Which requests a location is for.
pub enum Kind {
    /// The settings of http, of a server, of an if block, or of limit_except.
    Block,
    Exact(Vec<u8>),
    /// A prefix, and whether no pattern may come before it.
    Prefix(Vec<u8>, bool),
    Like(Rc<Pattern>),
    Named(Vec<u8>),
}

/// A block with settings: http, a server, a location, an if, or limit_except.
pub struct Node {
    pub kind: Kind,
    pub outer: Option<usize>,
    pub said: Said,
    pub settings: Rc<Settings>,
    pub steps: Vec<Step>,
    pub tries: Option<Tries>,
    pub internal: bool,
    pub pass: Option<Rc<Pass>>,
    /// What makes its answers in place of files and other servers.
    pub maker: Option<Maker>,
    pub content: Option<Content>,
    /// Whether it is a whole server or location, whose sizes have to fit together.
    pub is_place: bool,
    /// The methods of limit_except, and the block for all others.
    pub limit: Option<(Vec<Vec<u8>>, usize)>,
    pub exact: HashMap<Vec<u8>, usize>,
    /// The longest first.
    pub prefixes: Vec<(Vec<u8>, usize)>,
    pub patterns: Vec<usize>,
    pub named: HashMap<Vec<u8>, usize>,
    pub server: usize,
}
impl Node {
    pub fn new(kind: Kind, outer: Option<usize>, server: usize) -> Self {
        Self {
            kind,
            outer,
            said: Said::default(),
            settings: Rc::new(Said::default().settle()),
            steps: Vec::new(),
            tries: None,
            internal: false,
            pass: None,
            maker: None,
            content: None,
            is_place: false,
            limit: None,
            exact: HashMap::new(),
            prefixes: Vec::new(),
            patterns: Vec::new(),
            named: HashMap::new(),
            server,
        }
    }
}

pub struct Server {
    pub node: usize,
    pub names: Vec<Vec<u8>>,
    /// The same, for a look at a host.
    pub matches: ServerNames<()>,
    /// Where its block begins, for messages.
    pub place: String,
}
impl Server {
    /// The value of $server_name.
    pub fn name(&self) -> &[u8] {
        self.names.first().map_or(b"", |name| name)
    }
}

/// What gives a variable its value.
pub enum Lookup {
    Map(Map),
    Geo(Geo),
    /// Shares of the keys that the text gives.
    Split(Value, Shares),
}
pub struct Map {
    pub of: Value,
    pub names: ServerNames<Value>,
    pub default: Value,
    pub is_volatile: bool,
}

#[derive(Default)]
pub struct Main {
    pub daemon: Option<bool>,
    pub master: Option<bool>,
    pub workers: Option<usize>,
    pub connections: Option<usize>,
    pub multi_accept: Option<bool>,
    pub uses_poll: Option<bool>,
    pub pid: Option<Vec<u8>>,
    pub user: Option<User>,
    pub files: Option<u64>,
    pub core: Option<u64>,
    pub priority: Option<i32>,
    pub processors: Option<Vec<Vec<bool>>>,
    pub directory: Option<Vec<u8>>,
    pub shutdown: Option<Duration>,
    pub error_log: Option<Rc<Vec<(LogFile, Level)>>>,
    /// The pools of thread_pool.
    pub pools: Vec<Rc<Pool>>,
    /// The clients of debug_connection.
    pub debugged: Vec<Rule>,
    /// Whether a connection to a server can come from an address that this machine does not have.
    pub is_transparent: bool,
}
/// Threads that read files.
#[derive(Clone, Debug, PartialEq)]
pub struct Pool {
    pub name: Vec<u8>,
    pub threads: usize,
    /// How many tasks may wait for a thread.
    pub most: usize,
}
impl Main {
    /// How many processes serve. Without a master there is one, whatever worker_processes says.
    pub fn workers(&self) -> usize {
        match self.master {
            Some(false) => 1,
            _ => self.workers.unwrap_or(1),
        }
    }
    /// How many connections each of them can have.
    pub fn most_connections(&self) -> usize {
        self.connections.unwrap_or(512)
    }
}
#[derive(Clone)]
pub struct User {
    pub name: Vec<u8>,
    pub uid: u32,
    pub gid: u32,
    pub groups: Vec<u32>,
}

/// A configuration that was read, with its open files and sockets. All that a reload makes is in
/// here, so that one that fails is undone when this goes away.
pub struct Config {
    pub world: World,
    /// The other two, as far as there are any. What they share is the same everywhere.
    pub others: Vec<Rc<Config>>,
    pub main: Rc<Main>,
    pub nodes: Vec<Node>,
    pub servers: Vec<Server>,
    pub maps: Vec<Lookup>,
    pub charsets: Rc<Vec<Table>>,
    pub names: Names,
    /// What the variables with a prefix stand for, by their numbers.
    pub stands: Vec<Option<Var>>,
    /// Those of all of them.
    pub listeners: Rc<Vec<Listener>>,
    /// The other servers, by the numbers that proxy_pass has.
    pub groups: Vec<Rc<Group>>,
    /// What the workers share.
    pub memory: Rc<Memory>,
    /// What authorities say of the certificates of the servers.
    pub staplers: Staplers,
    /// Whether there are private keys in the memory of this process.
    pub has_keys: bool,
    /// The pid file, once it is written.
    pub pid: RefCell<Option<Rc<Owned>>>,
    pub logs: Rc<crate::log::Files>,
    pub prefix: Vec<u8>,
    pub zone: Zone,
    pub hostname: Vec<u8>,
}
impl Config {
    /// This one, and the others that belong to it.
    pub fn all(&self) -> impl Iterator<Item = &Config> {
        std::iter::once(self).chain(self.others.iter().map(|own| &**own))
    }
    /// The part of it for the servers of a kind.
    pub fn of(self: &Rc<Self>, world: World) -> &Rc<Self> {
        let mut others = self.others.iter();
        others.find(|own| own.world == world).unwrap_or(self)
    }
    /// Whether anybody else still needs this one, or a part of it.
    pub fn is_used(self: &Rc<Self>) -> bool {
        std::iter::once(self)
            .chain(&self.others)
            .any(|own| Rc::strong_count(own) > 1)
    }
    /// The settings of a server, outside of its locations.
    pub fn settings(&self, server: usize) -> Rc<Settings> {
        Rc::clone(&self.nodes[self.servers[server].node].settings)
    }
    /// Give up the sockets and the pid file, though requests may still go on under this
    /// configuration. What another one shares stays.
    pub fn close(&self) {
        self.listeners.iter().for_each(Listener::close);
        self.pid.take();
    }
}
