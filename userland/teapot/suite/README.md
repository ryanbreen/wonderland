# teapot cases

teapot is our nginx. The reference is nginx 1.26.3 of Debian 13 (`tools/bcapture/linux.Dockerfile`), and its
documentation is at [nginx.org](https://nginx.org/en/docs/). These cases cover the command
line and the check of a configuration: what `-t` accepts, and each kind of mistake with the
file and the line that the message names. Most mistakes here are one directive in one
`server` block, in a file named after the case. `dump` reads a directory of parts, and
prints them all with `-T`.

`-t` opens the port of the configuration, 18099, for TCP or UDP, on loopback or on every address, and
closes it again. The macOS profile of breplay allows that port for both. In `proxy`, no body can go to a
file, because only Debian's package brings the folder for them, `/var/lib/nginx`.

The configurations of `streams`, `mail`, and the cases that begin with `stream-` or `mail-` load the
two modules that Debian has in packages of their own. The configurations with pictures and style
sheets, which begin with `picture` or `style` and have a fixture of their own, load two more.
teapot has all four built in, and needs no file for them.

The messages are the reference's own, on standard error and in its form:
`nginx: [emerg] TEXT in FILE:LINE`, where a command of the GNU project would say
`nginx: TEXT`. Whoever knows the one server reads the other's log. In front is the name that the
server was called by, so the goldens have `{prog}` there.

Three cases are written by hand. `unsupported-word` and `unsupported-value` hold what the
reference does and this server refuses, and `version` names this program beside the version
whose behavior it follows.

## Requests

The battery `userland/batteries/web-server` starts the server and sends it requests with
curl and nc. It calls the server nginx, as a script does, and the runner makes a link of that name to teapot. What
teapot says of itself, in the `Server` field and below a page for an error, is compared after
`userland/crates/bu-case/src/renamed.rs` has put the original's name there. The requests are for files, ranges, conditions, rewrites, redirects, error pages, listings, access
rules, passwords, and logs, with a reload in between, and a second start on the same Unix
socket. The same site also answers over TLS, two names with a certificate each, and the reload brings
a renewed one. Over TLS, curl asks for HTTP/2 by itself, and a few steps begin with it without
TLS. One step asks once more than `limit_req` lets it. The server `front.test` of the same site gives
requests to another one behind a Unix socket: with and without a path, with changed fields, redirects,
and cookies, with a second server where the first is not there, and with errors that it answers itself. It reaches the
same servers over TLS on one connection, on two with one session, and with a certificate that has another
name, an unknown issuer, or an end in the past. A question to a server decides about some of its requests, others go out twice, and a cache answers
for a server, also in place of one that is gone. One request goes to an application behind FastCGI, one to an application behind uwsgi, and one to an application behind SCGI, whose answers nc has ready. Two requests go to memcached, whose part nc has too: it has a value in gzip for one, and none for the other. Two calls of gRPC go to a server that is there and to one that is not. What the files of the cache hold is not compared, since their format is this program's own, but their names are. The server `shown.test` shows the client that a field names,
its network by `geo`, whether its Referer is welcome, an answer with other texts, and the counts of
`stub_status`. The server `more.test` has links that end, an answer that is unpacked for a client without gzip,
shares of clients, a page by chance, and a picture of one point, and a socket takes clients that a header of the PROXY protocol names. The server `parts.test` lets a client
write, copy, move, and delete files, gets an answer of another server that becomes a file, sends a body that is in a file, carries out the commands in pages, which put a file and an answer of another server into them and ask for themselves, puts texts around a file, gets one in slices of which a cache keeps some, and gives a cookie to clients that have none. At the end, curl asks over HTTP/3 for a page, one that is not there, a part of a file, and an answer of another server on one connection, sends a body that is too long, and gets many files at once. The goldens of the battery come from the reference.

## Host tests

`cargo test -p teapot` covers what neither shows: the head of a request and its body when
they arrive in pieces, heads that are wrong or too long, the ranges that a file can give,
rules for IPv4 and IPv6 addresses, the lines of a password file, the pace of an answer
under `limit_rate`, the values of times and sizes, quotes of a client in the error log,
the places of sessions in the memory that workers share, the keys of tickets as they change,
a reload that has fewer sockets than before, one that fails, an upload that the server refuses
over TLS while the client still sends it, the counts of `limit_req` and `limit_conn`, also behind a
worker that is killed, an error page that has to wait, and answers over HTTP/2 to a client that is
slow to read. For proxying, they cover the heads of answers, addresses in `proxy_pass`, the choice of a server in a group,
a body that is in memory and in a file, a conversation after an upgrade, each state that it can be in, a body that stops when
the buffer is just full, and what a server gets of a body that comes late, is refused, or went to another one before, also from its file, a 101 for another protocol, an upload over HTTP/2 that
just fills the memory, a start without the folder for bodies, a name server that does not answer while other clients ask, one that cannot be asked, names with the end of a line in them, a part of a page that `sub_filter` leaves alone, failures of a server at the same time,
the counts of a group in the memory that workers share, servers by chance, networks and ranges of `geo`, texts to replace that arrive in parts, and that a connection or a session from before does not stand in
for the check of a certificate, which the reference lets it do. And they cover variables that need themselves, the records of an application behind `fastcgi_pass`, with a body that comes in chunks and an answer that is cut, the blocks of parameters for uwsgi and SCGI, the frames of an answer over HTTP/2, a call of gRPC in which both sides send at the same time to a server with little room, and a 304 from a cache for a client whose body was unpacked, or whose page `sub_filter` changes, and the log line of a body that is not in gzip. They cover files that clients write: names, links, and uploads that would leave the folder or lose another file, what other clients change while a copy is made, and a worker that dies in its turn. They cover the commands of a page that comes in pieces, and parts of a page whose servers answer only once all of them are asked. And they cover a file that changes between two of its slices, or a slice that is cut short, and a worker that stood still for longer than its clients may. They cover a stream that is whole in both directions, the name in the first message of TLS, also in pieces, the commands of IMAP, POP3, and SMTP, the answers of the server that says who may
come in, what a mail server hears of a client, and all of these damaged at random. They cover films that are cut, also with anything at all in their boxes. For caches, they cover an answer in its file, what a cache gives up first, one request for an answer at a time, how long an answer is good, and ranges that begin far behind. What a client of HTTP/2 can get wrong, and what it can repeat for ever, is in the
tests of `bu-http`.

`userland/teapot/tests/whole.rs` sends answers through `image_filter` and `xslt_stylesheet`, from files and from
another server, whole, cut, larger than allowed, with a length that is not true, and with a style sheet that takes too long,
and looks what a style sheet can read. The pictures and style sheets themselves have their tests, also with random damage, in
`bu-picture` and `bu-xslt`.

`userland/teapot/tests/http3.rs` has a relay between its clients and the server that loses datagrams, sends some twice, changes their order, and gives the clients another address in the middle. Requests in both directions go through it while the server reads its configuration again. The other two tests kill a worker, whose clients have to hear of it at once, and send streams and fields that make no sense. The protocol itself has its tests in `bu-quic` and `bu-http3`.

`userland/teapot/tests/waits.rs` has one worker and a client that gets its answers while a folder of 20,000 files goes, an upload waits behind that, and the file of an answer in a cache cannot be opened yet. Other clients ask for changes of files and leave before their turn, leave while the server renews an answer in its cache for them, and wait for a file that a thread reads while the worker has to rest.

`userland/teapot/tests/kept.rs` has servers behind teapot that send more than the answer on a kept connection, or close it as the next request comes, and looks who gets what, and which methods come twice.
