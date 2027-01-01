<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/teapot.conf.5. Do not edit it by hand. -->

# teapot.conf

Settings of the web server teapot, which are those of nginx.conf.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Description](#description) · [The server itself](#the-server-itself) · [Sites and files](#sites-and-files) · [Answers](#answers) · [Requests and connections](#requests-and-connections) · [Other servers](#other-servers) · [Https](#https) · [Http/2](#http2) · [Http/3](#http3) · [Streams](#streams) · [Mail](#mail) · [Logs](#logs) · [Variables](#variables) · [Limits](#limits) · [Related](#related)

## Examples

A site with pages that a program made, whose addresses have no ending, and with files that never change. Wonderland brings no mime.types, so the example has its own types. With Debian's file beside the configuration, include mime.types; can stand in their place:

```
user www-data;
worker_processes auto;
events {}
http {
    types {
        text/html html;
        text/css css;
        text/javascript js;
        image/svg+xml svg;
        image/jpeg jpg;
        font/woff2 woff2;
    }
    sendfile on;
    tcp_nopush on;
    gzip on;
    gzip_types text/css image/svg+xml;
    server {
        listen 80;
        listen [::]:80;
        server_name example.org www.example.org;
        root /srv/site;
        error_page 404 /404.html;
        location / {
            try_files $uri $uri.html $uri/ =404;
        }
        location /assets/ {
            expires 1y;
            add_header Cache-Control immutable;
        }
        location = /old {
            return 301 /new;
        }
    }
}
```

The same site over [Https](#https) and [Http/2](#http2), with the files that [waxseal(1)](waxseal.md), our Certbot, writes. The first server sends everyone else there:

```
server {
    listen 80;
    listen [::]:80;
    server_name example.org;
    return 301 https://$host$request_uri;
}
server {
    listen 443 ssl;
    listen [::]:443 ssl;
    http2 on;
    server_name example.org;
    ssl_certificate /etc/letsencrypt/live/example.org/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/example.org/privkey.pem;
    ssl_session_cache shared:sites:10m;
    ssl_session_timeout 1d;
    add_header Strict-Transport-Security "max-age=31536000" always;
    root /srv/site;
}
```

A site on a small machine, where one address may have ten pages a second, and twenty more at once as a browser asks for them, and ten connections at a time:

```
limit_req_zone $binary_remote_addr zone=pages:1m rate=10r/s;
limit_conn_zone $binary_remote_addr zone=clients:1m;
limit_req_status 429;
limit_conn_status 429;
server {
    listen 80;
    root /srv/site;
    limit_req zone=pages burst=20 nodelay;
    limit_conn clients 10;
}
```

A site whose pages under /app/ come from an application with two servers, and a third one for the time when neither answers. The map is for WebSocket, and leaves the connections to the servers open for other requests:

```
map $http_upgrade $connection_upgrade {
    default upgrade;
    "" "";
}
upstream app {
    server 127.0.0.1:3000 weight=2;
    server 127.0.0.1:3001;
    server unix:/run/app-spare.sock backup;
    keepalive 16;
}
server {
    listen 80;
    root /srv/site;
    location /app/ {
        proxy_pass http://app/;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
    }
}
```

A site in PHP, which php-fpm runs. Wonderland brings neither `fastcgi_params` nor fastcgi.conf, which many configurations include. These lines can be either file, or stand in the location. They have what PHP needs, and what RFC 3875 and the frameworks ask for:

```
fastcgi_param QUERY_STRING      $query_string;
fastcgi_param REQUEST_METHOD    $request_method;
fastcgi_param CONTENT_TYPE      $content_type;
fastcgi_param CONTENT_LENGTH    $content_length;
fastcgi_param SCRIPT_NAME       $fastcgi_script_name;
fastcgi_param SCRIPT_FILENAME   $document_root$fastcgi_script_name;
fastcgi_param REQUEST_URI       $request_uri;
fastcgi_param DOCUMENT_URI      $document_uri;
fastcgi_param DOCUMENT_ROOT     $document_root;
fastcgi_param SERVER_PROTOCOL   $server_protocol;
fastcgi_param REQUEST_SCHEME    $scheme;
fastcgi_param HTTPS             $https if_not_empty;
fastcgi_param GATEWAY_INTERFACE CGI/1.1;
fastcgi_param SERVER_SOFTWARE   teapot/$nginx_version;
fastcgi_param SERVER_ADDR       $server_addr;
fastcgi_param SERVER_PORT       $server_port;
fastcgi_param SERVER_NAME       $server_name;
fastcgi_param REMOTE_ADDR       $remote_addr;
fastcgi_param REMOTE_PORT       $remote_port;
fastcgi_param REDIRECT_STATUS   200;
```

With them in fastcgi.conf, beside the configuration, this is the site. `try_files` lets PHP have only files that are there. It also changes the URI, so set keeps the end of it before that:

```
server {
    listen 80;
    root /srv/site;
    index index.php;
    client_max_body_size 32m;
    location / {
        try_files $uri $uri/ /index.php?$args;
    }
    location ~ \.php(/|$) {
        fastcgi_split_path_info ^(.+?\.php)(/.*)$;
        set $rest $fastcgi_path_info;
        try_files $fastcgi_script_name =404;
        include fastcgi.conf;
        fastcgi_param PATH_INFO $rest;
        fastcgi_pass unix:/run/php/php-fpm.sock;
    }
}
```

A site in Python, which uwsgi `--plugin` python3 `--wsgi-file` app.py `--socket` `/run/app.sock` runs. Files below /static/ need no Python. An application of SCGI needs the same lines with `scgi_` in place of `uwsgi_`, and `scgi_param` SCGI 1:

```
server {
    listen 80;
    client_max_body_size 20m;
    location /static/ {
        root /srv/app;
    }
    location / {
        uwsgi_pass unix:/run/app.sock;
        uwsgi_param REQUEST_METHOD  $request_method;
        uwsgi_param PATH_INFO       $document_uri;
        uwsgi_param QUERY_STRING    $query_string;
        uwsgi_param REQUEST_URI     $request_uri;
        uwsgi_param CONTENT_TYPE    $content_type;
        uwsgi_param CONTENT_LENGTH  $content_length;
        uwsgi_param SERVER_PROTOCOL $server_protocol;
        uwsgi_param SERVER_NAME     $server_name;
        uwsgi_param SERVER_PORT     $server_port;
        uwsgi_param REMOTE_ADDR     $remote_addr;
        uwsgi_param REQUEST_SCHEME  $scheme;
        uwsgi_param HTTPS           $https if_not_empty;
    }
}
```

A gRPC server behind TLS. A call may be silent for an hour, one that the server cannot take gets the status that gRPC has for that, and other calls go to a second server by the name of their service:

```
upstream calls {
    server 127.0.0.1:50051;
    keepalive 16;
}
server {
    listen 443 ssl;
    http2 on;
    server_name rpc.example.com;
    ssl_certificate     /etc/ssl/rpc.pem;
    ssl_certificate_key /etc/ssl/rpc.key;
    location / {
        grpc_pass grpc://calls;
        grpc_read_timeout 1h;
        error_page 502 504 = @unavailable;
    }
    location /billing.Billing/ {
        grpc_pass grpcs://billing.example.com:443;
        grpc_ssl_server_name on;
        grpc_ssl_verify on;
        grpc_ssl_trusted_certificate /etc/ssl/certs/ca-certificates.crt;
    }
    location @unavailable {
        default_type application/grpc;
        add_header grpc-status 14 always;
        add_header grpc-message unavailable always;
        return 204;
    }
}
```

The same site behind a load balancer with the address 10.0.0.2. Its pages show the address of the client's own machine to the application and in the log, and only the machine itself sees how busy the server is:

```
set_real_ip_from 10.0.0.2;
real_ip_header X-Forwarded-For;
geo $is_office {
    default 0;
    192.0.2.0/24 1;
}
server {
    listen 80;
    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Office $is_office;
    }
    location = /status {
        stub_status;
        allow 127.0.0.1;
        deny all;
    }
}
```

The same for a load balancer that passes connections on as they are, also those with TLS, and speaks the PROXY protocol:

```
server {
    listen 443 ssl proxy_protocol;
    server_name example.org;
    set_real_ip_from 10.0.0.2;
    real_ip_header proxy_protocol;
    root /srv/site;
}
```

Downloads whose links end. The page that gives out a link makes its sum with echo `-n` '1798761600/files/a.zip WORD' | openssl md5 `-binary` | openssl base64 | tr +/ -\_ | tr `-d` = and the link is then `/files/a.zip?sum=SUM&until=1798761600`:

```
location /files/ {
    secure_link $arg_sum,$arg_until;
    secure_link_md5 "$secure_link_expires$uri WORD";
    if ($secure_link = "") { return 403; }
    if ($secure_link = "0") { return 410; }
}
```

One in ten clients gets the new page, and always the same ones:

```
split_clients "$remote_addr$http_user_agent" $page {
    10% /new.html;
    * /index.html;
}
server {
    listen 80;
    root /srv/site;
    location = / { rewrite ^ $page last; }
}
```

A site for people and machines with a certificate of your own authority, and an application that learns who they are:

```
server {
    listen 443 ssl;
    server_name office.example.org;
    ssl_certificate office.pem;
    ssl_certificate_key office.key;
    ssl_client_certificate authority.pem;
    ssl_crl authority.crl;
    ssl_verify_client optional;
    error_page 495 =403 /wrong-certificate.html;
    location / {
        if ($ssl_client_verify != SUCCESS) { return 403; }
        proxy_pass http://127.0.0.1:3000;
        proxy_set_header X-User $ssl_client_s_dn;
        proxy_set_header X-Certificate $ssl_client_escaped_cert;
    }
    location = /wrong-certificate.html { root /srv/pages; }
}
```

A server whose address changes from time to time, which is looked up again when the answer of the name server has run out:

```
resolver 10.0.0.53 ipv6=off;
resolver_timeout 5s;
location /shop/ {
    set $shop shop.example.org;
    proxy_pass http://$shop:8080;
}
```

A location whose requests go to a server elsewhere, over [Https](#https) and only if its certificate is right:

```
location /api/ {
    proxy_pass https://api.example.org/;
    proxy_ssl_server_name on;
    proxy_ssl_verify on;
    proxy_ssl_verify_depth 2;
    proxy_ssl_trusted_certificate /etc/ssl/certs/ca-certificates.crt;
}
```

Pictures of another server, which are files here once somebody has asked for them:

```
location /pictures/ {
    root /srv/copies;
    error_page 404 = @pictures;
}
location @pictures {
    internal;
    proxy_pass http://10.0.0.5;
    proxy_set_header Accept-Encoding "";
    root /srv/copies;
    proxy_store on;
    proxy_store_access group:rw all:r;
    proxy_temp_path /srv/copies.new;
}
```

Uploads that a program reads from their files, so that they do not go to it over the connection:

```
location /upload {
    client_body_in_file_only clean;
    client_body_temp_path /srv/uploads;
    client_max_body_size 1g;
    proxy_pass_request_body off;
    proxy_set_header X-File $request_body_file;
    proxy_pass http://127.0.0.1:3000;
}
```

Pages from memcached, and from the program that makes them where memcached has none, or does not answer:

```
location /articles/ {
    set $memcached_key "page:$uri$is_args$args";
    memcached_pass 127.0.0.1:11211;
    default_type text/html;
    error_page 404 502 504 = @program;
}
location @program { proxy_pass http://127.0.0.1:3000; }
```

A location that another server decides about, which also says who the client is:

```
location /private/ {
    auth_request /auth;
    auth_request_set $user $upstream_http_x_user;
    proxy_set_header X-User $user;
    proxy_pass http://127.0.0.1:3000;
}
location = /auth {
    internal;
    proxy_pass http://127.0.0.1:4000/check;
    proxy_set_header X-Original-URI $request_uri;
}
```

A folder that people with a password can write to, with curl `-u` NAME `-T` FILE `https://example.org/drop/` and with programs that speak WebDAV:

```
location /drop/ {
    root /srv;
    auth_basic drop;
    auth_basic_user_file /etc/nginx/drop.users;
    dav_methods PUT DELETE MKCOL COPY MOVE;
    dav_access group:rw all:r;
    client_max_body_size 1g;
    client_body_temp_path /srv/drop.new;
    autoindex on;
}
```

A location that keeps the answers of its server, and still has them for a day while the server is gone:

```
proxy_cache_path /var/cache/nginx levels=1:2 keys_zone=pages:10m
    inactive=1d max_size=1g;
server {
    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_cache pages;
        proxy_cache_valid 200 10m;
        proxy_cache_valid 404 1m;
        proxy_cache_use_stale error timeout updating http_502 http_503;
        proxy_cache_background_update on;
        proxy_cache_lock on;
        proxy_cache_bypass $cookie_session;
        proxy_no_cache $cookie_session;
        add_header X-Cache $upstream_cache_status;
    }
}
```

Large files of another server, kept in slices of 1 MB:

```
proxy_cache_path /var/cache/nginx/films keys_zone=films:10m max_size=50g;
server {
    location /films/ {
        slice 1m;
        proxy_pass http://127.0.0.1:3000;
        proxy_set_header Range $slice_range;
        proxy_cache films;
        proxy_cache_key $uri$is_args$args$slice_range;
        proxy_cache_valid 200 206 1h;
    }
}
```

A log that shows which requests come from the same client, and a line below each page:

```
log_format visits '$time_iso8601 $uid_got$uid_set "$request" $status';
server {
    root /var/www/html;
    access_log /var/log/nginx/visits.log visits;
    userid on;
    userid_expires 365d;
    userid_flags httponly samesite=lax;
    add_after_body /below.html;
}
```

Pages in files with parts that applications make, with a text for a part that fails:

```
location / {
    root /var/www/html;
    ssi on;
}
location /parts/ { proxy_pass http://127.0.0.1:8080; }
```

A page there, index.html, can then have:

```
<!--# block name="none" -->No news.<!--# endblock -->
<!--# include virtual="/parts/news?user=$cookie_user" stub="none" -->
<!--# if expr="$arg_lang = /^de/" -->Hallo
<!--# else -->Hello<!--# endif -->
```

Films that a player can begin anywhere, with at most 500 KB a second behind the first megabyte, and another page for old browsers:

```
modern_browser unlisted;
ancient_browser "MSIE ";
location /films/ {
    root /var/www;
    mp4;
    mp4_start_key_frame on;
    limit_rate_after 1m;
    limit_rate 500k;
}
location = /watch {
    if ($ancient_browser) { rewrite ^ /old.html break; }
    root /var/www/html;
}
```

Clients of a database and of TLS that go to other servers. Who asks for mail.example.org gets the server for that, without an end to TLS here, and all others get the site in http at port 8443:

```
stream {
    upstream database {
        least_conn;
        server 10.0.0.11:5432;
        server 10.0.0.12:5432 backup;
    }
    server {
        listen 5432;
        allow 10.0.0.0/8;
        deny all;
        proxy_pass database;
    }
    map $ssl_preread_server_name $site {
        mail.example.org 10.0.0.20:443;
        default          127.0.0.1:8443;
    }
    server {
        listen 443;
        ssl_preread on;
        proxy_pass $site;
    }
}
```

Mail for users whose mailboxes are on several servers, where only clients with TLS can log in:

```sh
mail {
    server_name mail.example.org;
    auth_http 127.0.0.1:9000/auth;
    ssl_certificate /etc/letsencrypt/live/example.org/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/example.org/privkey.pem;
    server { listen 143; protocol imap; starttls only; }
    server { listen 993 ssl; protocol imap; }
    server { listen 587; protocol smtp; starttls only; }
}
```

## Description

[teapot(8)](teapot.md), our nginx, reads `/etc/nginx/nginx.conf`, or the file that `-c` names. A configuration that was written for nginx works unchanged if this page has its directives. A simple directive is a name and its words, and ends with a semicolon. A block directive has other directives between braces in place of the semicolon. Spaces, tabs, and ends of lines separate words, and # begins a comment where a word could begin.

Quotes of either kind keep a word with spaces together. A backslash keeps the next character from ending a word or a quoted text. In quotes and outside, \\t, \\r, and \\n are a tab, a carriage return, and a line feed.

A size is a number of bytes, or one with k or m behind it. Only `client_max_body_size`, `worker_rlimit_core`, `proxy_cache_max_range_offset`, the same for fastcgi, uwsgi, and scgi, and the `max_size` and `min_free` of a cache can have g as well, as in the original. A time has ms, s, m, h, d, w, M (30 days), or y behind each of its numbers, as in 1h 30m, and is in seconds without them. on and off say whether something is done.

`include FILE` may stand anywhere, and puts the directives of FILE there. With \*, ?, or \[ in it, it stands for all files that match, in the order of their names, or none.

A block takes the settings of the block around it, and what it says itself comes in place of them. Directives that can be there several times, such as `add_header`, `error_page`, allow, and `access_log`, come in place of all of those further out.

A directive that is not on this page stops the start, with an error that names the file and the line. So does a value that this page does not name. Only `send_lowat`, `proxy_send_lowat`, and `fastcgi_send_lowat` are passed over, with a warning that they are not supported, and so is a `load_module` for something other than mail, streams, pictures, and style sheets. Nothing is left out without a word.

### Blocks

- **`events { }`**\
  The settings of connections. The block has to be there, and may be empty.

- **`http { }`**\
  Everything about HTTP. It has servers, and settings for all of them.

- **`stream { }`**\
  Servers that pass on connections and datagrams of any kind (see [Streams](#streams)).

- **`mail { }`**\
  Servers that send clients of IMAP, POP3, and SMTP to the server with their mailbox (see [Mail](#mail)).

- **`server { }`**\
  One site: its addresses, its names, and its locations.

- **`location [=|~|~*|^~] URI { }`**\
  Settings for the requests whose URI fits. It can be in a server and in another location.

- **`location @NAME { }`**\
  A location that only `error_page`, `try_files`, and X-Accel-Redirect lead to.

- **`limit_except METHOD ... { }`**\
  In a location: allow, deny, `auth_basic`, `auth_basic_user_file`, `access_log`, and `proxy_pass` for all other methods. `fastcgi_pass`, `uwsgi_pass`, `scgi_pass`, `grpc_pass`, and `memcached_pass` cannot stand there. GET includes HEAD. A request with another method gets none of the steps of the location, such as return and rewrite, and no `try_files`.

- **`if (CONDITION) { }`**\
  In a server and a location: settings and steps for the requests for which CONDITION holds. It is a variable, which holds unless it is empty or 0; `$VARIABLE` = TEXT or != TEXT; `$VARIABLE` \~ PATTERN, or \~\* without regard to case; or `-f`, `-d`, `-e`, or `-x` and the path of a file, a directory, one of either, or an executable one. A ! ahead of \~, \~\*, and the last four turns them around.

- **`types { TYPE ENDING ...; }`**\
  The type of a file by the ending of its name. Without it, html, gif, and jpg are known.

- **`map SOURCE $VARIABLE { VALUE RESULT; ... }`**\
  In http: gives `$VARIABLE` the RESULT of the VALUE that SOURCE has. A VALUE with \~ or \~\* ahead of it is a pattern. default has the result for all others, hostnames lets names with a star at one end match, and volatile works the result out for each use. A backslash ahead of a value that is one of these words, or that begins with \~, takes it as it is.

- **`geo [$SOURCE] $VARIABLE { NETWORK RESULT; ... }`**\
  In http: gives `$VARIABLE` the RESULT of the smallest NETWORK that the address of the client is in, or that in `$SOURCE`. default has the result for all others, and delete takes a NETWORK out that stands above it. With proxy NETWORK, a client from there is one that X-Forwarded-For names, and `proxy_recursive` goes on to the last address there that is from no such network. With ranges as the first line, each NETWORK is a range of IPv4 addresses, as in 10.0.0.1-10.0.0.9.

- **`split_clients TEXT $VARIABLE { SHARE% RESULT; ... * RESULT; }`**\
  In http: gives `$VARIABLE` one of several RESULTs, always the same for the same TEXT, and each for its SHARE of all texts, such as 0.5%. A star has what is left. Without it, the value is empty for those.

### Which server answers

Of the servers with the address and the port of the connection, the one whose name the request asks for in its Host field: first by the whole name, then by the longest name that begins with a star, then by the longest that ends with one, and then by the first pattern. If none has it, the server with `default_server` answers, or else the first one.

### Which location counts

teapot takes %XX in the URI apart, resolves . and .. in it, and makes one slash of several. A location with = counts if it is the whole URI. Of the others without a pattern, the longest that the URI begins with is kept. If it has ^\~, it counts. Otherwise the first pattern that matches counts, in the order of the file, and then the one that was kept. In a location with others in it, the same happens again.

A path with a .. that comes from the URI, a group, or a variable is refused, also when set or map gave the variable its value. That goes for root, alias, `try_files`, `auth_basic_user_file`, and `access_log`. A .. that stands in the directive itself is fine.

## The server itself

These stand at the top of the file.

- **`daemon on|off`**\
  Go into the background (default on).

- **`error_log FILE|stderr|syslog:PARAMETERS|memory:SIZE [LEVEL]`**\
  Where messages go, also in http, server, and location. syslog: sends them to a daemon (see `Logs to syslog`), and memory: keeps the last SIZE bytes, at least 32k, in the memory of each process, where only a debugger finds them. LEVEL is debug, info, notice, warn, error (the default), crit, alert, or emerg, and messages below it are left out. It can be there several times. A control character in a message becomes a question mark. In a name or a line that a client sent, a quote becomes \\x22 and a backslash \\x5C, so that a client cannot write other parts of the line.

- **`master_process on|off`**\
  Whether there are workers (default on). Without them, one process does everything, for a system with little room, whatever `worker_processes` says. A reload does not change it.

- **`pid FILE`**\
  The file with the number of the master (default `/run/nginx.pid`). At the start, or at the reload that first names a method in `dav_methods`, the server also makes a file beside it, whose name is gone at once. Where it cannot, it does not start, or keeps the configuration that it had.

- **`user NAME [GROUP]`**\
  The account of the workers (default nobody), and their group (default the group of that name). Only root can say so.

- **`worker_processes NUMBER|auto`**\
  How many workers there are (default 1), or one for each processor. Zero is an error, since nobody would answer.

- **`worker_cpu_affinity MASK ...|auto [MASK]`**\
  The processors of each worker, as a row of 0 and 1 with the first processor at its right end.

- **`worker_priority NUMBER`**\
  The nice value of the workers (default 0).

- **`worker_rlimit_nofile NUMBER`**, **`worker_rlimit_core SIZE`**\
  The most files that a worker may have open, and the largest core file.

- **`worker_shutdown_timeout TIME`**\
  How long a worker that ends waits for its connections (default for ever).

- **`working_directory DIRECTORY`**\
  The directory in which the workers run.

- **`thread_pool NAME threads=NUMBER [max_queue=NUMBER]`**\
  Threads of each worker that read files, for aio, and how many reads may wait for one of them (default 65536). A worker reads what is beyond that itself, where the original ends the answer. The pool default is there without this line, with 32 threads. What clients change by WebDAV has threads of its own.

- **`load_module FILE`**\
  What the modules of nginx do is a part of this program, as far as this page has it. `ngx_stream_module.so`, `ngx_mail_module.so`, `ngx_http_image_filter_module.so`, and `ngx_http_xslt_filter_module.so` are here as a whole, so a line for them does nothing. For another FILE, a warning says that it is not loaded, and if it is not there, that is an error. Debian has such lines in `/etc/nginx/modules-enabled`.

These stand in events.

- **`worker_connections NUMBER`**\
  How many connections one worker may have (default 512). When there are no more, one that waits for another request is closed for a new one.

- **`multi_accept on|off`**\
  Whether a worker accepts all new connections at once (default off).

- **`use epoll|poll`**\
  How a worker waits. The default is epoll on Linux and Breenix, and poll elsewhere.

- **`debug_connection ADDRESS|NETWORK|NAME|unix:`**\
  Write all messages about the clients from there, whatever level `error_log` has. It can be there several times. This program has no messages of the level debug, so these are the ones from info on.

## Sites and files

- **`listen ADDRESS[:PORT]|PORT|unix:PATH [WORD ...]`**\
  In a server: where it listens (default port 80, or 8000 for a user other than root). An IPv6 address stands in brackets. `default_server` makes the server the one that answers for unknown names. The other words are for the address, and have to say the same where several of its listen lines have them: `backlog=NUMBER`, bind, deferred, `fastopen=NUMBER`, `ipv6only=on|off` (default on), `rcvbuf=SIZE`, reuseport, `sndbuf=SIZE`, and `so_keepalive=on|off|[IDLE]:[INTERVAL]:[COUNT]`. With reuseport, each worker has a socket of its own, and the system shares the clients out. With ssl, clients have to use [Https](#https) there, for all servers with that address (see [Https](#https) below). http2 is an old form of the directive http2, for all servers with that address, and brings a warning. With quic, clients of [Http/3](#http3) come there, over UDP, beside a line with ssl for the same port (see [Http/3](#http3) below). With `proxy_protocol`, each connection to that address has to begin with a header of the PROXY protocol, version 1 or 2, as load balancers send it (see `real_ip_header` below).

- **`server_name NAME ...`**\
  In a server: its names. A name can begin or end with a star for one or more parts, .NAME is NAME and \*.NAME, and \~ begins a pattern, whose groups are variables afterwards. A server without a name, or with "" as one, gets the requests that name none.

- **`root DIRECTORY`**\
  The directory to which the URI is added (default html).

- **`alias PATH`**\
  In a location: the path that comes in place of the part of the URI that the location names. In a location with a pattern, it is the whole path.

- **`index FILE ...`**\
  The files that answer for a URI with a slash at its end (default index.html). The last one can be a URI.

- **`try_files FILE ... URI|=STATUS`**\
  In a server and a location: the first of the files that exists answers. A slash at the end asks for a directory. If none exists, the request goes on with URI, or ends with STATUS.

- **`internal`**\
  In a location: only for the requests that `error_page`, index, rewrite, `try_files`, `auth_request`, mirror, `add_before_body`, `add_after_body`, include in a page, and the X-Accel-Redirect of another server send there. A client that asks for it gets 404.

- **`autoindex on|off`**\
  List a directory without an index file (default off).

- **`autoindex_exact_size on|off`**, **`autoindex_localtime on|off`**\
  Show sizes in bytes (default on), and times in the zone of the server (default off).

- **`autoindex_format html|xml|json|jsonp`**\
  The form of the list. For jsonp, the argument callback names the function, and has to be a name.

- **`default_type TYPE`**\
  The type of a file whose ending types does not have (default text/plain).

- **`random_index on|off`**\
  In a location: answer for a URI with a slash at its end with any file of the directory (default off). Those that begin with a dot do not count.

- **`etag on|off`**\
  Send the ETag of a file, which is made of its time and its size (default on).

- **`if_modified_since off|exact|before`**\
  When If-Modified-Since leads to 304: never, at the same time (the default), or at the same or a later one.

- **`max_ranges NUMBER`**\
  How many parts of a file one request may ask for. With more, the whole file goes out. 0 allows none.

- **`log_not_found on|off`**\
  Log files that are missing (default on).

- **`open_file_cache max=NUMBER [inactive=TIME]|off`**\
  Keep up to NUMBER files open in each worker, with their sizes and times, and the directories that were looked at, until nobody has asked for one for TIME (default 60s). The default is off. A file that is replaced or changed in the meantime, or whose rights are, is noticed after the time of `open_file_cache_valid`. Until then clients get the old one.

- **`open_file_cache_valid TIME`**, **`open_file_cache_min_uses NUMBER`**, **`open_file_cache_errors on|off`**\
  After what time to look at a file again (default 60s), how often it has to be asked for within the time of inactive to stay open (default 1), and whether to remember that a file is missing or cannot be read (default off).

- **`disable_symlinks off|on|if_not_owner [from=PART]`**\
  Refuse a file with 403 if its path has a symbolic link anywhere, or, with `if_not_owner`, one that belongs to another user than what it leads to (default off). A link in the part of the path that is PART, such as `$document_root`, is fine. Each name of the path is opened from the one ahead of it, so nobody can put a link there in between.

- **`sendfile on|off`**\
  Let the kernel send files (default off).

- **`aio off|threads[=POOL]`**\
  Let threads read files, so that a slow disk does not hold up the other clients of a worker (default off). With sendfile, a thread brings a part of the file into the memory of the system, and the kernel sends it from there. POOL is a name from `thread_pool`, and can have variables. They also look for an answer in a cache and read it. Files that hold answers of other servers for a while, and no cache, are read by the worker itself. aio on is an error, as with nginx on Linux.

- **`aio_write on|off`**\
  Has nothing to do here: the files that a worker writes while it relays go to the memory of the system.

- **`directio SIZE|off`**, **`directio_alignment SIZE`**\
  Read files of this size and more from the disk itself, past the memory of the system (default off), in blocks of the second size (default and at least 4k), and without sendfile. Where a system or a file system has no such way, as on Breenix and macOS, they are read like all others.

- **`read_ahead SIZE`**\
  Tell the system that files are read from their beginning to their end, so that it reads ahead, unless SIZE is 0 (the default). How far it does so is up to the system.

- **`output_buffers NUMBER SIZE`**\
  How much of a file is read at a time without sendfile (default 2 32k).

- **`postpone_output SIZE`**\
  Wait with an answer until there are SIZE bytes of it, or all (default 1460), so that packets are full. 0 sends what there is at once. An answer of another server waits for no more than fits into its buffers, and with buffering off, as in `proxy_buffering`, for nothing.

- **`sendfile_max_chunk SIZE`**\
  How much of a file, or of a body on its way to another server, goes out before other connections have their turn (default 2m).

- **`tcp_nopush on|off`**, **`tcp_nodelay on|off`**\
  Fill packets while sendfile sends a file (default off), and send what is left at once (default on).

### Films

- **`mp4`**\
  In a location: a file in MP4, such as film.mp4, can be asked for in part. The arguments start and end are in seconds, as in `film.mp4?start=60&end=90.5`, and each of the two can be there alone. The answer is a film of its own with the samples of that time. Of an end that is not behind the start, only the start counts. A number that is none counts as not there. A start behind the end of the film, or a file that is no film, is an error (500), and `error_log` says why.

  `start=0` moves the index of a film, which many programs write behind its pictures, to the front, so that a player can begin before it has all of the file.

- **`mp4_start_key_frame on|off`**\
  Begin at the last picture ahead of the start that needs no other one (default off), and tell the player to skip what is ahead of the start. Without it, a player can show a wrong picture until the next such one.

- **`mp4_buffer_size SIZE`**, **`mp4_max_buffer_size SIZE`**\
  How large the index of a film may be (default 512k and 10m). The larger of the two counts, since memory is taken as it is needed.

- **`flv`**\
  In a location: the argument start of a file in FLV is the byte from which on the client gets it, behind the head that such a file begins with. A player finds the byte in the index of the film.

### Pictures

- **`image_filter off|test|size|rotate ANGLE|resize WIDTH HEIGHT|crop WIDTH HEIGHT`**\
  In a location: change the pictures that it answers with, from files or from another server, in JPEG, PNG, GIF, or WebP. The answer is a picture of the same kind. The words are:

  - **`off`**\
    Leave answers as they are (the default). It takes away what the block around says.

  - **`test`**\
    Let only pictures through. The first bytes count.

  - **`size`**\
    Say the width, the height, and the kind of the picture in JSON, as in { "img" : { "width": 640, "height": 480, "type": "png" } }, and {} of what is no picture.

  - **`rotate`**\
    Turn the picture to the left by 90, 180, or 270 degrees. This goes with resize or crop as a line of its own.

  - **`resize`**\
    Make a picture that is larger smaller, so that it fits into WIDTH and HEIGHT and keeps its form. No picture becomes larger.

  - **`crop`**\
    Make the picture smaller until one side is as asked for, and cut off what the other one has too much of, the same at both ends.

  WIDTH or HEIGHT can be `-`, which leaves it to the other one. The numbers can have variables, as in `image_filter` resize `$arg_width` `-`. An answer that is no such picture, is damaged, or is too large, and a number that is none, become an error (415), which `error_page` can answer with a picture of its own. A picture that has nothing to change goes out as it came. Of an animated GIF or WebP, a changed picture shows the first image.

  Many cameras keep a photo as the sensor saw it, and say in a mark of EXIF how to turn it. A changed JPEG is turned that way first, so that it stands upright, and WIDTH, HEIGHT, and ANGLE are for the upright picture. The new one has no EXIF, and so no such mark. The original leaves out the mark too, but does not turn the picture. size says the numbers that the file has.

- **`image_filter_buffer SIZE`**\
  The largest answer to take as a picture (default 1M). A larger one becomes 415.

- **`image_filter_max_pixels NUMBER`**\
  The most points that a picture may have, its width by its height, before it is read (default 67108864, and 0 for no limit). A small file can stand for a very large picture, and a worker does nothing else while it changes one, for some 30 milliseconds with a photo of a million points. The original has no such directive.

- **`image_filter_max_memory SIZE`**\
  The most memory that all pictures of a worker take at the same time (default 512m, and 0 for no limit). A quarter of it is for files that are still on their way here, and the rest for pictures that are being made or go out. A request that finds no room waits for its turn, up to `send_timeout`, and then gets 503. A file that is larger than the quarter, or a change that needs more than the rest, gets 415 before anything is made. The tables for a change take 6 MB, however small the picture, so with 8m or less none can be changed. The original has no such directive.

- **`image_filter_jpeg_quality NUMBER`**, **`image_filter_webp_quality NUMBER`**\
  From 1 to 100, how close a changed picture stays to the first one, and so how large it is (default 75 and 80). It can have variables.

- **`image_filter_sharpen PERCENT`**\
  Make a picture sharper once it is smaller (default 0). More than 100 is fine. It can have variables.

- **`image_filter_interlace on|off`**\
  Write a changed JPEG as a progressive one, and a PNG or GIF in passes, so that a client sees all of it early (default off).

- **`image_filter_transparency on|off`**\
  Keep what one can see through in a GIF, or in a PNG with a palette (default on). off can give better colors. A PNG with a palette keeps each degree of it, not only all or nothing. The transparency of other pictures always stays.

A changed picture has no parts to ask for, and its ETag is a weak one. Another server is asked for the whole picture, without the Range of the client. An answer that stays as it is, and comes with its length, goes out in part from here if the client asked for one. Where the answer to HEAD has no body to make a picture from, the client gets the status and the type, without a length and an ETag, since only a GET can tell them. The same goes for the style sheets below. To change each picture once, let another server of the same configuration do it, and keep its answers with `proxy_cache`.

### Style sheets

XSLT 1.0 with XPath 1.0 makes something else of answers in XML, most often HTML. This server follows the recommendations of the W3C of 16 November 1999, and of EXSLT it has exsl:node-set and exsl:object-type.

- **`xslt_stylesheet FILE [PARAMETER...]`**\
  In a location: take answers in XML, from files or from another server, through the style sheet in FILE, a path below the prefix if it is relative. With more lines of one block, the next one gets what the one before has made. A block with lines of its own does not have those of the block around it. FILE is read at the start and with each reload, with all that it includes and imports, which are files too. An error in it stops the start, and what is wrong only once somebody uses it, such as an unknown variable, is a warning.

  A PARAMETER is `NAME=EXPRESSION`, for an xsl:param at the top of the style sheet. It can have variables, and more than one parameter with a : between them. In an EXPRESSION, a text needs quotes of its own, and %3A stands for a :. A value from a client belongs into `xslt_string_param` instead, since here it could be any expression.

- **`xslt_param NAME EXPRESSION`**\
  The same for all style sheets, without a meaning of : and %. EXPRESSION can have variables. A block with such lines, or with those of `xslt_string_param`, does not have those of the block around it.

- **`xslt_string_param NAME TEXT`**\
  A parameter that is TEXT as it is, which can have variables.

- **`xslt_types TYPE...`**\
  The media types of answers that count as XML beside text/xml. \* stands for all.

- **`xslt_last_modified on|off`**\
  Keep the time of the document, and its ETag as a weak one (default off).

- **`xml_entities FILE`**\
  Entities, such as \&nbsp;, for documents whose DOCTYPE names a file with declarations. FILE is read in place of what they name, and what a document declares itself counts more.

- **`xslt_documents FOLDER|off`**\
  What `document()` in a style sheet may read: plain files below FOLDER, also behind links. An address is beside the style sheet, and one that comes from the answer is beside the files in FOLDER. By default (off) there is nothing to read, and the log says what was asked for. The original has no such directive.

- **`xslt_max_size SIZE`**, **`xslt_max_memory SIZE`**, **`xslt_max_time TIME`**\
  The largest document to take, answers and those of `document()` (default 10m), the most memory for one answer (default 256m), and the longest time (default 10s). 0 is no limit for the first two. A worker does nothing else while it makes an answer, for some 4 milliseconds with a document of 100 kilobytes. The original has no such directives.

The type of the answer becomes the media-type of xsl:output, or text/html with the method html, and stays what it was otherwise. encoding becomes its charset: UTF-8, UTF-16, ISO-8859-1, and US-ASCII are here, and in place of others it is UTF-8. Without the attribute method, a result whose first element is html is HTML.

A document that is damaged, a style sheet that ends with xsl:message `terminate="yes"`, a parameter that comes twice, a result without anything in it, and all that goes over a limit become an error (500), and the log says why. No more than 3000 templates call each other, and no more than 3000 elements are in each other. An entity whose text is in another file is not read, and becomes such an error where the document uses it.

## Answers

- **`add_header NAME VALUE [always]`**\
  Add a field to answers with the status 200, 201, 204, 206, 301, 302, 303, 304, 307, or 308, or to all with always. An empty VALUE adds none.

- **`add_trailer NAME VALUE [always]`**\
  Add a field behind the body, which is then sent in chunks.

- **`expires [modified] TIME|epoch|max|off`**\
  Send Expires and Cache-Control for so long from now, or from the time of the file. `@TIME` is a time of day.

- **`charset NAME|off`**, **`charset_types TYPE ...`**\
  Name the character set in Content-Type for these types, and with `source_charset`, convert the text to it. NAME can have variables.

- **`source_charset NAME`**\
  The character set that the text here has. If charset has another one, a `charset_map` between the two has to be there.

- **`charset_map FIRST SECOND { BYTE CHARACTER; ... }`**\
  In http: how to convert text from FIRST to SECOND and back. BYTE is a byte of FIRST in hexadecimal digits, and CHARACTER is one of SECOND, or, where SECOND is utf-8, the bytes of a character there, as in C0 D18E. A character that SECOND does not have becomes a question mark, and one of UTF-8 that FIRST does not have becomes a reference such as \&#8364;. ASCII stays as it is.

- **`override_charset on|off`**\
  Convert an answer of another server that names its character set, too, from that one (default off). An answer that is packed, or a part of one (206), is not converted, and keeps the name of the set that it is in.

- **`error_page STATUS ... [=[STATUS]] URI`**\
  Answer an error with URI: a path of this server, a `@NAME`, or an address for a redirect. = gives the answer another status, or the one that URI has.

- **`recursive_error_pages on|off`**\
  Whether an answer that came from `error_page` can lead to another (default off).

- **`return STATUS [TEXT]`**, **`return STATUS URL`**, **`return URL`**\
  End with this status, and a text as the body, or a redirect for 301, 302, 303, 307, and 308. 444 closes the connection without an answer.

- **`empty_gif`**\
  In a location: answer with a picture of one point that nobody sees.

- **`rewrite PATTERN URI [last|break|redirect|permanent]`**\
  Put URI in place of the URI that PATTERN matches. `$1` to `$9` are its groups. last looks for a location again, break goes on in this one, and the other two answer with 302 and 301. So does a URI that begins with http://, https://, or `$scheme`. A ? at its end leaves out the arguments of the request.

- **`set $VARIABLE VALUE`**, **`break`**\
  Give a variable a value, and end the steps of rewrite, return, set, and if.

- **`rewrite_log on|off`**, **`uninitialized_variable_warn on|off`**\
  Log the steps of rewrite at the level notice (default off), and warn about a variable without a value (default on).

- **`absolute_redirect`**, **`port_in_redirect`**, **`server_name_in_redirect on|off`**\
  Whether redirects have the scheme and the name (default on), the port (default on), and the first name of the server in place of the one that the client used (default off).

- **`server_tokens on|off|build`**\
  Whether answers and the pages for errors name the version of the server (default on). It is that of this program, as in teapot/0.1.0 (Wonderland), and not 1.26.3, the version of nginx whose behavior it follows. With off, it is teapot alone.

- **`msie_padding on|off`**\
  Make error pages longer than 512 bytes for old browsers (default on).

- **`msie_refresh on|off`**\
  Send Internet Explorer a page that leads on in place of a redirect with 301 or 302 (default off).

- **`chunked_transfer_encoding on|off`**\
  Allow chunks for HTTP/1.1 (default on).

### Files that clients write

These answer some methods of WebDAV (RFC 4918), and curl `-T`. All of them are off until `dav_methods` names them. Only a location that gives files itself has them, not one that gives its requests to another server, as with `proxy_pass`. Say there who may use them, too: see `Who may`.

- **`dav_methods off|METHOD...`**\
  The methods to answer: PUT, DELETE, MKCOL, COPY, and MOVE (default off). More than one line adds up.

  PUT writes the body of the request to a file, in place of one that is there. The body goes to a temporary file first, so that nobody sees a half of it, and the old file stays whole where the client leaves early or the disk is full. A Date field gives the file its time. DELETE removes a file, or a directory with everything in it where the URI ends with a slash. MKCOL makes a directory, for a URI with a slash at its end. COPY and MOVE need a Destination field with a path, or with the whole URI on this server, which has to be in the same location. A directory needs a slash at the end of both. What is there already is replaced, unless the client sends Overwrite: F, which gets 412 then. With Depth: 0, COPY makes the directory without what is in it.

  These changes come one after the other, so that none meets a half of another one. Threads do them, up to 32 in each worker, so a large directory that goes holds up the next change, and no other request. One change of each connection can wait for its turn, and the others that its client asks for come after that. One whose client leaves before it begins is not done. Where as many wait as `worker_connections` allows connections, the next one gets 503.

- **`dav_access WHO:RIGHTS ...`**\
  The rights of files that PUT makes: user, group, or all, each with r or rw (default user:rw). The user keeps rw where only the others are named. Whoever can read a file can also enter a directory that is made.

- **`create_full_put_path on|off`**\
  Let PUT make the directories that are missing (default off).

- **`min_delete_depth NUMBER`**\
  Let DELETE remove only what is at least so many names below the top of the URI (default 0). With 2, /a/b can go, and /a cannot.

### Compression

- **`gzip on|off`**\
  Compress answers for clients that take gzip (default off).

- **`gzip_types TYPE ...`**\
  The types that are compressed, besides text/html. \* is all of them.

- **`gzip_comp_level 1..9`**, **`gzip_buffers NUMBER SIZE`**\
  How hard it tries (default 1), and how much of an answer is compressed at a time (default 32 4k).

- **`gzip_min_length SIZE`**, **`gzip_http_version 1.0|1.1`**\
  The shortest answer (default 20) and the oldest version of HTTP (default 1.1) for which it does.

- **`gzip_proxied off|any|expired|no-cache|no-store|private|no_last_modified|no_etag|auth ...`**\
  Which answers to requests with a Via field are compressed (default off).

- **`gzip_disable PATTERN|msie6 ...`**\
  The browsers for which nothing is compressed.

- **`gzip_vary on|off`**\
  Send Vary: Accept-Encoding (default off).

- **`gzip_static on|off|always`**\
  Send FILE.gz in place of FILE where it exists: to clients that take gzip, or to all (default off).

- **`gunzip on|off`**, **`gunzip_buffers NUMBER SIZE`**\
  Unpack an answer in gzip, of another server or of `gzip_static` always, for a client that does not take gzip (default off), and about how much of it at a time (default 32 4k). `gzip_http_version`, `gzip_proxied`, `gzip_disable`, and `gzip_vary` count here too.

### Other texts in a page

- **`sub_filter TEXT NEW`**\
  Put NEW in place of TEXT in an answer, whatever the case of its letters. Both can have variables. There can be several, and of two that fit at the same place the first counts. An answer that goes to the client compressed, as it came, is searched as it is, so ask another server for a plain one, with `proxy_set_header` Accept-Encoding "". One that gunzip unpacks for its client is searched after that. A part of a page that another server sends (206) stays as it is. If it has to be changed too, ask for whole pages, with `proxy_set_header` Range "".

- **`sub_filter_once on|off`**\
  Replace each TEXT once (the default), or everywhere.

- **`sub_filter_types TYPE ...`**\
  The types of answers to look into, besides text/html, or \* for all.

- **`sub_filter_last_modified on|off`**\
  Keep Last-Modified, and an ETag as a weak one (default off, which takes both out). A 304 says the same as the page where it names a type, or where `sub_filter_types` is \*. The 304 for a file or from a cache names no type, so with other `sub_filter_types` it has both as they were.

### Commands in a page

With ssi, a page can have commands such as `<!--#` echo `var="uri"` -->, each with parameters in quotes. In a value, a backslash takes from a quote, a dollar sign, or another backslash what it means. The commands are:

- **`include virtual="URI" [wait=yes|no] [set=NAME] [stub=BLOCK]`**\
  Put the answer for URI, on this server, here. URI can have arguments and variables, and one without a slash in front is beside the page. file= means the same as `virtual=`. The requests for the parts of a page go out at the same time, up to 64 of them. With `wait=yes`, the page goes on only once this one is over. set= puts the answer into a variable instead, and stub= names a block that is shown if the answer is empty or has another status than 200 to 299. The request is a GET without a body, and has the fields of the client, except for Accept-Encoding, Range, and those about a copy that the client has. The answer can be a page with commands of its own, up to 50 of them inside each other, and at most 16384 requests make one page.

- **`echo var=NAME [default=TEXT] [encoding=entity|url|none]`**\
  Show a variable: one that the page has set, or one of this server, without the dollar sign. One that does not exist shows as TEXT (default (none)). \<, >, &, and double quotes become entities, unless encoding= says otherwise.

- **`set var=NAME value=TEXT`**\
  Give a variable of the page, and of all pages in the same answer, a value, which can have variables.

- **`if expr=EXPRESSION`**, **`elif expr=EXPRESSION`**, **`else`**, **`endif`**\
  Show the text behind the first EXPRESSION that holds. One holds if it is `$NAME` with a value that is not empty, or two texts with = or != between them that are equal, or not. The second one can be a pattern between slashes, whose groups become the variables 1 to 9, or the names that they have. Capital letters that stand in the text to the left itself count as small ones, and those in the value of a variable stay as they are. An if cannot be in another one.

- **`block name=NAME`**, **`endblock`**\
  Keep the text between these for `stub=`. It does not show here. Its commands run where it is shown. It is in memory until the answer is over, so one of more than 1 MB is an error, and is not kept.

- **`config [errmsg=TEXT] [timefmt=FORMAT]`**\
  What a command that is wrong leaves in this page (default \[an error occurred while processing the directive]), and the form of `$date_local` and `$date_gmt`, as [date(1)](date.md) has it (default %A, %d-%b-%Y %H:%M:%S %Z).

Directives:

- **`ssi on|off`**\
  Carry out the commands in pages (default off). This can be in an if in a location, too. An answer that is packed, or a part of a page that another server sends (206), stays as it is.

- **`ssi_types TYPE ...`**\
  The types of answers that have commands, besides text/html, or \* for all.

- **`ssi_last_modified on|off`**\
  Keep Last-Modified, and an ETag as a weak one (default off, which takes both out).

- **`ssi_silent_errors on|off`**\
  Say nothing in the page where a command is wrong (default off). `error_log` has it anyway.

- **`ssi_value_length SIZE`**\
  The longest value of a parameter (default 256).

- **`subrequest_output_buffer_size SIZE`**\
  The largest answer that set= can put into a variable (default 4k). With a larger one, the page breaks off.

- **`ssi_min_file_chunk SIZE`**\
  Without effect, as pages go out from memory here.

### Texts around a page

- **`add_before_body URI`**, **`add_after_body URI`**\
  Put the answer for URI, on this server, in front of a page or behind it. Only an answer with status 200 gets them. It loses its length and its ETag becomes a weak one, and no client gets a part of it. An empty URI takes away what the block around has. The request for URI is a GET with the fields of the client, except for Accept-Encoding, Range, and those about a copy that the client has, such as If-None-Match. A text that is packed with gzip all the same is unpacked.

- **`addition_types TYPE ...`**\
  The types of answers that get them, besides text/html, or \* for all.

## Requests and connections

- **`client_max_body_size SIZE`**\
  The largest body of a request (default 1m), or 0 for any. A larger one gets 413. With PUT, where `dav_methods` has it, the body becomes the file. DELETE, MKCOL, COPY, and MOVE have none where `dav_methods` names them, and one with a body gets 415. Other requests for files need no body, and it is read and dropped.

- **`client_header_buffer_size SIZE`**, **`large_client_header_buffers NUMBER SIZE`**\
  The room for the head of a request (default 1k, and then up to 4 of 8k). A longer line gets 414 or 400.

- **`client_header_timeout TIME`**, **`send_timeout TIME`**\
  How long a client may take for the head of a request, and between two steps of taking the answer (default 60s each).

- **`keepalive_timeout TIME [TIME]`**\
  How long a connection waits for another request (default 75s, 0 for not at all). The second time goes out as Keep-Alive.

- **`keepalive_requests NUMBER`**, **`keepalive_time TIME`**\
  How many requests a connection may have (default 1000), and for how long (default 1h). Over [Http/2](#http2) and [Http/3](#http3), every request that the client sent before it knew of the end gets its answer. A browser loses those that it did not send yet when it hears of the end. So where a client had several requests open at once, the connection ends only once none was open for a second, or after a minute, and has more than NUMBER until then.

- **`keepalive_disable none|msie6|safari ...`**\
  The browsers whose connections close after a request with a body (default msie6).

- **`limit_rate SIZE`**, **`limit_rate_after SIZE`**\
  How many bytes of an answer go out in a second (default 0 for as many as there can be), and how many go out ahead of that. The variable `$limit_rate` counts for more.

- **`lingering_close on|off|always`**, **`lingering_time TIME`**, **`lingering_timeout TIME`**\
  Whether what a client still sends is read after the last answer, in all (default 30s) and at a time (default 5s). Over [Http/3](#http3), the rest of a body that is refused, such as one larger than `client_max_body_size`, is read after each answer for `lingering_time`. Some browsers show that answer only once they have sent everything.

- **`reset_timedout_connection on|off`**\
  Reset connections that take too long, and those that end with 444 (default off).

- **`ignore_invalid_headers`**, **`underscores_in_headers`**, **`merge_slashes on|off`**\
  Leave out fields with an invalid name (default on), take an underscore in names as valid (default off), and make one slash of several in a URI (default on).

### How much one client may

These limits count by a KEY, a text with variables in it, such as `$binary_remote_addr` for the address of the client. A request whose KEY is empty is not counted. The workers share the counts in the memory of a zone, and a reload keeps them.

- **`limit_req_zone KEY zone=NAME:SIZE rate=NUMBERr/s|NUMBERr/m`**\
  In http: memory for the rates of clients, and how many requests may come in a second or in a minute. The requests have to be spread over that time: with 10r/s there is one in each tenth of a second. A megabyte has room for 65536 clients. When there is no more, one that was quiet for long is forgotten.

- **`limit_req zone=NAME [burst=NUMBER] [nodelay|delay=NUMBER]`**\
  Hold requests to that rate. So many as burst says (default 0) may come ahead of their time, and wait until it comes. With delay, the first NUMBER of those do not wait, and with nodelay none does. Any others get 503. There can be several, and the longest wait counts. A page that `error_page`, `try_files`, or rewrite leads to does not count again, and an answer of return does not count at all. A client that shuts down its side while its request waits is taken for gone, and gets no answer.

- **`limit_conn_zone KEY zone=NAME:SIZE`**\
  In http: memory for the connections of clients, 131072 of them in a megabyte, and a quarter as much again for each worker, so that the connections of one that is killed no longer count. With the original they count until it starts again.

- **`limit_conn NAME NUMBER`**\
  How many connections may have a request at the same time, each of which counts from the end of its head to the end of the answer. Others get 503, and so does a client for which the memory has no room.

- **`limit_req_status STATUS`**, **`limit_conn_status STATUS`**\
  The answer for requests that are too many, of 400 to 599 (default 503), for example 429.

- **`limit_req_log_level LEVEL`**, **`limit_conn_log_level LEVEL`**\
  The level of the message about those: info, notice, warn, or error (the default). A request that waits has a message one level below, or at info where that is the level.

- **`limit_req_dry_run on|off`**, **`limit_conn_dry_run on|off`**\
  Count and log, but let every request go on, to try out a limit (default off).

### Who may

- **`allow ADDRESS|NETWORK|unix:|all`**, **`deny ADDRESS|NETWORK|unix:|all`**\
  The first line that the address of the client matches counts. Others get 403.

- **`auth_basic TEXT|off`**, **`auth_basic_user_file FILE`**\
  Ask for a name and a password. A line of FILE has NAME:HASH, where HASH is one for crypt(3), `$apr1$`, {SHA}, {SSHA}, or {PLAIN}. [mkpasswd(1)](mkpasswd.md) makes some of them. A path that is not absolute starts at the directory of the configuration. A name that is not in FILE takes as long as a wrong password, so that the time of the answer tells nobody which names are. With the original it does. Without [Https](#https), everyone on the way can read the password.

- **`auth_delay TIME`**\
  Wait so long with the 401 for a wrong password, or from `auth_request`, which slows down whoever tries many (default 0s).

- **`satisfy all|any`**\
  Whether all of these have to be right (the default), or one of them: the address, the password, and what `auth_request` says.

- **`auth_request URI|off`**\
  Ask URI, a path of this server, whether the client may have the answer (default off). Its location mostly asks another server, with `proxy_pass`. A status from 200 to 299 lets the request go on. 401 and 403 are the answer to the client, the first with the WWW-Authenticate of the other server, and any other status gives the client 500. The question is a GET with the head of the request, without its arguments and its body. `$request_uri` still is that of the client.

- **`auth_request_set $VARIABLE VALUE`**\
  Set a variable once URI has answered. VALUE sees what came of it, such as `$upstream_http_NAME`.

- **`valid_referers none|blocked|server_names|HOST[URI]|~PATTERN ...`**\
  In server and location: the pages whose links are welcome. `$invalid_referer` is empty when the Referer of a request is one of these, and 1 if not. HOST can have a star at one end, and URI is the beginning of the page's. none is a request without the field, blocked one whose field has no http:// or https://, and `server_names` stands for the names of the server. A client can send any Referer it likes, so this keeps out no one who means it.

- **`secure_link TEXT`**, **`secure_link_md5 TEXT`**\
  Links that nobody else can make up. The first says what a request brings: the MD5 sum of the second in base64 for URLs, and with a comma behind it, if the link is to end, the time in seconds since 1970. `$secure_link` is empty where the sum is wrong, 0 where that time is over, and 1 for a link that is right. `$secure_link_expires` is the time. Put a word that nobody knows into the second, and the URI and `$secure_link_expires`, so that both count.

- **`secure_link_secret WORD`**\
  The older form, for links such as /PREFIX/SUM/LINK, where SUM is the MD5 sum of LINK and WORD in hexadecimal. `$secure_link` is then LINK, or empty where SUM is wrong. Such links do not end, and it cannot stand beside the other two.

### A client behind another server

Behind a load balancer, every request comes from that one's address. It can say who the client is.

- **`set_real_ip_from ADDRESS|NETWORK|HOST|unix:`**\
  Believe what a server there says of its client. There can be several. Name only servers of your own: anyone else could take the address of someone who may come in.

- **`real_ip_header NAME`**\
  The field with the address of the client (default X-Real-IP), of which the last address counts, for example X-Forwarded-For. It then is `$remote_addr`, and what allow, `limit_conn`, `limit_req`, geo, and the logs go by. With a port in the field, `$remote_port` has that. For `proxy_protocol`, address and port come from the header of the PROXY protocol, which listen has to ask for with that word.

- **`real_ip_recursive on|off`**\
  With several servers in a row, take the last address that `set_real_ip_from` does not name (default off).

### Clients that come again

A cookie can tell the clients of a server apart, so that a log shows which requests are of the same one.

- **`userid on|v1|log|off`**\
  Give each client that has none a cookie with an identifier of 16 bytes (default off). It has the address of this server, the time, and a number, and nothing that is hard to guess, so it proves nothing of who a client is. v1 gives those of the first version, and takes all of them as on does. log only reads what clients send. `$uid_got` is the identifier that came, and `$uid_set` the one that goes out, both as NAME= and 32 digits. `$uid_reset` can get a value, with set or map: any but 0 and an empty one gives the client a new identifier, and the word log also puts the old one in `error_log`.

- **`userid_name NAME`**, **`userid_path PATH`**, **`userid_domain DOMAIN|none`**\
  The name of the cookie (default uid), and the path (default /) and the domain (default none) that it is for.

- **`userid_expires TIME|max|off`**\
  How long a browser keeps it: so long, until the end of 2037, or until the browser ends (default off).

- **`userid_flags off|FLAG ...`**\
  What else a browser learns: secure, httponly, `samesite=strict`, `samesite=lax`, or `samesite=none`, up to three in a line. More than one line adds up.

- **`userid_mark LETTER|DIGIT|=|off`**\
  Send the cookie again to a client whose cookie lacks this mark, with the same identifier (default off). A new mark so gives every client the other words of the cookie, such as a longer time.

- **`userid_p3p TEXT|none`**\
  A P3P field beside the cookie (default none).

- **`userid_service NUMBER`**\
  What an identifier has in place of the address of this server, for several servers with the same address. In a cookie of v1 it is 0 without this.

### Old and new browsers

- **`modern_browser msie|gecko|opera|safari|konqueror VERSION`**, **`modern_browser unlisted`**\
  Which browsers are modern: one from VERSION on, such as 5.5, by the field User-Agent. More than one line adds up, and the first one for a browser counts. unlisted makes those modern that no line names, and those that do not say what they are. Without a line, all are ancient. Chrome says that it is Safari, with a VERSION such as 537.36.

- **`ancient_browser TEXT ...`**\
  Those with TEXT in the field are ancient, unless a line of `modern_browser` names them. netscape4 stands for Netscape up to version 4.

- **`modern_browser_value VALUE`**, **`ancient_browser_value VALUE`**\
  What `$modern_browser` and `$ancient_browser` are for such a browser (default 1).

### How busy the server is

- **`stub_status`**\
  In server and location: answer with the connections that are open, how many there were, how many requests, and how many connections read, write, and wait for a request, of all workers together.

## Other servers

teapot can give the requests of a location to another server that speaks HTTP, such as an application, and its answers to the client. These directives stand in http, server, and location, unless they say otherwise.

- **`proxy_pass URL`**\
  In a location, an if in a location, and `limit_except`: give the requests to the server at URL, which is `http://HOST[:PORT][URI]`, `http://unix:PATH[:URI]`, or `http://GROUP`, a group of upstream (see below), or one of these with https:// for a server with TLS. The port is 80 without another, and 443 with `https://`. A HOST is looked up once, at the start, and all of its addresses take turns.

  With a URI, even a single slash, that comes in place of the part of the request's URI that the location names. Without one, the server gets the URI as the client sent it, or as rewrite changed it. A location with a pattern, a location with a name, an if, and `limit_except` cannot have a URI. With variables, URL is worked out for each request, and a URI in it is the whole one. Its host is then a group, a server that stands elsewhere in the configuration, an address in numbers, or a name that resolver looks up.

- **`resolver ADDRESS[:PORT] ... [valid=TIME] [ipv4=on|off] [ipv6=on|off]`**\
  The name servers for names that only a request says, on port 53 without another. They take turns. One that cannot be reached makes way for the next at once, and one that is silent does after 5 seconds. Other clients do not wait meanwhile. Each worker keeps an answer as long as it says, or for TIME. `ipv4=off` and `ipv6=off` leave out addresses of that kind. Of a name with more than 128 addresses, the first 128 count. Whoever can answer in the place of these servers decides where the requests go, so use ones on your own network.

- **`resolver_timeout TIME`**\
  How long a lookup may take (default 30s). Then, and for a name that is not there, the client gets 502.

- **`proxy_set_header NAME VALUE`**\
  Send this field to the server, or none if VALUE is empty. Without it, Host is `$proxy_host`, the name in URL with its port if it has one, and Connection is close. The other fields of the client go on as they came, but for those that belong to its own connection.

- **`proxy_http_version 1.0|1.1`**\
  The version of HTTP for the server (default 1.0). keepalive and an upgrade need 1.1.

- **`proxy_method METHOD`**, **`proxy_set_body TEXT`**\
  The method and the body to send in place of the client's.

- **`proxy_pass_request_headers on|off`**, **`proxy_pass_request_body on|off`**\
  Whether the fields and the body of the request go on (default on).

- **`proxy_redirect default|off|FROM TO`**\
  Put TO in place of FROM at the beginning of Location and Refresh in an answer. FROM can be a pattern, with \~ or \~\*. default (the default) puts the location in place of URL, and cannot be used where URL has variables. There can be several, and the first that fits counts.

- **`proxy_cookie_domain off|FROM TO`**, **`proxy_cookie_path off|FROM TO`**\
  The same for the domain and the path of a cookie.

- **`proxy_cookie_flags off|COOKIE FLAG ...`**\
  Set or take away up to three of secure, httponly, `samesite=strict`, `samesite=lax`, `samesite=none`, nosecure, nohttponly, and nosamesite. COOKIE is a name, or a pattern with \~.

- **`proxy_hide_header NAME`**, **`proxy_pass_header NAME`**\
  Keep a field of the answer from the client, and let one through that is kept back otherwise: Date, Server, X-Pad, and those that begin with X-Accel-.

- **`proxy_ignore_headers NAME ...`**\
  Do not act on X-Accel-Redirect (answer with another URI of this server), X-Accel-Limit-Rate, X-Accel-Buffering, or X-Accel-Charset. X-Accel-Expires, Expires, Cache-Control, Set-Cookie, and Vary are about a cache (see below).

- **`proxy_connect_timeout TIME`**, **`proxy_send_timeout TIME`**, **`proxy_read_timeout TIME`**\
  How long the server may take for the connection, and between two steps of taking the request and of giving the answer (default 60s each). Then the client gets 504.

- **`proxy_buffering on|off`**\
  Take the answer as fast as the server gives it, and keep what the client has not read yet (default on), so that the server is done sooner. With off, each part goes on at once, and no cache keeps the answer. The server can say the same for one answer, with X-Accel-Buffering: no.

- **`proxy_buffer_size SIZE`**, **`proxy_buffers NUMBER SIZE`**, **`proxy_busy_buffers_size SIZE`**\
  The room for the head of an answer (default 4k), and for the rest of it (default 8 4k). A longer head gets 502. The last one has to fit the others.

- **`proxy_max_temp_file_size SIZE`**, **`proxy_temp_file_write_size SIZE`**, **`proxy_temp_path DIRECTORY [LEVEL ...]`**\
  How much of an answer that does not fit goes to a file (default 1024m, and 0 for none), and in which directory (default `/var/lib/nginx/proxy`). The files have no names, so that nothing stays there after a crash, and no LEVEL is needed: up to three numbers, of 10 together at most, are read and have no effect. An answer on its way to a cache is different: it is of any size, and its file has a name there, KEY.PID-NUMBER, unless `use_temp_path=off` is given, and so is one that becomes a file with `proxy_store`, `.teapot-PID-NUMBER`. After a crash, such a file stays until someone removes it. `client_body_temp_path` says which directories have to be there.

- **`proxy_request_buffering on|off`**\
  Take the whole body of a request before the server hears of it (default on). With off, it goes on as it comes, and what went on is gone: no other server gets the request then, and where `error_page` leads to one, that is for GET and HEAD alone, without the body.

- **`client_body_buffer_size SIZE`**, **`client_body_temp_path DIRECTORY [LEVEL ...]`**, **`client_body_timeout TIME`**\
  The room for such a body (default 16k), the directory for a longer one (default `/var/lib/nginx/body`), and how long a client may wait between two parts of it (default 60s, and then 408). At the start, the server makes the last directory of this path, of `proxy_temp_path`, and of `fastcgi_temp_path`, `uwsgi_temp_path`, and `scgi_temp_path`, but none above it. Wonderland does not bring `/var/lib/nginx`, so make that, or name other directories. Without it, a configuration whose bodies can go there does not start: one with a `proxy_pass`, a `fastcgi_pass`, a `uwsgi_pass`, a `scgi_pass`, or `dav_methods` with PUT.

- **`client_body_in_file_only on|clean|off`**\
  Have every body in a file, also a short one (default off), whose path is `$request_body_file`. The program behind this server can read it there, for which it needs the user of the workers, or root. With clean, the file goes when the request is over, and with on it stays, until someone else removes it. It is in the directory of `client_body_temp_path` itself, whatever LEVEL says. A body that goes on as it comes, with `proxy_request_buffering` off, has no file.

- **`proxy_intercept_errors on|off`**\
  Let `error_page` answer for a status of 300 or more from the server (default off).

- **`proxy_next_upstream CASE ...`**\
  When the next server of a group gets the request: error, timeout, `invalid_header`, `http_500`, `http_502`, `http_503`, `http_504`, `http_403`, `http_404`, `http_429`, or off (default error timeout). A POST, LOCK, or PATCH that a server has begun to get goes to no other without `non_idempotent`, and no request does once the client has a part of the answer. updating is taken here, and `non_idempotent` in `proxy_cache_use_stale`, but neither does anything there, as with the original.

  A server can close a kept connection just as a request comes. The same server then gets GET, HEAD, OPTIONS, TRACE, PUT, DELETE, PROPFIND, REPORT, or SEARCH once more, on a new connection. With any other method, it gets that only with `non_idempotent`, because it may have done what the request asks for.

- **`proxy_next_upstream_tries NUMBER`**, **`proxy_next_upstream_timeout TIME`**\
  How many servers get a request, and for how long another one may (default 0 for no limit).

- **`proxy_ignore_client_abort on|off`**\
  Go on with the server when the client has gone (default off). While `auth_request` has its say, the location of its URI decides. It has no effect over [Http/2](#http2).

- **`proxy_limit_rate SIZE`**\
  How many bytes of an answer are read from the server in a second (default 0 for any number), with `proxy_buffering` on.

- **`proxy_bind ADDRESS [transparent]|off`**\
  The address that connections to the server come from. With transparent it can be one that this system does not have, such as `$remote_addr`, and then the way back from the server has to lead through this system. Linux asks for the right `CAP_NET_ADMIN` or `CAP_NET_RAW`. teapot starts with it as root, and its workers keep `CAP_NET_RAW` and nothing else when they become another user. Without the right, a request gets 500. Breenix has it since its pull request 4762. macOS does not have it, so there transparent is an error in the configuration. In ADDRESS, use only `$remote_addr` or a fixed address: with a variable that a client sets, such as `$http_x_real_ip`, the client chooses the address that the server sees.

- **`proxy_socket_keepalive on|off`**, **`proxy_force_ranges on|off`**\
  Have the system look whether the server is still there (default off), and give parts of an answer whatever the server says of them (default off).

### Caches

The answers of other servers can stay in files, so that the next client who asks for the same gets them from here.

- **`proxy_cache_path DIRECTORY [levels=LEVELS] [use_temp_path=on|off] keys_zone=NAME:SIZE [WORD ...]`**\
  In http: a cache in DIRECTORY, which is made at the start if it is missing, but none above it. The workers know its answers together in SIZE of memory, where 1m has room for some 20000 of them. Without room there, the one that nobody has asked for longest is given up. The name of a file is the MD5 digest of its key. `levels=1:2` puts it into a directory for the last digit, and in there into one for the two digits before it, with up to three levels of one or two digits. A new file is written in `proxy_temp_path` first, or with `use_temp_path=off` beside its place, which spares a copy where the two are on different file systems.

  `inactive=TIME` gives up what nobody has asked for in that time (default 10m), however good it still is. `max_size=SIZE` gives up the answers that nobody has asked for longest when all of them have more, and `min_free=SIZE` when the file system has less left. A worker looks after these every 10 seconds, so there can be more in between. `manager_files=NUMBER` (default 100), `manager_threshold=TIME` (default 200ms), and `manager_sleep=TIME` (default 50ms) say how many files it gives up in one go, how long that may take, and how long the pause after it is. `loader_files`, `loader_threshold`, and `loader_sleep` say the same of reading what is there at the start.

  The format of the files is this program's own, since that of the original is described nowhere. A file of another format counts as none, so a directory that the original filled starts as an empty cache, and its files stay until an answer with the same key comes, or until they are given up. The two should not share a directory.

- **`proxy_cache NAME|off`**\
  Which cache the answers of this place go into and come from (default off). NAME can have variables, and off or nothing as its value is none. A HEAD goes to the server as GET, and Range and the fields of conditions (If-\*) do not go there, because the whole answer is kept. Nothing is kept with `proxy_buffering` off, or where the server sends X-Accel-Buffering: no.

- **`proxy_cache_key TEXT`**\
  What tells two answers apart (default: the address that the server gets, with http or https, its host, or unix:PATH: for a Unix socket, and the URI). Put everything into it that changes the answer, such as a cookie.

- **`proxy_cache_valid [STATUS ...] TIME`**\
  How long an answer with one of these is good, with any for every status, and 200, 301, and 302 without one. The first line that has the status counts. What the server says comes first: X-Accel-Expires with seconds, or with @ and a time since 1970, then Cache-Control, and then Expires. An answer about which none of these says a time is not kept, nor is one with Set-Cookie, with Vary: \*, or with no-cache, no-store, or private in Cache-Control. For each of these fields that `proxy_ignore_headers` names, the server has no say. With any other Vary, there is an answer for each group of clients that send the same in the fields that it names.

- **`proxy_cache_methods GET|HEAD|POST ...`**\
  The methods whose answers are kept. GET and HEAD always are.

- **`proxy_cache_bypass TEXT ...`**, **`proxy_no_cache TEXT ...`**\
  Do not answer from the cache, and do not keep the answer, where one of the texts is neither empty nor 0. After the first alone, the new answer takes the place of the old one.

- **`proxy_cache_min_uses NUMBER`**\
  Keep an answer only when it has been asked for so many times (default 1).

- **`proxy_cache_use_stale off|error|timeout|invalid_header|updating|http_500|http_502|http_503|http_504|http_403|http_404|http_429 ...`**\
  When an answer that is no longer good may go out all the same (default off): where the server fails in one of these ways, or with updating, while another request already fetches a new one. `stale-if-error=SECONDS` in the Cache-Control of the answer says the same for error and timeout, and `stale-while-revalidate=SECONDS` for updating, each for so long. Without the first, the second counts for error and timeout too.

- **`proxy_cache_background_update on|off`**\
  Give the client the old answer at once, where updating allows that, and fetch the new one after it (default off).

- **`proxy_cache_revalidate on|off`**\
  Ask with If-Modified-Since and If-None-Match for an answer that is no longer good, so that a 304 makes the old one good again (default off). `$upstream_cache_last_modified` and `$upstream_cache_etag` are what it asks with.

- **`proxy_cache_lock on|off`**, **`proxy_cache_lock_age TIME`**, **`proxy_cache_lock_timeout TIME`**\
  Let one request alone fetch an answer that is not there yet, while the others for it wait (default off). If it takes longer than the first time (default 5s), one more may go, and who has waited for the second (default 5s) goes as well, but its answer is not kept.

- **`proxy_cache_convert_head on|off`**\
  Send HEAD as GET (default on). With off, the key should have `$request_method` in it.

- **`proxy_cache_max_range_offset SIZE`**\
  A client whose Range begins behind SIZE gets its part from the server, and nothing of it is kept (default: any part comes out of the whole answer).

### Answers that become files

- **`proxy_store on|off|FILE`**\
  Write each answer of the server with status 200 to a file (default off), so that the next request can have it from there. With on, that is the file that root or alias has for the URI, and FILE names another one, with variables, such as /srv/copies\$uri. Where FILE does not begin with a slash or a variable, it is below the prefix of the server. The file gets the time in Last-Modified. See `EXAMPLES` for the usual way to use it.

  Nothing but the name tells one answer from another, so do this only for files that are the same for all clients, and never for a page that a cookie or a password changes. Unlike a cache, it does not look at Cache-Control or Set-Cookie, asks for nothing anew, and removes nothing. What the server packed with gzip is in the file like that, so take Accept-Encoding away from the request.

  The answer is in `proxy_temp_path` until all of it is here, and gets its name in one step, without a copy where both are on one file system. An answer that breaks off, or that nobody buffers (`proxy_buffering` off), leaves the old file as it is, and so does the answer to a HEAD. When the client leaves, the rest is fetched all the same, unless the request has a body. Writing takes turns with the requests of `dav_methods`.

  An answer goes to no file outside the directory that the configuration names: if a variable brings a .. into FILE, the client gets the answer, and `error_log` says that nothing was written.

- **`proxy_store_access WHO:RIGHTS ...`**\
  Who may use such a file, as with `dav_access` (default user:rw), and the directories that are made for it.

One block cannot have both `proxy_store` and `proxy_cache`. Where one of them is in a block within that of the other, the inner one counts.

### Large files in slices

- **`slice SIZE`**\
  Ask for a file in ranges of SIZE bytes, each with a request of its own (default 0, which asks for all of it at once). A cache then keeps each slice by itself, so that a client who wants the end of a large file does not wait for the beginning. `proxy_set_header` Range `$slice_range` asks for the slice, `proxy_cache_key` needs `$slice_range` too, and `proxy_cache_valid` the status 206. See `EXAMPLES`.

  All slices have to be of the same file. Where a later one has another ETag than the first, or another Last-Modified where there is no ETag, or another size, the answer breaks off, and `error_log` says why. Then a slice that a cache keeps from the old file stays until its time is over, so give files that change new names, or `proxy_cache_valid` a short time.

### Applications (FastCGI)

Many applications, those in PHP above all, speak FastCGI and not HTTP. They get a request as a list of parameters with names, as a program of CGI has them in its environment, and its body.

- **`fastcgi_pass HOST:PORT|unix:PATH|GROUP`**\
  In a location, and in an if in a location: give the requests to the application there, or to those of a group of upstream. With variables, it is worked out for each request, as with `proxy_pass`. Of a `fastcgi_pass` and a `proxy_pass` in one location, the last one counts.

- **`fastcgi_param NAME VALUE [if_not_empty]`**\
  Send this parameter. With `if_not_empty`, an empty VALUE leaves it out. Nothing is sent of itself but the fields of the request, each as `HTTP_` and its name in capitals, with `_` for `-`. A parameter that you give the same name comes in place of the field. Which ones an application needs is in the first example for PHP, under EXAMPLES.

- **`fastcgi_index NAME`**\
  What comes behind a URI that ends with a slash in `$fastcgi_script_name`.

- **`fastcgi_split_path_info PATTERN`**\
  Divide a URI such as /show.php/article/1 in two: the first group of PATTERN is `$fastcgi_script_name`, and the second one `$fastcgi_path_info`. It needs both. A URI that does not match stays whole.

- **`fastcgi_keep_conn on|off`**\
  Ask the application to leave the connection open (default off), for other requests. It then needs keepalive in the group. After an answer without a body, such as a 204, or a 304 that renews a cached answer, the connection is not used again if the application ends the request later than the answer.

- **`fastcgi_catch_stderr TEXT`**\
  Take an answer for a wrong one (`invalid_header`) if the application writes TEXT to its standard error ahead of it. There can be several. All that it writes there goes to `error_log`.

These do the same as the ones with `proxy_` in place of `fastcgi_`: `fastcgi_bind`, `fastcgi_buffer_size`, `fastcgi_buffering`, `fastcgi_buffers`, `fastcgi_busy_buffers_size`, `fastcgi_connect_timeout`, `fastcgi_force_ranges`, `fastcgi_hide_header`, `fastcgi_ignore_client_abort`, `fastcgi_ignore_headers`, `fastcgi_intercept_errors`, `fastcgi_limit_rate`, `fastcgi_max_temp_file_size`, `fastcgi_next_upstream`, `fastcgi_next_upstream_timeout`, `fastcgi_next_upstream_tries`, `fastcgi_pass_header`, `fastcgi_pass_request_body`, `fastcgi_pass_request_headers`, `fastcgi_read_timeout`, `fastcgi_request_buffering`, `fastcgi_send_timeout`, `fastcgi_socket_keepalive`, `fastcgi_temp_file_write_size`, and `fastcgi_temp_path` (default `/var/lib/nginx/fastcgi`). `fastcgi_next_upstream` does not have `http_502` and `http_504`, and of the fields of an answer only Status and those that begin with X-Accel- are kept back. With `fastcgi_request_buffering` off, a body whose length the client does not say still has to be here first, in `client_body_temp_path` if it is long, because `$content_length` has to tell the application how much to read.

`fastcgi_store` and `fastcgi_store_access` do the same for files, and these for a cache: `fastcgi_cache`, `fastcgi_cache_background_update`, `fastcgi_cache_bypass`, `fastcgi_cache_key`, `fastcgi_cache_lock`, `fastcgi_cache_lock_age`, `fastcgi_cache_lock_timeout`, `fastcgi_cache_max_range_offset`, `fastcgi_cache_methods`, `fastcgi_cache_min_uses`, `fastcgi_cache_path`, `fastcgi_cache_revalidate`, `fastcgi_cache_use_stale`, `fastcgi_cache_valid`, and `fastcgi_no_cache`. `fastcgi_cache_key` has no default. Without one, a warning says so, and nothing is kept. A HEAD goes to the application as it is, and what comes of it is not kept, so `$request_method` need not be in the key. A cache keeps the answers of `proxy_pass`, of `fastcgi_pass`, of `uwsgi_pass`, or of `scgi_pass`, but not of two of them.

### Applications (uwsgi and SCGI)

uWSGI, which runs applications in Python above all, and others speak uwsgi or SCGI. An application behind one of these hears the same as one behind FastCGI, on a connection of its own for each request, and its answer ends where the connection does.

- **`uwsgi_pass [uwsgi://]HOST:PORT|unix:PATH|GROUP`**, **`uwsgi_pass suwsgi://HOST:PORT|unix:PATH|GROUP`**, **`scgi_pass HOST:PORT|unix:PATH|GROUP`**\
  In a location, and in an if in a location: give the requests to the application there, as with `fastcgi_pass`. suwsgi:// goes over TLS. Then `uwsgi_ssl_certificate`, `uwsgi_ssl_certificate_key`, `uwsgi_ssl_ciphers`, `uwsgi_ssl_conf_command`, `uwsgi_ssl_crl`, `uwsgi_ssl_name`, `uwsgi_ssl_password_file`, `uwsgi_ssl_protocols`, `uwsgi_ssl_server_name`, `uwsgi_ssl_session_reuse`, `uwsgi_ssl_trusted_certificate`, `uwsgi_ssl_verify`, and `uwsgi_ssl_verify_depth` do the same as the ones with `proxy_`. See `Servers with TLS`.

- **`uwsgi_param NAME VALUE [if_not_empty]`**, **`scgi_param NAME VALUE [if_not_empty]`**\
  One parameter for the application, as with `fastcgi_param`. Only fields of the client go there without a line of these. An application of SCGI looks for the parameter SCGI with the value 1. The size of the body goes there as `CONTENT_LENGTH` in any case, and a line for that name counts for nothing. Of two lines for one name, SCGI gets the last.

- **`uwsgi_modifier1 NUMBER`**, **`uwsgi_modifier2 NUMBER`**\
  The two bytes, from 0 to 255 (default 0), that tell uWSGI which of its plugins the request is for. The first is 0 for Python, 5 for Perl, 7 for Ruby, and 14 for PHP.

- **`uwsgi_string TEXT`**\
  Bytes that go behind the parameters as they are, for a plugin that takes a text, such as code to run. Variables in it count for nothing.

All of the directives above that begin with `fastcgi_` are there with `uwsgi_` and with `scgi_` as well, and do the same, except for `fastcgi_index`, `fastcgi_split_path_info`, `fastcgi_keep_conn`, `fastcgi_catch_stderr`, and `fastcgi_send_lowat`. The directories for bodies are `/var/lib/nginx/uwsgi` and `/var/lib/nginx/scgi`. An application can begin its answer with a status line, as a server does, in place of a Status field. That field gets to the client from `uwsgi_pass`, but not from `scgi_pass`.

### gRPC

A program that speaks gRPC calls another one with a request of [Http/2](#http2), and each of the two can send parts for as long as the call goes on. So both sides need [Http/2](#http2): http2 on for the clients, and `grpc_pass` for the server behind. Every part goes on as soon as it is there, in both directions, and nothing goes to a file. A server that takes a body more slowly than the client sends it makes the client wait.

- **`grpc_pass [grpc://|grpcs://]HOST:PORT|unix:PATH|GROUP`**\
  In a location, and in an if in a location: give the requests to the gRPC server there, or to those of a group of upstream, as the client sent them. grpcs:// goes over TLS, and grpc:// or nothing does not. The port is needed, and no URI may stand behind it, since the URI is the name of the call. rewrite with break changes that. With variables, it is worked out for each request, as with `proxy_pass`.

  What the server sends behind the body, such as grpc-status, goes to the client, and `add_trailer` adds to that. A client of HTTP/1.1 gets it behind the chunks, and one of HTTP/1.0 does not. So only a client of HTTP/1.1 gets no Content-Length where the server gave one. Groups need only keepalive to use a connection again. Each one has one call at a time.

- **`grpc_set_header NAME VALUE`**\
  Send this field to the server, as `proxy_set_header` does. The name of the server in `grpc_pass` goes as `:authority`, unless a Host is set here, and the client's Content-Length and its TE: trailers go along. A field of the client that belongs to its connection does not.

- **`grpc_read_timeout TIME`**, **`grpc_send_timeout TIME`**\
  How long the server may say nothing (default 60 seconds), and how long it may take none of the request. A call whose server is silent for longer needs more. An answer to a ping counts for both. Both go on counting once the answer has begun, but then a server that only keeps the window of [Http/2](#http2) shut has time for as long as it says something.

A client learns of a server that fails from the status 502 or 504, which its library turns into UNAVAILABLE. A page for them can say more, and has to have a 204 or no body. It is in EXAMPLES. A server that breaks off in the middle of an answer makes the client's stream end with `INTERNAL_ERROR`.

These do the same as the ones with `proxy_` in place of `grpc_`: `grpc_bind`, `grpc_buffer_size` (the largest head of an answer), `grpc_connect_timeout`, `grpc_hide_header`, `grpc_ignore_headers`, `grpc_intercept_errors`, `grpc_next_upstream`, `grpc_next_upstream_timeout`, `grpc_next_upstream_tries`, `grpc_pass_header`, `grpc_socket_keepalive`, `grpc_ssl_certificate`, `grpc_ssl_certificate_key`, `grpc_ssl_ciphers`, `grpc_ssl_conf_command`, `grpc_ssl_crl`, `grpc_ssl_name`, `grpc_ssl_password_file`, `grpc_ssl_protocols`, `grpc_ssl_server_name`, `grpc_ssl_session_reuse`, `grpc_ssl_trusted_certificate`, `grpc_ssl_verify`, and `grpc_ssl_verify_depth`. A call is a POST, so only `non_idempotent` in `grpc_next_upstream` lets another server have one that the first one could have seen.

### memcached

memcached keeps values by keys in memory. Another program puts pages there, and this server gives them to clients without asking that program again.

- **`memcached_pass HOST:PORT|unix:PATH|GROUP`**\
  In a location, and in an if in a location: answer a request with the value that the memcached there has for `$memcached_key`, or one of those of a group of upstream. The port is needed, and variables cannot stand there.

  `set $memcached_key` says which value that is, for example `$uri`. map can do that too. The server does not start with `memcached_pass` where nothing defines this variable. A request for which nothing gives it a value, or an empty one, gets 500. A space, a control character, or a % in it goes there as %XX. A key that is not there gets 404, and a memcached that fails gets 502, or 504 where it takes too long. `error_page` can send each of them to the program that makes the page, as in EXAMPLES.

  Content-Type comes from the ending of the URI, as for a file. A client can have a part of a value, or its head alone. Methods other than GET and HEAD get 405. The body of a request goes nowhere.

- **`memcached_gzip_flag NUMBER`**\
  A value is packed with gzip when a bit of NUMBER is set in the flags that it was stored with. Its answer then says Content-Encoding: gzip, and gunzip unpacks it for a client that cannot (default 0, for none).

- **`memcached_next_upstream CASE ...`**\
  When the next server of a group gets the request: error, timeout, `invalid_response`, `not_found`, or off (default error timeout). After `not_found` from the last one, the answer is 404.

These do the same as the ones with `proxy_` in place of `memcached_`: `memcached_bind`, `memcached_buffer_size` (which is all the room that the first line of an answer has), `memcached_connect_timeout`, `memcached_next_upstream_timeout`, `memcached_next_upstream_tries`, `memcached_read_timeout`, `memcached_send_timeout`, and `memcached_socket_keepalive`. Groups need only keepalive to use a connection again.

### Copies of requests

- **`mirror URI|off`**\
  Send a copy of each request to URI, a path of this server, whose location can hand it to another server (default off). There can be several. Nobody gets the answers, so a copy is over once its answer has begun, and the rest of that is not read, unless a cache keeps it. The client does not wait for the copies, but over HTTP/1.1 its connection takes the next request, or ends, only when they are over. Over [Http/2](#http2), other requests go on meanwhile.

- **`mirror_request_body on|off`**\
  Whether the copies have the body too (the default). It then is here in whole before any server gets it, also with `proxy_request_buffering` off.

### Groups of servers

- **`upstream GROUP { }`**\
  In http: several servers for one `proxy_pass`, or for one of the others such as `fastcgi_pass`. They take turns, each by its weight. These directives stand in it.

- **`server ADDRESS[:PORT]|unix:PATH [WORD ...]`**\
  A server, with `weight=NUMBER` (default 1), `max_conns=NUMBER` (default 0 for any number), `max_fails=NUMBER` and `fail_timeout=TIME` (after 1 failure within 10s it gets nothing for 10s, and 0 never leaves it out), backup (only when no other one is left), and down (not at all). A failure is an error, a time that ran out, or a head that is wrong. A status is one where `proxy_next_upstream` names it and another server gets the request, but 403 and 404 never are. An answer that goes to the client is none, whatever its status.

- **`least_conn`**, **`ip_hash`**, **`hash KEY [consistent]`**\
  Choose the server with the fewest connections for its weight, or always the same one for a client's network (the first three parts of an IPv4 address) or for KEY, a text with variables. With consistent, few keys move when a server comes or goes.

- **`random [two [least_conn]]`**\
  Choose a server by chance and by its weight, or of two such the one with fewer connections for its weight.

- **`zone NAME [SIZE]`**\
  Keep turns, failures, and connections in memory that all workers share, so that `max_conns` and `max_fails` count for all of them together. SIZE has to be 32k or more, and groups can share a NAME, of which one says the SIZE. When a worker is killed, its connections no longer count. With the original, they count until it starts again. A reload begins anew.

- **`keepalive NUMBER`**\
  How many idle connections to the servers each worker keeps. For `proxy_pass`, it needs `proxy_http_version` 1.1 and an empty Connection field, and for `fastcgi_pass` only `fastcgi_keep_conn` on.

- **`keepalive_requests NUMBER`**, **`keepalive_time TIME`**, **`keepalive_timeout TIME`**\
  How many requests such a connection has (default 1000), for how long (default 1h), and how long it stays idle (default 60s).

Without zone, each worker counts turns, failures, and connections for itself.

### Upgrades

An application that speaks WebSocket needs `proxy_http_version` 1.1 and the fields Upgrade and Connection, as in the example with a map. When the server answers 101, both sides send what they like, until one of them ends it or `proxy_read_timeout` has passed without a word from either. What a side said before it ended still goes to the other one, for at most `proxy_read_timeout`. As in the original, the last of it can be lost when the other one is still sending at that moment. Only a client of HTTP/1.1 can do that, and only for a protocol that its own Upgrade field names.

### Servers with TLS

With https:// in `proxy_pass`, TLS 1.3 or 1.2 hides what the two servers say from everyone on the way. `Nobody checks who the other server is unless proxy_ssl_verify is on,` as with the original: whoever can get into its place reads all of it. On a network that you do not trust, set `proxy_ssl_verify` and `proxy_ssl_trusted_certificate`.

- **`proxy_ssl_verify on|off`**, **`proxy_ssl_trusted_certificate FILE`**\
  Whether the server needs a certificate that is valid today, for the name of `proxy_ssl_name`, and from an authority whose certificate is in FILE, in PEM (default off). If it has none, the client gets 502, or the request goes to the next server of the group, and the error log says why. On Debian, `/etc/ssl/certs/ca-certificates.crt` has the public authorities.

- **`proxy_ssl_verify_depth NUMBER`**\
  How many certificates may lie between that of the server and the one in FILE (default 1).

- **`proxy_ssl_crl FILE`**\
  Lists of certificates that their authorities took back, in PEM. With it, each authority on the way to FILE needs a list there.

- **`proxy_ssl_name NAME`**, **`proxy_ssl_server_name on|off`**\
  The name of the server, which can have variables (default `$proxy_host`, without its port), and whether to tell the server that name (SNI, default off). A server with several names often needs that to find the right certificate. An address in numbers is never told.

- **`proxy_ssl_certificate FILE`**, **`proxy_ssl_certificate_key FILE`**, **`proxy_ssl_password_file FILE`**\
  A certificate for this side, its private key, and passwords for keys, one a line, for a server that asks its clients for one. The master reads them at the start. With variables in the names, a worker reads all three for each new connection, with its own rights, and the client gets 500 if it cannot. A new certificate in the same file begins with a session of its own, and a connection that is kept goes on with the one that it began with. A certificate or a key can also be data:TEXT or, for the key, store:file:FILE, as with `ssl_certificate`.

- **`proxy_ssl_protocols VERSION ...`**, **`proxy_ssl_ciphers LIST`**\
  The versions of TLS, of TLSv1.2 and TLSv1.3 (the default is both), and the suites for TLS 1.2, as in `ssl_ciphers` (default DEFAULT). TLSv1.1 and TLSv1 work as in `ssl_protocols`, for a server that no one can update.

- **`proxy_ssl_conf_command NAME VALUE`**\
  Set something by its name in SSL\_CONF\_cmd(3ssl), as `ssl_conf_command` does, for connections to servers. SignatureAlgorithms is there too, and of Options only what this side does anyway.

- **`proxy_ssl_session_reuse on|off`**\
  Begin a new connection with what is left of an earlier one to the same server, which costs less (default on).

`proxy_connect_timeout` is also the time for TLS to begin.

## Https

An address speaks [Https](#https) where a listen line has ssl. Each of its servers needs a certificate, unless the server that answers for unknown names has one. Those without show that one, even where `ssl_reject_handshake` is on in the server that it is from. The settings for TLS of that server come with it, `ssl_ciphers` among them. Of their own, only `ssl_buffer_size` and the directives below Certificates of clients count, and those always. A client names the server that it wants before anything else (SNI), and gets the certificate and the settings of that one. Only `ssl_protocols` (but see there for TLSv1.1 and TLSv1) and `ssl_ecdh_curve` come from the server for unknown names, and so do MinProtocol, MaxProtocol, Protocol, Groups, and Curves of `ssl_conf_command`. A client that speaks plain HTTP there gets 400. These directives stand in http and in server.

The master reads all of these files at the start and at a reload, before its workers give up their rights, so that only root needs to read a key. A reload takes a renewed certificate for new connections, and open ones end as they began. If a file is wrong, the reload changes nothing. Messages name a file with a key, and never show what is in it.

- **`ssl_certificate FILE`**, **`ssl_certificate_key FILE`**\
  A certificate with those of its issuers behind it, and its private key, both in PEM. FILE can have both. The key is one for RSA, ECDSA, or EdDSA. A server can have several pairs, for example one with RSA and one with ECDSA. With TLS 1.3, a client gets the one for the first of its own signature schemes that a key here can sign with, whatever the order here. With TLS 1.2, the cipher suite decides between RSA and ECDSA, and of two for ECDSA, a client gets the first whose curve it knows. A path that is not absolute starts at the directory of the configuration, as for all files here.

  FILE can have variables, of those that are known before a request, such as `$ssl_server_name`. A worker then reads both files for each client that does not go on with a session, so it needs the right to read the key, and each such handshake waits for the disk. Nobody looks at them at the start. A client whose files are missing or wrong gets an alert, `internal_error`, and the error log says why. So one server can answer for thousands of names, and a new name needs no reload:

  ```
  server {
      listen 443 ssl;
      ssl_certificate     sites/$ssl_server_name.crt;
      ssl_certificate_key sites/$ssl_server_name.key;
  }
  ```

  The client chooses that name. One with a / in it, or with an empty part such as .. has, is refused here, since it could lead to another directory, where the original opens whatever file that names. Do not use the variable alone as the path, and keep nothing else in the directory. There is no stapling for these. The groups of a pattern in `server_name` have their values here too, as in sites/\$tenant.crt, where the original leaves them empty.

  data:TEXT is the certificate or the key itself in PEM, with or without variables, such as one from a map. Messages show data:... in its place, wherever it comes from. A key in the configuration is as open as that file is, and `-T` prints it.

  A key can also be store:file:FILE, a file in the words of the stores of OpenSSL, which nginx has since 1.29. Debian's takes the whole word as the name of a file.

- **`ssl_password_file FILE`**\
  The passwords of the keys, one on each line, which are tried one after the other.

- **`ssl_protocols VERSION ...`**\
  The versions of TLS that clients may use, of TLSv1.2 and TLSv1.3 (the default is both). SSLv2 and SSLv3 are names too, but no client gets them, and at least one other has to be there.

  TLSv1.1 and TLSv1 are for old devices alone. Their signatures and their checks rest on MD5 and SHA-1, and RFC 8996 forbids them. No client gets one of them unless it is named here and the list of `ssl_ciphers` has `@SECLEVEL=0`. Without that they are names without an effect, so a configuration of earlier years stays at TLS 1.2 and 1.3. Name TLSv1.2 and TLSv1.3 beside them: a client that has a newer version still gets it, and one that was made to take less can tell. For a server of its own:

  ```
  server {
      listen 8443 ssl;
      server_name old.example.org;
      ssl_protocols TLSv1.1 TLSv1.2 TLSv1.3;
      ssl_ciphers HIGH:!aNULL:!MD5:@SECLEVEL=0;
  }
  ```

  Where several servers share an address, the word of its default server counts for all of them. For TLSv1.1 and TLSv1, the server that the client asks for by name has to allow them too, with a line of its own or one in http, and with its own `ssl_ciphers`. Otherwise the client gets the alert `protocol_version`, also when it takes up a session again, and a request over one of these versions whose Host leads to a server that does not allow it gets 421.

- **`ssl_ciphers LIST`**\
  The cipher suites for TLS 1.2, in the form of openssl-ciphers(1) (default HIGH:!aNULL:!MD5). TLS 1.3 has three others: `TLS_AES_256_GCM_SHA384`, `TLS_CHACHA20_POLY1305_SHA256`, and `TLS_AES_128_GCM_SHA256`. Ciphersuites of `ssl_conf_command` takes some of them away, or adds `TLS_AES_128_CCM_SHA256`.

- **`ssl_prefer_server_ciphers on|off`**\
  Take the first suite of LIST that the client has, and not the first one of the client (default off).

- **`ssl_ecdh_curve LIST`**\
  The groups for the exchange of keys, with colons between them, as in X25519MLKEM768:X25519:prime256v1. The default, auto, is all that clients use, with X25519MLKEM768 ahead, which holds against quantum computers.

- **`ssl_dhparam FILE`**\
  Parameters for the suites of TLS 1.2 with DHE, of 2048 bits or more. Without them no client gets such a suite.

- **`ssl_session_cache off|none|[builtin[:NUMBER]] [shared:NAME:SIZE]`**\
  Where sessions are kept, so that a client can go on with one and needs no signature. All workers share NAME, and so do all servers that name it. A megabyte has room for about 6500 sessions. builtin is shared by the workers here too. none (the default) says that a session could be taken up, but keeps none, and off does not say so. A session goes on only at the server block where it began, also where others have the same NAME. At another one, the client gets a full handshake, and so it does after a reload that gave its block other names or another place among the servers.

- **`ssl_session_timeout TIME`**\
  How long a session can be taken up again (default 5m).

- **`ssl_session_tickets on|off`**\
  Let the clients keep their sessions, encrypted (default on). All workers know the key, which changes by itself, and goes on over a reload.

- **`ssl_session_ticket_key FILE`**\
  A file with 48 or 80 random bytes in place of that key, for several machines that serve the same sites with the same configuration. It can be there several times: the first makes tickets, and all open them. Who has the file can read what a client with a ticket sends, so change it often.

- **`ssl_reject_handshake on|off`**\
  End the handshake of clients that ask for this server, for example in the server for unknown names (default off). It needs no certificate.

- **`ssl_buffer_size SIZE`**\
  How much of an answer one record has (default 16k). With less, the first part of a page can be shown sooner.

- **`ssl_stapling on|off`**, **`ssl_stapling_file FILE`**\
  Send the answer of the certificate's authority that it is still valid (OCSP) along with the first certificate (default off). It comes from FILE, in DER, or else from the responder that the certificate names. Each worker asks that one when the first client wants the answer, and the clients until then go without. It asks again when half of the time is over for which the answer holds, or an hour, and five minutes after a responder that was away, wrong, or silent for a minute, or that says anything but "good". No client waits for that. An answer whose time is over goes to nobody. The file of the certificate, or `ssl_trusted_certificate`, needs the certificate of its issuer. Without that, or without a responder with http:// whose name is known at the start, a warning says so, and the server starts without the answers.

- **`ssl_stapling_responder URL`**\
  Whom to ask in place of the responder that the certificate names.

- **`ssl_stapling_verify on|off`**\
  Look whether the issuer of the certificate signed the answer, or someone who may do so for it (default off). Without it, whoever answers in place of the responder can say what he likes, though clients look at it too.

- **`ssl_conf_command NAME VALUE`**\
  Set something that has no directive, or that one of the others says, by its name in SSL\_CONF\_cmd(3ssl). It can be there several times, and counts more than the directives. These are there: Ciphersuites (those of TLS 1.3, with colons between them), CipherString (as `ssl_ciphers`), Groups and Curves (as `ssl_ecdh_curve`), ECDHParameters (one group, or Automatic), DHParameters (a file, as `ssl_dhparam`), MinProtocol and MaxProtocol, Protocol (as in `-TLSv1.2`, with commas, where ALL does not bring TLSv1 and TLSv1.1 back), SignatureAlgorithms (the schemes that this server signs with, such as RSA-PSS+SHA256:ECDSA+SHA256, and that its clients may sign with), ClientSignatureAlgorithms (another list for the clients), NumTickets (how many sessions a new client of TLS 1.3 gets, from 0 to 255, where 2 is usual; one that goes on with a session gets one), and Options, whose words have commas between them and a `-` where they are off: SessionTicket, ServerPreference, and PrioritizeChaCha, which gives ChaCha20 to a client that has it first while `ssl_prefer_server_ciphers` is on. KTLS, Compression, and others are taken where they ask for what this server does anyway. [Limits](#limits) names the rest, which is an error.

- **`ssl_early_data on|off`**\
  Let a client that comes back with a session of TLS 1.3 send its first requests along with its first message (0-RTT), and answer them at once, so that they cost it no round trip ahead of theirs (default off). Each server says so for itself, also one that shows the certificate of the server for unknown names. A request for a server where it is off, which comes ahead over a connection to another one, gets 425 (Too Early). `$ssl_early_data` is 1 for a request that is answered before the handshake is over. Over HTTP/1 and [Http/2](#http2), that is up to 16384 bytes for a client, and over [Http/3](#http3) as much as the limits there allow. Debian's nginx takes none over [Http/3](#http3).

  Until the handshake is over, nobody knows that it is the client who speaks. Someone who hears the first message on its way can send it again, as often as he likes, and each copy would have its requests done once more: a second order, or a second payment. This server therefore takes the same first message only once, whichever worker it comes to, and only within ten seconds of the time that it tells. The data of a copy do not count, and neither do those of any client while a part of the table for that is full. Two ways are left, which no server can close alone. Another machine with the same file in `ssl_session_ticket_key` knows nothing of this one, and takes the copy too. And a client whose connection is cut asks once more over a new one, though this server may have done what it asked. So leave it off where a request that is done twice does harm, or refuse such requests with 425 (Too Early), which tells the client to ask again after the handshake (RFC 8470), as in the example. A server behind this one has to hear of it as well, since it sees no difference otherwise: it can answer 425 itself, which the client gets.

  ```
  location / {
      proxy_pass http://127.0.0.1:8000;
      proxy_set_header Early-Data $ssl_early_data;
  }
  location /orders/ {
      if ($ssl_early_data) { return 425; }
      proxy_pass http://127.0.0.1:8000;
  }
  ```

  Early data only come with a session that began at the same server, with the same cipher suite, protocol, `large_client_header_buffers`, and limits of [Http/3](#http3). With `ssl_session_ticket_key`, none count in the first twenty seconds after the start. Over [Http/3](#http3), they count ahead of the handshake only from a client that shows with a token of its last connection that it has its address, and else once the handshake is over. The secret of a ticket protects them, so whoever gets that key later can read them.

### Certificates of clients

A client can prove with a certificate who it is, as programs, machines, and people with a card do. The server says who may vouch for them, and the variables `$ssl_client_*` say who came. Nothing else has to look at that: with `ssl_verify_client` on, a request without a right certificate gets 400 and an error of its own, whatever its location is.

- **`ssl_verify_client on|off|optional|optional_no_ca`**\
  Whether to ask for a certificate (default off). With on, each request needs a right one. With optional, a client can come without one, and only a wrong one is an error. With `optional_no_ca`, it may also be from an authority that nobody knows, and an application or an if has to look at `$ssl_client_verify`. A client that came for one server cannot ask over the same connection for another one if either of the two asks for certificates (421). Which server that is, the name in the handshake says, and the server for unknown names stands for all other names, and for none. Its own directives here decide, those that it has from the block http included, also where it has no certificate of its own and shows that of the server for unknown names. So nobody is asked for a certificate at a server without `ssl_verify_client`, whatever another one says.

- **`ssl_client_certificate FILE`**, **`ssl_trusted_certificate FILE`**\
  The certificates of the authorities that clients may have theirs from, in PEM. The names of those in the first file go to the client, so that it can choose the right certificate; those in the second one count all the same. With `ssl_verify_client` on or optional, there has to be the first.

- **`ssl_verify_depth NUMBER`**\
  How many certificates may lie between that of a client and one of these (default 1).

- **`ssl_crl FILE`**\
  Lists of certificates that their authorities took back, in PEM. With it, each authority on the way needs a list there, and a certificate that is in one is wrong. The file is read at the start and at a reload.

- **`ssl_ocsp on|off|leaf`**\
  Ask the responders of the authorities whether certificates of clients still count (OCSP, default off): about the client's own with leaf, and about each on the way with on. The client waits meanwhile, up to `client_header_timeout`, and others do not. One that is revoked or that the responder does not know is wrong, and so is one about which nobody gives an answer that its issuer signed, or that names no responder. The logs say which of them it was. Not with `optional_no_ca`. resolver finds the addresses of names while the server runs, and without it those from the start count.

- **`ssl_ocsp_responder URL`**\
  Whom to ask in place of the responders that the certificates name.

- **`ssl_ocsp_cache off|shared:NAME:SIZE`**\
  Where answers are kept as long as they hold (default off), or five minutes where they do not say how long. All workers share NAME. Without it, each connection costs a question for each certificate, also one that goes on with a session. Here is all of it:

```
ssl_client_certificate clients.pem;
ssl_verify_client on;
ssl_ocsp leaf;
ssl_ocsp_cache shared:ocsp:4m;
resolver 192.0.2.53;
```

`error_page` can name a page for each of these errors: 495 for a wrong certificate, 496 for none, and 497 for a request in plain HTTP to a port with TLS. Their pages come with 400 unless `error_page` gives a status, as in `error_page` 497 =301 `https://$host$request_uri`. A session that a client takes up again goes on with the certificate that it began with, and with what that was worth then but for `ssl_ocsp`, until the time of `ssl_session_timeout` is over since it showed the certificate, however often it comes back. A reload with another `ssl_crl`, or with other authorities, ends such sessions. With on, a client that shows no certificate gets no session, so that the next handshake asks it again. Nor does one whose session would be larger than 16 KB because of its certificate.

## Http/2

A client of [Http/2](#http2) asks for many things at once over one connection, and the answers take turns. Browsers use it only with [Https](#https), where client and server agree on it (ALPN). Without TLS, a client that begins with [Http/2](#http2) gets it, as curl `--http2-prior-knowledge` does, and an Upgrade field changes nothing. HTTP/1.1 stays there for everyone else.

- **`http2 on|off`**\
  Speak [Http/2](#http2) (default off). Clients choose it before they name a server, so that the server for unknown names decides for its address. A request over it for a server that has it off gets 421. In http and server, as the others here.

- **`http2_max_concurrent_streams NUMBER`**\
  The requests at a time that a connection may have (default 128), with those whose answers wait for the client to read. One more is refused, and the client can ask again.

- **`http2_chunk_size SIZE`**\
  How much of an answer goes out before another one has its turn (default 8k), also in location.

- **`http2_body_preread_size SIZE`**\
  How much of the body of a request a client may send ahead (default 64k).

- **`http2_recv_buffer_size SIZE`**\
  The buffer that each worker reads into, in http only. It never has less than 64k (the default).

Other settings count for [Http/2](#http2) too: `large_client_header_buffers` for a field and for all fields of a request, `client_header_timeout` for a request that has begun, `send_timeout` for a client that gives an answer no room, `keepalive_timeout` for a connection without requests, `keepalive_requests`, `keepalive_time`, `limit_rate` for each answer, and `limit_conn`, which counts each request. The client learns first that a connection ends, and which request is the last one once all that were on their way are here. A reload lets the answers that have begun end.

A client can say which of its answers it wants first (RFC 9218), as browsers do for the style of a page ahead of its pictures: a request has a field such as Priority: `u=1`, i, or a frame `PRIORITY_UPDATE` says it later. u is from 0, the first, to 7, and 3 without a word. An answer goes out when none with a lower u has something to send. Those with the same u go one after the other, as they were asked for, and those with i take turns. A request that says nothing about it takes turns with `u=3`, i.

`http2_push`, `http2_push_preload`, and `http2_max_concurrent_pushes` bring a warning and nothing else, since browsers no longer take what they did not ask for. So do `http2_idle_timeout`, `http2_recv_timeout`, `http2_max_field_size`, `http2_max_header_size`, and `http2_max_requests`, whose places the settings above have.

## Http/3

[Http/3](#http3) goes over QUIC, which has TLS 1.3 and the work of TCP in one, on top of UDP. A request that is held up by a lost packet holds up no other one, and a phone keeps its connection when it goes from Wi-Fi to another network. A browser asks over [Https](#https) first. A field Alt-Svc in an answer tells it that the server is there over [Http/3](#http3) too, so both have to be there:

```
listen 443 ssl;
listen 443 quic reuseport;
add_header Alt-Svc 'h3=":443"; ma=86400' always;
```

A firewall has to let UDP through to that port. Certificates and all other settings are those of [Https](#https). `ssl_protocols` has to name TLSv1.3, which is all that QUIC uses. With ssl, http2, `proxy_protocol`, backlog, deferred, fastopen, or `so_keepalive` on the same line, quic is an error, and so is the path of a Unix socket, which the original takes.

With reuseport, the system shares the clients out among the workers, and a server for many clients should have it on one listen line of each address. Without it, they do so themselves. Either way, a connection stays with its worker when the client gets another address. A reload lets the requests that have begun end, and the clients of a worker that was killed hear at once that their connections are gone.

Anyone can write from a forged address. So allow, `limit_req`, the logs, and everything else that asks where a client is go by the address that it had before, until it has answered from the new one.

Where several servers share an address, `http3_max_concurrent_streams`, `http3_stream_buffer_size`, and `quic_active_connection_id_limit` count as its default server has them, whatever name the client asks for, as in the original. So do `quic_retry`, `quic_gso`, and `quic_host_key`, and a client that says nothing stays no longer than `keepalive_timeout` of that server.

A connection that is to end, as with `keepalive_timeout` 0, stays until the client has said that it has all of its answers, but no longer than `send_timeout`.

- **`http3 on|off`**\
  Speak [Http/3](#http3) where a listen line says quic (default on). Where a server has it off, no connection for it comes about, and a request for it over that of another server gets 421. In http and server, as the others here.

- **`http3_hq on|off`**\
  Speak HTTP/0.9 over QUIC too (default off), which programs that test QUIC use.

- **`http3_max_concurrent_streams NUMBER`**\
  The requests at a time that a connection may have (default 128), with those whose answers wait for the client to read.

- **`http3_stream_buffer_size SIZE`**\
  How much of the body of a request a client may send ahead (default 64k). Once something reads the body, it can be 256k, or SIZE if that is more.

- **`quic_retry on|off`**\
  Let each new client show first that it has the address that it writes from (default off). That costs it a round trip, and keeps those out who write from the addresses of others to wear the server down. Without it, a new address gets at most three times what came from there.

- **`quic_host_key FILE`**\
  A file whose bytes make the names of connections, the tokens of `quic_retry`, and those that end the connections of a server that is gone. Without it, the server takes random bytes at the start, and keeps them over a reload. A file lets clients of the time before a restart hear at once that they have to begin again. Who can read it can end the connections of others.

- **`quic_gso on|off`**\
  Hand many packets of an answer to the system in one piece (default off), on Linux 4.18 and later. That makes large files faster. A few old network drivers send them wrong.

- **`quic_active_connection_id_limit NUMBER`**\
  How many names of a connection the server keeps for a client that changes them (default 2, and never less).

- **`quic_bpf on|off`**\
  At the top of the file, for files that have it. The original needs a program in the kernel to bring the packets of a client that moved to the right worker. This server needs none, and does the same with either word.

What the section above says of `large_client_header_buffers` and the others, and of Priority, counts for [Http/3](#http3) too.

## Streams

A server in stream has one or more listen lines, and one of these three:

- **`proxy_pass ADDRESS`**\
  Pass all that the client says on to ADDRESS, and all that comes from there back. It is HOST:PORT, unix:PATH, or the name of an upstream block in stream, and can have variables.

- **`pass ADDRESS`**\
  Hand the client to the listen line in this configuration that has ADDRESS, also one in http or mail, as if it had come there. What this server took of it goes along: the header of the PROXY protocol, and TLS.

- **`return TEXT`**\
  Send TEXT, which can have variables, and close the connection.

listen has the words of http that fit, such as ssl, `proxy_protocol`, reuseport, backlog, rcvbuf, sndbuf, `so_keepalive`, and bind, and udp for datagrams. All datagrams of one client to one such line are a session. With `server_name` and TLS, the name that the client asks for chooses among the servers of an address, as in http, and `default_server` is the one for all others.

Before the name is known, a client has to pass the rules of the default server: allow, deny, `limit_conn`, and `set_real_ip_from`. If the name chooses another server, the client has to pass the rules of that one too, and pass leads to those of the next listen line. So a default server with "deny all" keeps everybody out, whatever name they ask for.

All rules of a listen line hold for a client that comes to it by pass, also where the one before it saw to TLS: allow, deny, `limit_conn`, `ssl_verify_client`, and `ssl_reject_handshake`. `ssl_verify_client` goes by the certificate that the client showed there, and by the authorities here. So the first line has to ask for it too, for instance with `"ssl_verify_client optional_no_ca"`, and a client that showed none has none. Where the two lines have other authorities, revoked certificates, or `ssl_verify_depth`, only the certificate itself is known here: one that an authority in between signed is good if `ssl_client_certificate` or `ssl_trusted_certificate` has that authority too. A listen line without ssl has no authorities, so nobody passes its `ssl_verify_client` on with TLS from elsewhere. `limit_conn` counts such a client at both lines, as in the original, so with one zone for both, a limit of 1 lets nobody through.

While the name of a server has no address yet, a client that goes away is let go at once, whatever `resolver_timeout` is. One that said something ahead of its end is waited for up to 30 seconds, since the server still gets that, and so is one that said more than 64 KiB, or that ended with `proxy_half_close` on. Behind the first message of TLS that `ssl_preread` read, the end of a client is one all the same. A client of mail is always let go.

These are for both kinds:

- **`proxy_timeout TIME`**\
  How long nothing may move in either direction (default 10m).

- **`proxy_connect_timeout TIME`**\
  How long a server has to take the connection (default 60s).

- **`proxy_next_upstream on|off`**, **`proxy_next_upstream_tries NUMBER`**, **`proxy_next_upstream_timeout TIME`**\
  Whether the next server gets a client that one does not take (default on), and up to how many are asked, and for how long (default without an end).

- **`proxy_bind ADDRESS [transparent]|off`**\
  The address that the connections to servers come from, with transparent as in http.

- **`proxy_protocol on|off`**\
  Tell the server the address of the client first, in a header of the PROXY protocol (default off).

- **`proxy_download_rate SIZE`**, **`proxy_upload_rate SIZE`**\
  The most bytes in a second to a client, and from it (default 0, for any number). They can have variables.

- **`proxy_buffer_size SIZE`**, **`proxy_socket_keepalive on|off`**\
  How much is read at once (checked, and memory grows as it needs to), and whether the system looks after a quiet connection.

These are for connections:

- **`proxy_half_close on|off`**\
  Whether one side may go on when the other one has nothing more to say (default off).

- **`proxy_ssl on|off`**\
  Speak TLS with the server (default off). The `proxy_ssl_*` directives of http go with it.

- **`ssl_handshake_timeout TIME`**\
  How long a client with TLS has for the handshake (default 60s). The `ssl_*` directives of http count here too, except those that are about HTTP or responders.

- **`ssl_alpn PROTOCOL ...`**\
  The protocols that a client can choose from in its handshake. One that offers only others is refused.

- **`ssl_preread on|off`**\
  Look at the first message of TLS without an end to TLS here, so that `$ssl_preread_server_name`, `$ssl_preread_protocol`, and `$ssl_preread_alpn_protocols` are known when the server is chosen (default off).

- **`preread_buffer_size SIZE`**, **`preread_timeout TIME`**\
  How large that message can be (default 16k), and how long the client has for it (default 30s).

- **`proxy_protocol_timeout TIME`**\
  How long a client has for the header of the PROXY protocol (default 30s).

These are for datagrams:

- **`proxy_requests NUMBER`**\
  Begin a new session after so many datagrams of a client (default 0, for never).

- **`proxy_responses NUMBER`**\
  How many datagrams answer each one of the client. When all of them are there, the session is over. Without it, a session ends after `proxy_timeout`.

map, geo, `split_clients`, set, allow, deny, `limit_conn_zone`, `limit_conn`, resolver, `resolver_timeout`, `set_real_ip_from`, `tcp_nodelay`, `error_log`, `log_format`, and `access_log` are those of http. `access_log` needs a FORMAT here, and writes a line when a session is over. An upstream block can have hash, `least_conn`, random, and zone, and a server in it always names its port.

`$status` is 200 for a session that went well, 400 where the client sent something wrong, 403 where it may not come in, 500 for an error of this server, 502 where no server took the client, and 503 where `limit_conn` refused it. `$protocol` is TCP or UDP, and `$session_time` how many seconds it took. `$bytes_received` and `$bytes_sent` count what came from the client and went to it. `$upstream_addr`, `$upstream_connect_time`, `$upstream_first_byte_time`, `$upstream_session_time`, `$upstream_bytes_sent`, and `$upstream_bytes_received` are about the servers, with a comma between those of several. `$remote_addr`, `$server_addr`, and the like, and those about time, TLS, and the PROXY protocol, are as in http.

## Mail

A server in mail takes clients of IMAP, POP3, or SMTP, asks a server that speaks HTTP who a user is and where that mailbox is, logs the client in there, and passes on all that the two say from then on. listen is as in stream, without udp.

- **`protocol imap|pop3|smtp`**\
  What the clients of a server speak. Without it, the port says that: 143 and 993, 110 and 995, or 25, 465, and 587.

- **`auth_http URL`**\
  The server that knows the users, as in 127.0.0.1:9000/auth. The next part says what it gets and what it answers.

- **`auth_http_header NAME VALUE`**\
  A field that it gets as well, such as a password that it knows this server by. It can be there several times.

- **`auth_http_timeout TIME`**, **`auth_http_pass_client_cert on|off`**\
  How long it has for the answer (default 60s), and whether it gets the certificate of a client (default off).

- **`server_name NAME`**\
  The name of this server in what it says (default the name of the machine).

- **`timeout TIME`**, **`max_errors NUMBER`**\
  How long a client has for each command (default 60s), and after how many errors its connection ends (default 5).

- **`starttls on|off|only`**\
  Whether a client can begin TLS itself, or has to before it logs in (default off). It needs `ssl_certificate` and `ssl_certificate_key`. What a client sends behind the command and ahead of TLS counts for nothing. For TLS from the first byte, listen has ssl.

- **`imap_auth WAY ...`**, **`pop3_auth WAY ...`**, **`smtp_auth WAY ...`**\
  How a client can log in: plain (the default, and login beside it with smtp), login, cram-md5, apop with POP3, external, and none with SMTP, for clients that need not log in. A way that is not here is refused. With plain, a client of IMAP can also use the command LOGIN, and one of POP3 USER with PASS, and AUTH LOGIN.

- **`imap_capabilities WORD ...`**, **`pop3_capabilities WORD ...`**, **`smtp_capabilities TEXT ...`**\
  What a client hears that the servers behind this one can do. The defaults are IMAP4 IMAP4rev1 UIDPLUS, and TOP USER UIDL, and nothing for SMTP.

- **`imap_client_buffer SIZE`**, **`smtp_client_buffer SIZE`**, **`proxy_buffer SIZE`**\
  How long a command can be, and the answer of a server during the login (default 4k each).

- **`smtp_greeting_delay TIME`**\
  Wait before the first word, and refuse a client that does not (default 0, for no wait).

- **`proxy_timeout TIME`**\
  How long nothing may move between the client and its server (default 24h).

- **`proxy_pass_error_message on|off`**\
  Show a client what its server said to a login that failed (default off).

- **`proxy_protocol on|off`**, **`proxy_smtp_auth on|off`**, **`xclient on|off`**\
  Begin with a header of the PROXY protocol (default off), log in at a server of SMTP too (default off), and tell it the client with XCLIENT (default on).

With resolver, a server of SMTP looks for the name of each client, and whether that name has its address. `ssl_*`, `set_real_ip_from`, and `error_log` are as in http.

### The server that knows the users

It gets a GET for each login, with Auth-Method (plain, apop, cram-md5, external, or none), Auth-User, Auth-Pass, Auth-Protocol, Auth-Login-Attempt, and Client-IP. In the first two values that a user chose, controls, spaces, and % are written as %XX. With apop and cram-md5, Auth-Salt is what the client got, and Auth-Pass is its answer. A server of SMTP adds Client-Host, which is \[UNAVAILABLE] without a name and \[TEMPUNAVAIL] where nobody could be asked, and with none Auth-SMTP-Helo, Auth-SMTP-From, and Auth-SMTP-To. Behind the PROXY protocol, Proxy-Protocol-Addr, Proxy-Protocol-Port, Proxy-Protocol-Server-Addr, and Proxy-Protocol-Server-Port are the addresses in the header. With TLS, there are Auth-SSL, Auth-SSL-Protocol, and Auth-SSL-Cipher, and with `ssl_verify_client` Auth-SSL-Verify, Auth-SSL-Subject, Auth-SSL-Issuer, Auth-SSL-Serial, and Auth-SSL-Fingerprint too.

Its answer has these fields, and its status does not count:

- **`Auth-Status`**\
  OK lets the user in. WAIT asks the same again after Auth-Wait seconds, and at least one. Anything else is the text that the client gets. An answer without this field is an error.

- **`Auth-Server`**, **`Auth-Port`**\
  The address, in numbers, and the port of the server with the mailbox.

- **`Auth-User`**, **`Auth-Pass`**\
  Another name and password for the login there. With apop, cram-md5, and external, Auth-Pass has to be there.

- **`Auth-Wait`**, **`Auth-Error-Code`**\
  How many seconds a client that was refused waits until it can try again. Without it, the connection ends. The code of SMTP ahead of the text is 535 5.7.0 if none is given.

A name or a password with an end of a line or another control character in it never gets there, and is an error of the client.

## Logs

- **`access_log FILE|syslog:PARAMETERS [FORMAT] [buffer=SIZE] [gzip[=LEVEL]] [flush=TIME] [if=CONDITION]`**\
  Write a line for each request (default `/var/log/nginx/access.log`), or none with off. FILE can have variables, and is then opened for each line, and only if the directory of root is there. buffer keeps lines back until there are so many bytes, or for the time of flush. gzip packs them (default level 1, and 64k at a time). Each time that lines are written, they are a whole piece of gzip data, so that gunzip and zcat read all that is in the file, also after a crash. With if, only requests for which CONDITION is not empty or 0 have a line.

- **`open_log_file_cache max=NUMBER [inactive=TIME] [min_uses=NUMBER] [valid=TIME]|off`**\
  Keep up to NUMBER logs whose FILE has variables open (default off), until nobody has written to one for TIME (default 10s), if at least `min_uses` lines (default 1) came in that time. valid says how often to look whether the name still has the same file (default 60s).

- **`log_subrequest on|off`**\
  Give the requests of `auth_request`, mirror, `add_before_body`, `add_after_body`, and include in a page lines of their own, by the `access_log` of their locations (default off).

- **`log_format NAME [escape=default|json|none] TEXT ...`**\
  In http: what a line has. combined is there without it. escape says how a value that a client sent is made safe: \\xXX, as in JSON, or not at all.

### Logs to syslog

In `access_log` and `error_log`, syslog: has these parameters, with commas between them:

- **`server=HOST[:PORT]|unix:PATH`**\
  Where the daemon listens, over UDP (default port 514) or at a socket such as `unix:/dev/log`. It has to be there.

- **`facility=NAME`**, **`severity=NAME`**\
  What the lines are sent as: kern, user, mail, daemon, auth, intern, lpr, news, uucp, clock, authpriv, ftp, ntp, audit, alert, cron, or local0 to local7 (the default), and emerg, alert, crit, error, warn, notice, info (the default), or debug. A line of `error_log` has its own level in place of severity.

- **`tag=NAME`**, **`nohostname`**\
  The name of the program in each line, of up to 32 letters, digits, and `_` (default the name that the server was started as), and to leave out the name of the machine.

Lines go out one by one, and nobody waits for the daemon, so some can be lost. `error_log` says when the way to it is lost, once until it is there again.

## Variables

`$args`, `$query_string`, `$arg_NAME`, `$is_args`, `$uri`, `$document_uri`, `$request_uri`, `$request_filename`, `$document_root`, and `$realpath_root` are about the URI and its file.

`$request`, `$request_method`, `$server_protocol`, `$scheme`, `$host`, `$http_NAME`, `$cookie_NAME`, `$content_length`, `$content_type`, `$remote_user`, `$request_length`, `$request_id`, `$request_completion`, and `$request_time` are about the request. `$request_body_file` is the path of the file that has its body, with `client_body_in_file_only`, or where the body was too large for the memory. Without `client_body_in_file_only`, that file has no name any more.

`$status`, `$body_bytes_sent`, `$bytes_sent`, `$sent_http_NAME`, `$sent_trailer_NAME`, `$gzip_ratio`, and `$limit_rate` are about the answer. `$limit_req_status` and `$limit_conn_status` say what came of the limits: PASSED, DELAYED, REJECTED, `DELAYED_DRY_RUN`, or `REJECTED_DRY_RUN`.

`$remote_addr`, `$binary_remote_addr`, `$remote_port`, `$proxy_add_x_forwarded_for`, `$server_addr`, `$server_port`, `$server_name`, `$connection`, `$connection_requests`, `$connection_time`, and `$pipe` are about the connection. `$realip_remote_addr` and `$realip_remote_port` are those of the connection where `real_ip_header` names another client. `$connections_active`, `$connections_reading`, `$connections_writing`, and `$connections_waiting` are the counts of `stub_status`. `$invalid_referer` is that of `valid_referers`.

`$proxy_protocol_addr`, `$proxy_protocol_port`, `$proxy_protocol_server_addr`, and `$proxy_protocol_server_port` are the addresses and the ports of the client and of the server in the header of the PROXY protocol. In its version 2, `$proxy_protocol_tlv_NAME` is one of the other values there, where NAME is alpn, authority, `unique_id`, netns, ssl, `ssl_verify`, `ssl_version`, `ssl_cn`, `ssl_cipher`, `ssl_sig_alg`, `ssl_key_alg`, or a number such as 0xea or `ssl_0x22`.

`$hostname`, `$msec`, `$nginx_version`, `$pid`, `$time_iso8601`, and `$time_local` are about the server. `$nginx_version` is the version of this program, as in 0.1.0.

`$https` is on for [Https](#https) and empty without it. `$ssl_protocol`, `$ssl_cipher`, `$ssl_ciphers`, `$ssl_curve`, `$ssl_curves`, `$ssl_server_name`, `$ssl_alpn_protocol`, `$ssl_session_id`, and `$ssl_session_reused` (r for a session that was taken up, or else a dot) are about its handshake. `$ssl_ciphers` and `$ssl_curves` have the first 512 that the client offers.

With `ssl_verify_client`, `$ssl_client_verify` is SUCCESS, NONE for a client without a certificate, or FAILED: with the reason behind it. `$ssl_client_s_dn` and `$ssl_client_i_dn` are the names of the client and of its authority, as in `CN=anna,O=Example` (RFC 2253), and `$ssl_client_s_dn_legacy` and `$ssl_client_i_dn_legacy` the same as in /O=Example/CN=anna. `$ssl_client_serial` is the number of the certificate, `$ssl_client_fingerprint` its SHA-1, `$ssl_client_v_start` and `$ssl_client_v_end` the time from and to which it is valid, and `$ssl_client_v_remain` the days that are left. `$ssl_client_escaped_cert` is the certificate in PEM with %XX, which fits into a field for an application. `$ssl_client_raw_cert` is the plain PEM, and `$ssl_client_cert` has a tab ahead of each line but the first. All are empty without a certificate.

`$slice_range` is the range of the slice under way, as in `bytes=0-1048575`, with slice, and empty without it. `$uid_got` and `$uid_set` are the identifiers of userid, and `$uid_reset` asks for a new one.

`$modern_browser` and `$ancient_browser` have a value for a browser that is modern or ancient, as `modern_browser` says, and are empty for the other kind. `$msie` is 1 for Internet Explorer, and empty for others.

`$date_local` and `$date_gmt` are the time, of this server and of Greenwich, in the form that config timefmt= gives them in a page.

`$http2` is h2 for [Http/2](#http2) over TLS, h2c for [Http/2](#http2) without it, and empty for others. `$http3` is h3 for [Http/3](#http3), hq for HTTP/0.9 over QUIC, and empty for others.

`$fastcgi_script_name` and `$fastcgi_path_info` are the two parts of the URI that `fastcgi_split_path_info` and `fastcgi_index` make. `$memcached_key` has a value only where set, map, or the like gives it one.

`$proxy_host` is the name in `proxy_pass`, with the port if it has one there, and `$proxy_port` is the port alone. `$upstream_addr`, `$upstream_status`, `$upstream_connect_time`, `$upstream_header_time`, `$upstream_response_time`, `$upstream_response_length`, `$upstream_bytes_received`, and `$upstream_bytes_sent` are about the other server, and have a value for each one that was asked, with a comma between them, and a colon where the request went on to another URI, such as that of `error_page`. With `fastcgi_pass` and `grpc_pass`, `$upstream_response_length` has the frames of the records too. `$upstream_http_NAME` and `$upstream_cookie_NAME` are a field and a cookie of the last answer, and `$upstream_trailer_NAME` is a field behind the body of one from `grpc_pass`. `$request_body` is a body that is in memory. `$upstream_cache_status` says what came of the cache: HIT, MISS, EXPIRED, BYPASS, STALE, UPDATING, or REVALIDATED, and nothing without one. `$upstream_cache_last_modified` and `$upstream_cache_etag` are the time and the ETag of the kept answer, and have a value only with `proxy_cache_revalidate`, and where `$upstream_cache_status` is EXPIRED.

## Limits

These are missing, and stop the start:

- of TLS: engine:, and store: except for store:file:, in `ssl_certificate_key`
- of `ssl_conf_command`: RecordPadding, VerifyMode, all that name files except DHParameters, and of `proxy_ssl_conf_command` and those like it DHParameters and ClientSignatureAlgorithms too, and of Options: Bugs, CANames, StrictCertCheck, AllowNoDHEKEX, PreferNoDHEKEX, UnsafeLegacyRenegotiation, UnsafeLegacyServerConnect, KTLSTxZerocopySendfile, TxCertificateCompression, and RxCertificateCompression, and `-NoRenegotiation`, `-EncryptThenMac`, `-ExtendedMasterSecret`, `-MiddleboxCompat`, and `-AntiReplay`
- of proxying: engine: and store:, except for store:file:, in `proxy_ssl_certificate_key`, and purger= in `proxy_cache_path`
- of upstream: the words resolve, service, `slow_start`, route, and drain of server, which Debian's nginx 1.26 does not know either
- of FastCGI, uwsgi, SCGI, gRPC, and memcached: the same words of their directives
- perl, `perl_modules`, `perl_require`, and `perl_set`: this server runs no code of a language, by choice, and leaves that to a program behind `fastcgi_pass`, `uwsgi_pass`, or `proxy_pass`
- `mp4_limit_rate` and `mp4_limit_rate_after`, which Debian's nginx does not know either
- `ssl_engine`, because there are no engines

TLS 1.1 and 1.0 have to be named in `ssl_protocols`, also beside `@SECLEVEL=0`. The suites with ARIA or PSK are missing, and so are those without a certificate, and those without encryption. Those with Camellia need their own name or CAMELLIA in LIST, where ALL and HIGH of the original have them too. Those with `CCM_8` need their own name, AESCCM8, or AESCCM, and `@SECLEVEL=0` beside it, where `ALL:@SECLEVEL=0` of the original has them too. LIST can have the names of missing suites, as it can have any unknown one. A name for a group that is missing is an error. A key with a password needs `ssl_password_file`, since nothing asks for one. A certificate with a key below 2048 bits for RSA, or with a key that is not its own, is an error, also where the original takes the second.

Of two certificates for ECDSA in one server, the original uses only the last. Here both count, as `ssl_certificate` says. A server with a certificate goes by its own `ssl_session_timeout`, where the original takes that of the server for unknown names, and by its own `ssl_session_tickets`, where the original gives no tickets with TLS 1.2 if either server has them off. A client that shuts down its half of the connection still gets the whole answer over HTTP/1.1 and older versions, where the original breaks it off. Over [Http/2](#http2) the answer breaks off here too.

With `ssl_verify_client`, what a client showed counts only at the server that its handshake was for. A request over the same connection for another one gets 421 if either of the two asks for certificates. The original lets it in if that other one asks for none, and also at one with other authorities if the handshake named no server, or an unknown one. It goes by the names, so that a second name of the same server gets 421 there, and is let in here. For a server without a certificate of its own, the original looks at certificates as the server for unknown names says: a client is asked for one where `ssl_verify_client` is off, one of an authority that only the other server knows gets in, and where that one asks for none, nobody does. Here the server's own directives count, and it does not start with `ssl_verify_client` on or optional and without `ssl_client_certificate`. A session that began at another server gets a full handshake. The original goes on with it if the second server asks for no certificates, and else answers 421, or ends the connection. In the original, a client that had no certificate, and comes back with one and with its ticket, gets 400 until that is too old. A certificate of a client can have a key for RSA, for EdDSA, or for ECDSA with a curve that TLS 1.3 has; one for DSA, ML-DSA, or secp256k1 counts as none. One that comes by way of an authority with constraints on names, or with policies that it insists on, is wrong. A session of a client whose certificate was wrong is not kept. A file for `ssl_crl` without a list in it is an error, where the original starts. With `optional_no_ca` and `ssl_crl`, a client whose chain ends in an unknown certificate that signed itself gets in, and `$ssl_client_verify` is FAILED:self-signed certificate in certificate chain. The original answers 400. `$ssl_client_cert` in `proxy_set_header` is one field that an application can read. That of the original has ends of lines in it, and a server behind it that is strict, such as nginx, answers 400. In `$ssl_client_s_dn` and `$ssl_client_i_dn`, and in those with `_legacy`, a rare attribute such as info has its number for a name, as in `0.9.2342.19200300.100.1.4=#0C04696E666F`, where the original writes `info=info`.

Neither server puts a number of its own into a question to a responder (the nonce of RFC 8954), so that someone in between can give an older answer again until its time is over, and one that names no end for good. The answers of responders come over http://, as their signatures protect them; https:// is an error here as there. The original staples an answer without an end for as long as nothing better comes. Here it goes after 70 minutes.

In stream, the original asks allow, deny, `limit_conn`, and `set_real_ip_from` only of the default server of an address, whatever name the client asks for. Here a server that a name chose has its own say too. So a name that has a "deny" of its own is shut, and `set_real_ip_from` has to be in each server that needs it.

In stream, the original does not see that a client left while the name of its server has no address yet, and keeps it until `resolver_timeout` is over, or for good where that is 0.

In mail, the original takes a password in plain text or by LOGIN whatever `imap_auth`, `pop3_auth`, and `smtp_auth` say, and only does not offer it. Here a way that they do not name is refused. If clients log in that way, name it, as in `imap_auth` plain cram-md5.

Ciphersuites of `ssl_conf_command` counts for each server by its name. The original goes by that of the server for unknown names.

The original keeps connections and sessions for a server, whoever asked for them. So a location with `proxy_ssl_verify` can get one there that began without a look at the certificate, and one without `proxy_ssl_certificate` can come with that of another location. Here they are only for locations with the same `proxy_ssl_*` settings, the same name, and the same certificate, so there can be more handshakes. Where `proxy_ssl_verify` is on, a connection that ends without the word of TLS that it does is an error, because someone in between could have cut the answer off; where it is off, that is an end like any other, as in the original. An address in numbers can be the name of a server whose certificate has it, a dot at the end of a name does not count, and a chain that is longer than `proxy_ssl_verify_depth` is refused with that reason. TLS 1.2 goes on with an earlier session only at a server that keeps sessions itself, and not with a ticket. `proxy_ssl_protocols` needs one of the two versions that are there.

[Http/2](#http2) is stricter than the original's where a client breaks its rules: a frame for a stream that never began, `PUSH_PROMISE`, or a field of the request line behind the others is an error. Each field counts with 32 bytes more than it has against `large_client_header_buffers`. A client that sends more than about a thousand frames that ask for nothing, such as PING, SETTINGS, and empty DATA, or that cancels some 250 requests, ahead of any answers that make up for them, loses the connection. The original goes by the ranks of RFC 7540, which the protocol has given up (RFC 9113), and not by those of RFC 9218. Here it is the other way around. An answer to [Http/2](#http2) goes through the memory of the worker, also with sendfile.

A few directives have nothing to do here, are checked, and change nothing: the sizes of hash tables `(*_hash_max_size` and `*_hash_bucket_size`), because tables grow as they need to; `client_body_in_single_buffer`, because a body in memory is always in one piece; `lock_file`, `accept_mutex`, and `accept_mutex_delay`, because nothing needs the lock; `pcre_jit`, because patterns are not translated to machine code; `timer_resolution`, because the time costs no system call; env, because every process has the whole environment; `connection_pool_size`, `request_pool_size`, `http2_pool_size`, and `http2_streams_index_size`, because memory grows as it needs to; and `worker_aio_requests` and `debug_points`, which are for ways of reading and debugging that are not here.

With `open_file_cache`, the original goes on to give out a file that it may no longer read, as after chmod 600. The original converts the bytes of a 206 of another server to another character set, so that they are not those that Content-Range names. Here they stay as they are.

Text is converted without a loss where the original has one: a wrong byte of UTF-8 becomes a question mark, and the letter behind it stays, where the original drops that too, and a part of an answer that has only characters beyond ASCII goes out, where the original can close the connection. After a log with variables is renamed, the next line begins a new file, where the original loses the line. A NAME of charset that turns out empty leaves the character set out, where the original closes the connection.

Some of what the original lets through to another server does not go there. A space or a control character that a variable puts into a URI is sent as %XX, so that nobody can add a line to a request, and a fragment (#...) that a client sends stays here. The body of a request that is refused with 400 or 413 goes to no server that has the page for that, and a body of which one server got a part goes to no other. A request that lost its body goes to a server only with GET or HEAD. With any other method, such as a PUT with `error_page` 413 = `@NAME`, the client gets the error in place of the page. The original sends that PUT on with an empty body, which can take the place of a file there. A kept connection serves only locations with the same `proxy_bind` and the same settings for TLS. Where `proxy_method` makes HEAD of a request, the client gets an empty body, and no length of one that never comes. `proxy_set_header` cannot give Content-Length or Transfer-Encoding a value, because they say where the body ends; an empty value leaves them out. An answer in HTTP/0.9, or with a status below 100, or with a bare carriage return in its reason phrase, gets 502, and so does a 101 for a protocol that the client did not ask for. The original passes the last two on. Answers ahead of the real one, such as 100 and 103, are not passed on. hash and `ip_hash` give a key to a server in a way of their own, so that this server and the original send the same client to different ones. X-Accel-Charset counts for text of any type. The question of `auth_request`, and a copy without the body, say nothing of a length, where the original sends the Content-Length of the client without the body that it speaks of, unless `proxy_set_header` takes it away. Where `auth_request` fails with an error, and a password was asked for too, the page that `error_page` names comes with the status that belongs to it, and with WWW-Authenticate. The original answers 401 with a page of its own then. `$upstream_response_length` counts what was read of the answer to a copy, or to the question of `auth_request`, where the original has 0.

An application behind `fastcgi_pass`, `uwsgi_pass`, or `scgi_pass` gets no Proxy field as `HTTP_PROXY`, because many programs take that for the proxy of their own requests, and a client could then choose it. The original sends it, unless a line such as `fastcgi_param` `HTTP_PROXY` "" takes it away. A body whose length the client does not say goes to an application once it is whole, whatever `fastcgi_request_buffering` and its like say. With off, the original sends it on as it comes, with `$content_length` empty, and PHP then takes it for an empty body: a PUT could empty a file. With FastCGI, an answer whose connection closes before the application says that it is over is cut, even where it has all of its Content-Length: no cache keeps it, and over [Http/2](#http2) the client learns that. Over HTTP/1.1 it has all that the head promised, and cannot tell. The original takes it for a whole one. A Status that is not a number of three digits from 200 on gets 502, where the original sends 100, 101, and longer ones on. A line of its head that is no field gets 502 too, and so does a status line with 101, while one with another code below 200 is passed over with its fields. The original sends all of these on. Without `fastcgi_cache_key`, or that of the other two, the original keeps one answer for all requests, and it keeps the answer to a HEAD, without its body, for a GET with the same key. Neither is kept here. The `CONTENT_LENGTH` of SCGI is always that of the body which follows. The original sends a second one if `scgi_param` has it, and says what came so far, or what does not come, with `scgi_request_buffering` or `scgi_pass_request_body` off. The application then waits, or cuts the body. It also sends both of two `scgi_param` lines for one name, which SCGI does not allow. For uwsgi, a `uwsgi_param` `CONTENT_LENGTH` with a value names the size of the body that follows, and is empty where none does: with `uwsgi_pass_request_body` off, for the question of `auth_request`, for a copy without the body, and for the page of a request whose body was refused. The original names the size that the client gave, and the application waits for a body that never comes. uWSGI hangs up without a word when its answer over TLS is over, so `uwsgi_ssl_verify`, unlike `proxy_ssl_verify`, does not tell an answer that someone cut from a whole one, unless that has a Content-Length. The original does not either. The client gets such an answer, but no cache keeps it while `uwsgi_ssl_verify` is on. The text of standard error is one line in `error_log`, with ? for the end of each of its lines.

With `grpc_pass`, interim answers such as 100 and 103 are passed over, where the original answers 502. What comes behind an answer with a Content-Length gets to a client of HTTP/1.1 as well, in chunks, where the original leaves out all of it, grpc-status too. An answer to HEAD, and a 304, have no Content-Length unless the server gives one, where the original has 0. A call that the server says it did not look at, on a connection that an earlier call left, goes out once more on another one, unless some of its body is gone already. The original answers 502. What a client sends behind the body of its request goes to no server, as with the original, which ends the connection of the client.

Where no server of a group is left after `not_found` or a status of `proxy_next_upstream`, because the others failed before, the client gets the 404 or that status. The original answers 502.

With `proxy_store` and those like it, a .. that a client brings into the name of the file, and a name that begins with `.teapot-`, keep the answer from becoming a file. The original writes the first one wherever it leads. A FILE that does not begin with a slash is below the prefix, where the original looks from the directory that it was started in. When a client has left before a request with a body has its answer, nothing is written. The original goes on. The log has 499 for a client that left.

With `client_body_in_file_only`, a body also has a file with a name where `error_page` or mirror brought it there from a location without that directive. In the original it has none then, or `$request_body_file` is the path of one that is gone. Where it comes from a location with another directory for bodies, or with clean in place of on, or the reverse, it has a file of its own, and the original uses the first one.

Of WebDAV, PROPFIND, PROPPATCH, LOCK, UNLOCK, and OPTIONS are missing, as they are in the original, so most programs that mount a WebDAV folder cannot. Where a client could lose or reach files that it did not name, this server does less than the original: DELETE removes a link, and never what it leads to, where the original empties a directory behind a link in the one that it deletes. COPY and MOVE take the place of a link, where the original writes the copy to the file behind it. A file, or a directory, can go neither to itself, nor to one that is in it, nor to one that it is in (403), where the original leaves an empty file, or deletes the directory first. Only MOVE of a file to its own name gets 204, and changes nothing. A new copy of a directory is whole before it takes the place of an old one, and a part that cannot be read stops it. Where the old one has a directory that this server cannot empty, the answer is 403, and all of it stays. The requests that change files take turns, those of all workers, so each finds the files as the one before left them. With Overwrite: F, one of several clients that ask for one name gets it, where the original can give it to two, and the copy of the first is lost. What a client uploads to the source of a MOVE goes along, or stays there, where the original can delete it. A copy is made before its turn. If a client has changed the source by then, MOVE to another file system copies it again in its turn, and the others wait for that. A worker that waits serves no other client meanwhile. Before it copies, it looks whether the rights of the source let all of it go, and if not, the answer is an error, and nothing changes. If the source still cannot be removed as a whole once the copy has its name, the answer is an error too: the copy is whole then, and a part of the source may be gone. What another program changes in the same files at that moment is not covered, as with the original. The original copies all that is in a directory for Depth: 0 as well. Where the Destination is in another location, the answer is 403, because that one can have other rules, or a server that runs its files. The original asks only for the same server, and puts the file below the root of the first location. A Destination with .. anywhere, or with a bad %XX, is wrong (400), and in a location with a pattern and an alias there is none, so COPY and MOVE get 403 there. The directory that root or alias names itself stays (403). A directory goes with all that is in it, also with what another location has to itself: COPY takes along what a location inside it denies, and whoever may read the copy can read that. So keep such files elsewhere. While a file or a directory is on its way, its name begins with `.teapot-`. No client can give such a name, or move or copy what has one (403), but DELETE removes it. COPY of a directory goes without what has such a name in there, and MOVE takes it along. One is left behind if the server is killed then, or if the directory around it is moved before all of it is there. An upload gets 500 then. One also stays, and `error_log` has its name, if a directory that was replaced cannot be removed after all. PUT with neither a Content-Length nor chunks gets 500, as from the original. With Content-Length: 0, it makes an empty file.

A page that is packed already, by `gzip_static` or by another server, gets no texts of `add_before_body` and `add_after_body`, where the original puts them around it as they are, and no client can unpack that. gunzip unpacks it first. The original asks for these texts with all the fields of the client, so that a text can come packed, in part, or not at all.

The original asks for the parts of a page with the body of the client and with all of its fields, so that a part can come in gzip, or only in part. In a block for stub=, it shows the commands as they are if the answer has a Content-Length of 0 or comes from a location without ssi, and the whole block once more if a page uses it again. A command with an unknown name in there shows the error text here, and the original leaves it out. Behind an endblock, it shows the rest of a branch of an if that does not hold. It loses the end of a page if that could be the beginning of a command, such as \<. A command without an end is lost in both.

With slice, the original goes on with the next slice where one ends early, and leaves a hole in the file. Here the answer breaks off. The original looks only at the ETag, and at Last-Modified and the size not at all, so that two files can end up in one answer. Where a client asks for a range and gets the whole file after all, as with gzip on, `add_before_body`, or `max_ranges` 0, the slices here begin at the first. The original begins at the range, and what the client gets lacks the bytes ahead of it.

In a part of a film whose sounds all have one size, the original names a wrong place for the first of them, and a wrong number, so that the sound can be off by a part of a second. Here both are right. A film whose pictures are in several parts of the file (mdat), or in one that goes on to its end without a size, is an error there, and is cut here. A track that has nothing in the time that was asked for is left out. Many films have a list for a track that says what of it is shown when (an edit list), for example of a sound that begins half a second behind the pictures. The original loses these lists, also with `start=0`, so that the sound is off by as much. Here they stay, cut to the time that was asked for, and start and end are in the time that a player shows. A film has its index and its data within its first 1000 boxes, or is an error, since each of them costs a read from the disk. The original looks at all of them.

Over [Http/3](#http3), `$http_host` is the name that the client asked for, where the original leaves it empty, and the field Priority counts, which the original passes over. Each lost packet counts there as a sign that the line is full (RFC 9002), so that other connections on it keep their part. On a network that loses packets for another reason, such as a weak radio link, a large answer takes several times as long as from the original, and about as long as over [Http/2](#http2): with 1 to 3% of the packets lost, 2 to 20 MB took 0.8 to 1.4 times as long on lines of 20 and 100 ms, and with 10%, 0.4 to 1.1 times. Packets that only come in another order count as lost at first, and no longer once the server has seen that.

Where an answer goes to a cache, the request to the server goes on when its client leaves, as with the original, and the log has 499 for a client that left before the answer began. Such an answer is kept here, and the original does not keep it. The request still counts for `worker_connections`, `limit_conn`, `http2_max_concurrent_streams`, and `http3_max_concurrent_streams`. Where `worker_connections` has no place left, it ends, and nothing is kept. An answer whose first line is wrong is an error for `proxy_cache_use_stale`.

Where the server block refuses a request with 403, and its body is above `client_max_body_size`, the page of the 403 comes without the body, where the original answers 413. The page for a range that a file does not have (416) has no ETag, where the original sends that of the file. Without `/var/lib/nginx` the original never starts, and this server does where no request can write there, as one for `proxy_pass` or the PUT of `dav_methods` can.

Two listen lines of one address can both have a word such as `backlog=NUMBER` or `rcvbuf=SIZE`, if they say the same. The original takes such words at one of them only.

A name server that refuses a connection makes way for the next one at once, where the original waits until its time is over. An answer that is good for no time (a TTL of 0) serves only the clients that wait for it. A resolver that has a path of a Unix socket for its server is an error, where the original starts and finds no name. Where `set_real_ip_from` stands in a location, set in front of it still sees the address of the connection, and `$remote_addr` has the client's from then on; with the original, it keeps the first of the two that anyone asked for.

The shares of `split_clients` come from a hash of this program's own, so that a client can be in another share than with the original. A line there that does not have two words is an error. A variable whose value needs the variable itself is empty in there, and `error_log` says so. The original goes around about 100 times first, so that the value can be another one. A header of the PROXY protocol may come in several parts and be as long as its version 2 allows, where the original gives up. One of version 1 with something in place of an address, or with a line that is longer than 107 bytes, is refused. A part of an answer in gzip that another server sends (206) goes to every client as it is, since nobody can unpack it without the parts ahead of it. With gunzip, a 304 of another server that names gzip loses that name for a client without gzip, where the original closes the connection without an answer. Where data in gzip are damaged or cut, the connection ends early in both, but one of the two can have sent the head, with the status 200, and a part of the body before that, where the other sends nothing. An empty file for `gzip_static` always, or an empty answer that names gzip, goes out as an empty answer that still names gzip, where the original closes the connection.

A name from a variable that has a space or a control character in it gets 502, and no name server is asked for it. The original sends it on in the Host field, so that a client whose text is a part of the name can add lines to the request. The original changes the texts and carries out the commands of a part of a page (206) too, and its Content-Range is wrong then. An answer that `sub_filter` changed, and a 304 for it, has no Accept-Ranges here, since the ranges of the other server are those of the page before that.

Patterns are those of PCRE that grep `-P` has. One that takes too many steps for a text does not match it.

A password hashed with yescrypt, which mkpasswd makes on Debian, is right only where the program `/usr/libexec/yescrypt-hash` is installed, which checks it (see [passwd(5)](passwd.5.md)).

In stream, listen with a Unix socket has no udp. In mail, `ssl_certificate` has no variables, and every wrong command counts for `max_errors`.

## Related

[teapot(8)](teapot.md), [curl(1)](curl.md), [grep(1)](grep.md), [mkpasswd(1)](mkpasswd.md), [logrotate(8)](logrotate.md)

[Manual page](../../userland/man/pages/man5/teapot.conf.5) · [All commands](README.md)
