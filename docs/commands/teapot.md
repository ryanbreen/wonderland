<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/teapot.8. Do not edit it by hand. -->

# teapot

Web server compatible with nginx: serve files over HTTP, and give requests to other servers.

Compared with **nginx 1.26.3**, the version in Debian 13, in all of its [123 test cases](../../userland/teapot/suite).

> [!NOTE]
> **What's missing:** Changing pictures (`image_filter`), XSLT, and Perl. TLS 1.1 and older. Going to a server with the client's own address (`transparent` in `proxy_bind`). It refuses a directive that it lacks, and names its line. [Limits](#limits) has more.

> [!WARNING]
> This server has had no outside audit. The workers have few rights, no path leads out of a root with .., and what clients send cannot begin a line in a log or a header.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Signals](#signals) · [Exit status](#exit-status) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

Serve the directory /srv/site on port 8080 in the foreground, as any user, with this configuration in site.conf:

```
daemon off;
error_log stderr;
pid site.pid;
events {}
http {
    types {
        text/html html;
        text/css css;
        image/svg+xml svg;
    }
    access_log off;
    server {
        listen 8080;
        root /srv/site;
    }
}
```

```sh
teapot -t -p . -c site.conf
teapot -p . -c site.conf
```

Take on a changed configuration, but only if it is good:

```sh
teapot -t && teapot -s reload
```

Give all requests to an application on port 3000 of this machine:

```
server {
    listen 80;
    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    }
}
```

Give the pages of a site that end in `.php` to PHP. The lines for fastcgi.conf are in [teapot.conf(5)](teapot.conf.5.md):

```
server {
    listen 80;
    root /srv/site;
    index index.php;
    location ~ \.php$ {
        try_files $uri =404;
        include fastcgi.conf;
        fastcgi_pass unix:/run/php/php-fpm.sock;
    }
}
```

Have it answer to nginx too, in the directory of the program and in the two of its manual pages. scripts/install.sh makes the first link with `--original-names`:

```sh
ln -s teapot nginx
ln -s teapot.8 nginx.8
ln -s teapot.conf.5 nginx.conf.5
```

## Usage

```
teapot [-?hqTtVv] [-c FILE] [-e FILE] [-g DIRECTIVES] [-p DIRECTORY] [-s SIGNAL]
```

teapot is a drop-in clean-room reimplementation, compatible with the configuration and commands of nginx: the Wonderland equivalent of nginx. NGINX is a registered trademark of F5, Inc., and Wonderland is not affiliated with F5 or endorsed by it.

The options, the configuration language, the variables, the signals, and the files are those of nginx, so a script or a configuration that was written for it works here. Where scripts call it nginx, make a link of that name, as under EXAMPLES. Its messages then begin with "nginx:", as they expect.

The service script and the log rotation of Debian's nginx package need a server that was started as nginx, for example with "service nginx start". They look for a process with that short name. If the server was started as teapot, they leave it alone and report no error: it is not reloaded or stopped, and after a rotation it still writes to the renamed log. teapot `-s` and nginx `-s` reach it by either name.

teapot is a web server, and stands in front of others, also of servers of mail and of any other protocol. It reads its settings from `/etc/nginx/nginx.conf`, which [teapot.conf(5)](teapot.conf.5.md) describes, opens the addresses and log files that they name, and goes into the background. There it runs as a master, which reads the configuration and minds the workers, and as many workers as `worker_processes` asks for, which serve the connections. The workers give up the rights of root for those of the account that user names, or nobody.

The addresses are open when the command returns, so a client can connect at once. An address that is in use is tried five times in two seconds and a half, and then nothing starts.

Once the server is in the background, its messages go to the error log only.

## Options

- **`-?`**, **`-h`**, **`--help`**\
  Display usage information.

- **`-c FILE`**\
  Read FILE instead of `/etc/nginx/nginx.conf`. A relative path starts at the directory of `-p`.

- **`-e FILE`**\
  Write errors to FILE where the configuration names no `error_log`, and the errors that come before it is read. stderr means standard error, which is the default.

- **`-g DIRECTIVES`**\
  Read DIRECTIVES, which each end with a semicolon, ahead of the configuration. They are for the top level, such as "daemon off;", and may not begin a block.

- **`-p DIRECTORY`**\
  Look for relative paths in DIRECTORY (default `/usr/share/nginx`). Those of include start at the directory of the main configuration file.

- **`-q`**\
  With `-t` or `-T`, say nothing when the configuration is good.

- **`-s SIGNAL`**\
  Send a signal to the server whose pid file the configuration names, and exit: `stop` ends it at once, `quit` ends it when its requests are done, `reload` has it read its configuration again, and `reopen` has it open its log files again.

- **`-T`**\
  Check the configuration as `-t` does, and print it with every file that it includes.

- **`-t`**\
  Check the configuration, open the files and addresses that it names, and exit. An error names its file and line. Nothing listens, and a server that runs is left alone, and keeps all of its clients.

- **`-V`**\
  Display the version, and name the modules that are here by the parameters that build them into nginx, such as `--with-http_realip_module`. Those that nginx has without such a parameter, such as the one for FastCGI, are not in the list, and [teapot.conf(5)](teapot.conf.5.md) says which of them are missing.

- **`-v`**, **`--version`**\
  Display the version. `-v` also names the version of nginx that this one is compatible with, on standard error as nginx does. Called nginx, it begins with "nginx version: ".

## Signals

The master takes these signals:

- **`TERM`**, **`INT`**\
  End at once. Connections break off.

- **`QUIT`**\
  Accept no more connections, and end when those that are there have their answers, or after `worker_shutdown_timeout`.

- **`HUP`**\
  Read the configuration again. If it is good, new workers take new connections with it, and the old ones finish what they have. An address that both have stays open meanwhile, so no connection is refused. If the configuration is wrong, the error log says why, and everything goes on as before. A connection that waits for another request is closed, as at any other time; clients then open a new one.

  The old workers go only once all of the new ones serve. If one of them cannot start, for example because `working_directory` does not exist or because there are too many processes, or if it does not serve within ten seconds, the old workers and the old configuration stay, and the error log says so. The original goes on with the new workers that it has, and with reuseport some clients then wait for an answer that never comes. A worker that is stuck does not hold up another reload or the end of the server: it is killed after five seconds.

  A client that has just come to an address that the new configuration lacks loses its connection. So does one at the socket of a worker that goes, where there are fewer workers than before and listen has reuseport.

- **`USR1`**\
  Open the log files again, for example after they were renamed. The new files belong to the user of the workers. Only their owner can write to them, and everyone can read them (mode 644). In the foreground (daemon off), the umask of whoever started the server can take more away: with 077, they have mode 600.

- **`WINCH`**\
  Have the workers finish, but stay. HUP starts new ones. In the foreground it has no effect, because a terminal sends it when its window changes.

A worker that ends for any other reason is started again. If that cannot be, the others serve its clients, and the socket that it had to itself with reuseport is closed. The same goes for a worker that cannot start with the server. When no worker is left, all addresses are closed, so clients are refused and do not wait. HUP then opens them again.

With `master_process` off, the one process takes TERM, INT, QUIT, HUP, and USR1 itself. HUP closes the connections that wait for another request, and the others after their answer.

## Exit status

0 when the server started, the configuration is good, or the signal was sent; 1 for any error.

## Files

`/etc/nginx/nginx.conf`, `/var/log/nginx/access.log`, `/run/nginx.pid`, `/usr/share/nginx/html`, `/var/lib/nginx/body`, `/var/lib/nginx/proxy`, `/var/lib/nginx/fastcgi`, `/var/lib/nginx/uwsgi`, `/var/lib/nginx/scgi`

Wonderland brings no nginx.conf, no html directory, and no mime.types, `fastcgi_params`, fastcgi.conf, `uwsgi_params`, or `scgi_params`, which many configurations include. An include of a file that is not there stops the start. The first example needs none of them, and [teapot.conf(5)](teapot.conf.5.md) has the lines for PHP and for Python.

The last five are directories for bodies that are too large for memory, and the server makes those that a `proxy_pass`, a `fastcgi_pass`, a `uwsgi_pass`, a `scgi_pass`, or `dav_methods` with PUT needs. Wonderland does not bring `/var/lib/nginx`, in which they are. Without it, such a configuration does not start: make it, or name other directories with `client_body_temp_path`, `proxy_temp_path`, `fastcgi_temp_path`, `uwsgi_temp_path`, and `scgi_temp_path`.

## Limits

teapot serves files and fixed answers over HTTP/3, HTTP/2, HTTP/1.1, and older versions, plain or with TLS 1.3 and 1.2 (HTTPS). It gives requests to other servers over HTTP/1.1 and 1.0, plain or with TLS, to gRPC servers over HTTP/2, and to applications such as those in PHP and Python over FastCGI, uwsgi, and SCGI. Mail and other streams are missing. [teapot.conf(5)](teapot.conf.5.md) lists every directive that is there. The others stop the start with a message that names the file and the line, and so do parameters and values that are missing.

The Server field, the pages for errors, and the list of processes name teapot, also where it was called nginx: teapot/0.1.0 (Wonderland), and "teapot: master process". A script that looks for "nginx: master process" there does not find it. The file with the process number is the better way, and has the name that it has with nginx. `$nginx_version` is the version of teapot. None of them says 1.26.3, the version of nginx whose behavior it follows.

The server cannot be replaced by a new program while it runs: it only logs USR2. The log names the process that sent a signal only where the system tells it.

Workers have names of their own in the list of processes on Linux and Breenix only. They never write a core file on Linux, because they gave up the rights of root, so `worker_rlimit_core` matters only to a server that another user started. Where a server has a private key, neither the master nor a worker writes one on any system, and `worker_rlimit_core` is ignored with a warning. On Linux and Breenix, no other process of the same user can look into them either, except for a moment when the master or a worker of a server that root did not start begins: it opens its memory while it looks for the place of its name in the list of processes. A process that looks in then can read the keys, and go on reading. A server that root started never has that moment.

Only Linux and Breenix have what sendfile, `tcp_nopush`, and the parameters deferred and fastopen of listen need. Elsewhere, files go through the memory of the worker, `tcp_nopush` has no effect, and the two parameters are refused. Breenix takes fastopen, but never uses TCP Fast Open, as Linux does where it is turned off.

A file for the process number that cannot be opened stops the start. The original starts all the same, and exits with status 1.

## Related

[teapot.conf(5)](teapot.conf.5.md), [waxseal(1)](waxseal.md), [curl(1)](curl.md), [logrotate(8)](logrotate.md), [start-stop-daemon(8)](start-stop-daemon.md)

[Manual page](../../userland/man/pages/man8/teapot.8) · [All commands](README.md)
