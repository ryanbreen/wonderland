#!/bin/sh
# battery: web-server. A site is served by nginx, and curl and nc ask it for pages, parts of
# files, passwords, and things that are wrong, while its settings change.
# Run by userland/battery (see userland/batteries/README.md), one line a step.
# locale: C.UTF-8
# mask: encoded .pid,.log,kept/ a process number, the times of messages, and a cache in a format of its own
# commands:
#   cat
#   cp
#   curl
#   cut
#   grep
#   gunzip
#   ln
#   mkdir
#   mv
#   nc
#   nginx
#   setsid
#   sleep
#   sort
#   tr
#   uniq
#   wc
# end
# The configuration, and the start.
nginx -t -p . -e error.log -c site.conf
nginx -T -q -p . -e error.log -c site.conf | wc -l
nginx -s stop -p . -e error.log -c site.conf
nginx -p . -e error.log -c site.conf
grep -c '^[0-9]*$' site.pid
nginx -t -q -p . -e error.log -c site.conf
# Pages.
curl -sS http://127.0.0.1:18099/
curl -sS -i http://127.0.0.1:18099/about | grep -v '^Date'
curl -sS -i http://127.0.0.1:18099/docs | grep -v '^Date'
curl -sS -L -w '%{num_redirects} %{url_effective}\n' http://127.0.0.1:18099/docs
curl -sS -i http://127.0.0.1:18099/old | grep -v '^Date'
curl -sS http://127.0.0.1:18099/old/guide.html
curl -sS -i http://127.0.0.1:18099/nowhere | grep -v '^Date'
curl -sS -i -X DELETE http://127.0.0.1:18099/about | grep -v '^Date'
curl -sS 'http://127.0.0.1:18099/say/anna?lang=fr'
curl -sS http://127.0.0.1:18099/say/anna
curl -sS http://127.0.0.1:18099/say/ANNA
# Names of servers.
curl -sS -H 'Host: a.two.test' http://127.0.0.1:18099/
curl -sS -H 'Host: a.two.test' -H 'X-Kind: plain' http://127.0.0.1:18099/
curl -sS -H 'Host: two.test' http://127.0.0.1:18099/about
curl -sS -H 'Host: a.two.test' http://127.0.0.1:18099/guide
# Steps of a server, and a location that only they lead to.
curl -sS http://127.0.0.1:18099/hidden
curl -sS -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/inside
# Files.
curl -sS http://127.0.0.1:18099/files/ | cut -d '"' -f 2-8
curl -sS -i http://127.0.0.1:18099/files/letters.txt | grep -v '^Date\|^Expires'
curl -sS -r 2-4 http://127.0.0.1:18099/files/letters.txt
curl -sS -r -3 -i http://127.0.0.1:18099/files/letters.txt | grep -v '^Date\|^Expires'
curl -sS -r 90- -o part.txt -w '%{http_code} %header{content-range}\n' http://127.0.0.1:18099/files/letters.txt
curl -sS -r 0-1,4-5 http://127.0.0.1:18099/files/letters.txt | grep -c '^Content-Range: bytes'
curl -sS -H 'Accept-Encoding: gzip' -D - -o packed.gz http://127.0.0.1:18099/files/letters.txt | grep -v '^Date\|^Expires'
curl -sS --compressed http://127.0.0.1:18099/files/letters.txt
curl -sS -z site/files/letters.txt -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/files/letters.txt
curl -sS --etag-save tag.txt -o letters.txt http://127.0.0.1:18099/files/letters.txt
curl -sS --etag-compare tag.txt -w '%{http_code}\n' http://127.0.0.1:18099/files/letters.txt
curl -sS -H 'If-Match: "other"' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/files/letters.txt
curl -sS -o none.txt -w '[%header{cache-control}]\n' http://127.0.0.1:18099/typed/style.css
curl -sS -o none.txt -w '[%header{cache-control}]\n' http://127.0.0.1:18099/typed/letters.txt
nc 127.0.0.1 18099 < other-tag.req | tr -d '\r' | grep '^HTTP\|^abc'
# Who may.
curl -sS -o none.txt -D - http://127.0.0.1:18099/private/ | grep '^HTTP\|^WWW'
curl -sS -u user:secret http://127.0.0.1:18099/private/
curl -sS -u user:wrong -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/private/
curl -sS -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/closed/
curl -sS http://127.0.0.1:18099/read/guide.html
curl -sS -d x -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/read/guide.html
cat refused.txt
curl -sS -d 0123456789 -w '%{http_code}\n' http://127.0.0.1:18099/small/
curl -sS -d 0123456789a -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/small/
curl -sS -o none.txt -o none.txt -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/few/guide.html http://127.0.0.1:18099/few/guide.html http://127.0.0.1:18099/few/guide.html
# HTTP/2.
curl -sS --http2-prior-knowledge -i http://127.0.0.1:18099/files/letters.txt | grep -v '^date\|^expires'
curl -sS --http2-prior-knowledge -I http://127.0.0.1:18099/nowhere | grep -v '^date'
curl -sS --http2-prior-knowledge -r 2-4 http://127.0.0.1:18099/files/letters.txt
curl -sS --http2-prior-knowledge -d 0123456789a -o none.txt -w '%{http_version} %{http_code}\n' http://127.0.0.1:18099/small/
curl -sS --http2-prior-knowledge -Z -o 'many#1.txt' 'http://127.0.0.1:18099/files/letters.txt#[1-12]'
# The same over TLS, where curl asks for HTTP/2, each name with its own certificate.
curl -sS --unix-socket tls.sock --cacert one.pem https://one.test/about
curl -sS --unix-socket tls.sock --cacert one.pem https://one.test/secure
curl -sS --unix-socket tls.sock --cacert one.pem --tls-max 1.2 https://one.test/secure
curl -sS --unix-socket tls.sock --cacert one.pem --http1.1 -i https://one.test/about | grep -v '^Date'
curl -sS --unix-socket tls.sock --cacert two.pem https://a.two.test/guide
curl -s --unix-socket tls.sock --cacert one.pem https://a.two.test/
curl -sS --unix-socket tls.sock --cacert two.pem https://b.two.test/
curl -s --unix-socket tls.sock --cacert two.pem https://c.two.test/
curl -sS --unix-socket tls.sock --cacert one.pem -o none.txt -w '%{http_code} %{redirect_url}\n' https://one.test/docs
curl -sS --unix-socket tls.sock --cacert one.pem https://one.test/files/letters.txt https://one.test/say/anna
curl -sS -i --unix-socket tls.sock http://one.test/about | grep -v '^Date'
# Another server behind this one.
curl -sS -H 'Host: front.test' -H 'Secret: x' 'http://127.0.0.1:18099/a%20b/c?d=e'
curl -sS -H 'Host: front.test' -d abc http://127.0.0.1:18099/app/x
curl -sS -H 'Host: front.test' -i http://127.0.0.1:18099/app | grep -v '^Date'
curl -sS -H 'Host: front.test' -i http://127.0.0.1:18099/app/moved | grep -v '^Date'
curl -sS -H 'Host: front.test' -i http://127.0.0.1:18099/app/cookie | grep -v '^Date'
curl -sS -H 'Host: front.test' -r 2-4 -i http://127.0.0.1:18099/app/files/letters.txt | grep -v '^Date'
curl -sS -H 'Host: front.test' http://127.0.0.1:18099/app/stored
curl -sS -H 'Host: front.test' -H 'Transfer-Encoding: chunked' -d abc -i http://127.0.0.1:18099/spare/x | grep -v '^Date'
curl -sS -H 'Host: front.test' -w '%{http_code}\n' http://127.0.0.1:18099/app/broken
curl -sS -H 'Host: front.test' -w '%{http_code}\n' http://127.0.0.1:18099/pages/broken
curl -sS -H 'Host: front.test' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/gone/
curl -sS -H 'Host: front.test' 'http://127.0.0.1:18099/by/anna?lang=fr'
curl -sS -H 'Host: front.test' --http2-prior-knowledge -d abc http://127.0.0.1:18099/app/x
# The client that another server names, its page before, a changed answer, and the counts.
curl -sS -H 'Host: shown.test' -H 'X-Forwarded-For: 192.0.2.9, 192.0.2.7, 10.1.1.1' http://127.0.0.1:18099/who
curl -sS -H 'Host: shown.test' -H 'X-Forwarded-For: 192.0.2.9' -e http://www.good.test/x http://127.0.0.1:18099/who
curl -sS -H 'Host: shown.test' -e http://bad.test/ http://127.0.0.1:18099/who
curl -sS -H 'Host: shown.test' -i http://127.0.0.1:18099/a=Get | grep -v '^Date'
curl -sS -H 'Host: shown.test' http://127.0.0.1:18099/status | grep -o 'Reading: 0 Writing: 1'
# Links that end, an answer that is unpacked for the client, a share of the clients, a page by
# chance, a picture of one point, and a client that a header ahead of its request names.
curl -sS -H 'Host: more.test' 'http://127.0.0.1:18099/links/a?sum=doxrcBB8S9u0q4ehXLSPYw&until=32503680000'
curl -sS -H 'Host: more.test' 'http://127.0.0.1:18099/links/b?sum=doxrcBB8S9u0q4ehXLSPYw&until=32503680000'
curl -sS -H 'Host: more.test' 'http://127.0.0.1:18099/links/a?sum=R1L0eLdcyBYvldOi9_4J-Q&until=1000000000'
curl -sS -H 'Host: more.test' -i http://127.0.0.1:18099/files/letters.txt | grep -v '^Date'
curl -sS -H 'Host: more.test' -H 'Accept-Encoding: gzip' -r 0-1 -o none.txt -w '%{http_code} %header{content-encoding} %header{vary}\n' http://127.0.0.1:18099/files/letters.txt
curl -sS -H 'Host: more.test' http://127.0.0.1:18099/share
curl -sS -H 'Host: more.test' http://127.0.0.1:18099/any/
curl -sS -H 'Host: more.test' -o point.gif -w '%{content_type} %header{last-modified}\n' http://127.0.0.1:18099/point.gif
curl -sS -H 'Host: more.test' -o film.mp4 -w '%{http_code} %{size_download} %{content_type}\n' 'http://127.0.0.1:18099/film.mp4?start=1&end=1.5'
curl -sS -H 'Host: more.test' -r 9-16 'http://127.0.0.1:18099/films/letters.txt?start=3'
curl -sS -H 'Host: more.test' -A 'Mozilla/5.0 (X11; rv:4.9) Gecko' http://127.0.0.1:18099/browser http://127.0.0.1:18099/browser?again
nc -U ahead.sock < ahead.req | grep -v '^Date'
nc -U ahead.sock < old-version.req
# An application behind FastCGI: its answer is made already, and what it got is in a file.
setsid -f nc -l -U app.sock < answer.fcgi > asked.log 2> none.txt | sleep 0.5
curl -sS -H 'Host: front.test' -d abc -i 'http://127.0.0.1:18099/app.php/a/b?c=d' | grep -v '^Date'
sleep 0.3
tr -c '[:print:]' '\n' < asked.log | grep -o 'SCRIPT_FILENAME/.*\|PATH_INFO/.*\|QUERY_STRING.*\|CONTENT_LENGTH.*\|abc'
# The same behind uwsgi, and behind SCGI.
setsid -f nc -l -U wsgi.sock < answer.cgi > asked.log 2> none.txt | sleep 0.5
curl -sS -H 'Host: front.test' -b a=1 -b b=2 -d abc -i 'http://127.0.0.1:18099/wsgi/a%20b?c=d' | grep -v '^Date'
sleep 0.3
cat -v asked.log
setsid -f nc -l -U scgi.sock < answer.cgi > asked.log 2> none.txt | sleep 0.5
curl -sS -H 'Host: front.test' -b a=1 -d abc -i 'http://127.0.0.1:18099/scgi/a%20b?c=d' | grep -v '^Date'
sleep 0.3
cat -v asked.log
# Values of memcached: one that is packed, and none.
setsid -f nc -l -U memory.sock < value.mem > asked.log 2> none.txt | sleep 0.5
curl -sS -H 'Host: front.test' -i http://127.0.0.1:18099/memory/a%20b | grep -v '^Date'
cat asked.log
setsid -f nc -l -U memory.sock < no-value.mem > asked.log 2> none.txt | sleep 0.5
curl -sS -H 'Host: front.test' -i http://127.0.0.1:18099/memory/c | grep -v '^Date'
# Calls of gRPC, which have their status behind the answer.
curl -sS --http2-prior-knowledge -H 'Host: front.test' -H 'Content-Type: application/grpc' -H 'TE: trailers' -H 'Grpc-Timeout: 5S' -d abc -D - http://127.0.0.1:18099/calls/x | grep -v '^date'
curl -sS --http2-prior-knowledge -H 'Host: front.test' -H 'Content-Type: application/grpc' -H 'TE: trailers' -d abc -i http://127.0.0.1:18099/calls/lost | grep -v '^date'
# A location that another server decides about, a copy of a request, and answers from a cache,
# also in place of a server that is gone.
curl -sS -H 'Host: front.test' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/doors/x
curl -sS -H 'Host: front.test' -H 'X-Key: old' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/doors/x
curl -sS -H 'Host: front.test' -H 'X-Key: anna' -d abc -i http://127.0.0.1:18099/doors/x | grep -v '^Date'
curl -sS -H 'Host: front.test' -d abc http://127.0.0.1:18099/twice/x
curl -sS -H 'Host: front.test' -H 'X-Key: 1' -i http://127.0.0.1:18099/cached/x | grep -v '^Date'
curl -sS -H 'Host: front.test' -H 'X-Key: 2' -r 4-8 -i http://127.0.0.1:18099/cached/x | grep -v '^Date'
curl -sS -H 'Host: front.test' -H 'X-Key: 3' -i 'http://127.0.0.1:18099/cached/x?new=1' | grep -v '^Date'
curl -sS -H 'Host: front.test' -H 'X-Key: 4' -d abc -i http://127.0.0.1:18099/cached/x | grep -v '^Date'
curl -sS -H 'Host: front.test' -H 'X-Key: 5' http://127.0.0.1:18099/cached/x
curl -sS -H 'Host: front.test' -o none.txt http://127.0.0.1:18099/soon | sleep 2
curl -sS -H 'Host: front.test' -i http://127.0.0.1:18099/late | grep -v '^Date'
cat copies.log
nginx -t -p . -e error.log -c caches.conf
# The same over TLS: on one connection, on two with one session, and with a certificate that is
# not right, which counts only where the server is checked.
curl -sS -H 'Host: front.test' http://127.0.0.1:18099/open/x
curl -sS -H 'Host: front.test' http://127.0.0.1:18099/kept/x http://127.0.0.1:18099/kept/y
curl -sS -H 'Host: front.test' http://127.0.0.1:18099/again/x http://127.0.0.1:18099/again/y
curl -sS -H 'Host: front.test' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/other-name/
curl -sS -H 'Host: front.test' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/unknown/
curl -sS -H 'Host: front.test' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/expired/
# Files that a client writes, copies, moves, and deletes.
curl -sS -H 'Host: parts.test' -T site/about.html -i http://127.0.0.1:18099/drop/new/a.txt | grep -v '^Date'
curl -sS -H 'Host: parts.test' -T site/docs/guide.html -w '%{http_code}\n' http://127.0.0.1:18099/drop/new/a.txt
curl -sS -H 'Host: parts.test' -X MKCOL -w '%{http_code}\n' http://127.0.0.1:18099/drop/made/
curl -sS -H 'Host: parts.test' -X COPY -H 'Destination: /drop/made/b.txt' -w '%{http_code}\n' http://127.0.0.1:18099/drop/new/a.txt
curl -sS -H 'Host: parts.test' -X MOVE -H 'Destination: http://parts.test/drop/new/c.txt' -w '%{http_code}\n' http://127.0.0.1:18099/drop/new/a.txt
curl -sS -H 'Host: parts.test' -X COPY -H 'Destination: /drop/made/b.txt' -H 'Overwrite: F' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/drop/new/c.txt
curl -sS -H 'Host: parts.test' http://127.0.0.1:18099/drop/made/b.txt
curl -sS -H 'Host: parts.test' -X DELETE -w '%{http_code}\n' http://127.0.0.1:18099/drop/new/
curl -sS -H 'Host: parts.test' -X DELETE -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/framed/letters.txt
# An answer that becomes a file, and a body that is in one.
curl -sS -H 'Host: parts.test' -i http://127.0.0.1:18099/copies/files/letters.txt | grep -v '^Date'
curl -sS -H 'Host: parts.test' -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/copies/files/none.txt
curl -sS -H 'Host: parts.test' -d abc http://127.0.0.1:18099/filed/x
# Pages with commands in them.
curl -sS -H 'Host: parts.test' -i 'http://127.0.0.1:18099/pages/page.html?name=<b>&n=5' | grep -v '^Date'
curl -sS -H 'Host: parts.test' http://127.0.0.1:18099/pages/page.html
curl -sS -H 'Host: parts.test' http://127.0.0.1:18099/pages/self.html
# Texts around a file, a file in slices of which a cache keeps some, and clients that come again.
curl -sS -H 'Host: parts.test' -i http://127.0.0.1:18099/framed/letters.txt | grep -v '^Date'
curl -sS -H 'Host: parts.test' -r 12-14 -i http://127.0.0.1:18099/slices/letters.txt | grep -v '^Date'
curl -sS -H 'Host: parts.test' -r 8-22 -i http://127.0.0.1:18099/slices/letters.txt | grep -v '^Date'
curl -sS -H 'Host: parts.test' -i http://127.0.0.1:18099/slices/letters.txt | grep -v '^Date'
curl -sS -H 'Host: parts.test' -i http://127.0.0.1:18099/new | grep -o '^\[.*\|^Set-Cookie: who=AQIDB\|==; .*'
curl -sS -H 'Host: parts.test' -b who=AQIDBAUGBwgJCgsMDQ4PEA== -i http://127.0.0.1:18099/known | grep -v '^Date'
curl -sS -H 'Host: parts.test' -b who=AQIDBAUGBwgJCgsMDQ4PEA== http://127.0.0.1:18099/seen
# Requests that curl does not make.
nc 127.0.0.1 18099 < old-version.req | grep -v '^Date'
nc 127.0.0.1 18099 < no-host.req | grep -v '^Date'
nc 127.0.0.1 18099 < climbs.req | grep -v '^Date'
nc 127.0.0.1 18099 < bad-escape.req | grep -v '^Date'
nc 127.0.0.1 18099 < nonsense.req | grep -v '^Date'
nc 127.0.0.1 18099 < blank.req | grep -v '^Date'
nc 127.0.0.1 18099 < two.req | grep -v '^Date\|^Expires'
nc 127.0.0.1 18099 < two-lengths.req | grep -v '^Date'
nc 127.0.0.1 18099 < two-hosts.req | grep -v '^Date'
# Other settings while it runs: wrong ones change nothing.
cp wrong.conf servers.conf
nginx -t -p . -e error.log -c site.conf
nginx -s reload -p . -e error.log -c site.conf
cp changed.conf servers.conf
cp renewed.pem one.pem
cp renewed.key one.key
nginx -s reload -p . -e error.log -c site.conf | sleep 0.5
curl -sS --unix-socket tls.sock --cacert renewed.pem https://one.test/about
curl -sS -o none.txt -w '%{http_code} %{redirect_url}\n' http://127.0.0.1:18099/old
# The logs.
cat requests.txt
mv requests.txt before.txt
nginx -s reopen -p . -e error.log -c site.conf | sleep 0.5
curl -sS -e http://a.test/ http://127.0.0.1:18099/about
cat requests.txt
cut -d ' ' -f 6 before.txt | sort | uniq -c
grep -o 'client sent invalid .*, client' error.log | sort | uniq -c
grep -o 'upstream SSL .*, client' error.log | sort | uniq -c
# The end.
nginx -s quit -p . -e error.log -c site.conf | sleep 0.5
curl -sS http://127.0.0.1:18099/
cat site.pid
nginx -s quit -p . -e error.log -c site.conf
# The name of a socket goes with the server, so it can start again.
nginx -p . -e error.log -c site.conf
curl -sS --unix-socket web.sock http://one.test/about
nginx -s stop -p . -e error.log -c site.conf | sleep 0.5
cat web.sock
# The smaller directives: files that stay open, a file through threads, letters of another charset,
# links that are refused, and a log in gzip.
mkdir linked
ln -s ../site/index.html linked/index.html
nginx -t -p . -e error.log -c small.conf
nginx -p . -e error.log -c small.conf
curl -sS http://127.0.0.1:18099/about.html
mv site/docs/guide.html site/about.html
curl -sS http://127.0.0.1:18099/about.html
curl -sS -r 3-20 -i http://127.0.0.1:18099/read/letters.txt | grep -v '^Date'
curl -sS -i http://127.0.0.1:18099/letters/abc.txt | grep -v '^Date'
curl -sS -o none.txt -w '%{http_code}\n' http://127.0.0.1:18099/linked/index.html
curl -sS http://127.0.0.1:18099/own/index.html
# Clients with a certificate, with that of a stranger, and without one.
curl -sSk --unix-socket door.sock https://door.test/
curl -sSk --unix-socket door.sock --cert anna.pem --key anna.key https://door.test/
curl -sSk --unix-socket door.sock --cert anna.pem --key anna.key --tls-max 1.2 https://door.test/app
curl -sSk --unix-socket door.sock --cert two.pem --key two.key -w '%{http_code}\n' https://door.test/
curl -sSk --unix-socket door.sock --cert anna.pem --key anna.key https://shut.test/
curl -sSk --unix-socket door.sock -w '%{http_code}\n' https://shut.test/
# HTTP/3: an error, a part of a file, and an answer of another server over one connection, a body that is too long, and many files at once.
curl -sSk --http3-only --resolve fast.test:18099:127.0.0.1 -i -r 3-20 https://fast.test:18099/ https://fast.test:18099/nowhere https://fast.test:18099/files/letters.txt https://fast.test:18099/app | grep -v '^date'
curl -sSk --http3-only --resolve fast.test:18099:127.0.0.1 -d 0123456789a -o none.txt -w '%{http_version} %{http_code}\n' https://fast.test:18099/app
curl -sSk --http3-only --resolve fast.test:18099:127.0.0.1 -Z -o 'quick#1.txt' 'https://fast.test:18099/files/letters.txt#[1-12]'
nginx -s quit -p . -e error.log -c small.conf | sleep 0.5
gunzip -c < packed.log
# Streams: connections that go on whole, by the name in their TLS, also to a second server, and TLS toward a server.
nginx -t -p . -e error.log -c streams.conf
nginx -p . -e error.log -c streams.conf
curl -sSk --resolve one.test:18099:127.0.0.1 https://one.test:18099/
curl -sS --cacert two.pem --resolve a.two.test:18099:127.0.0.1 https://a.two.test:18099/
nc 127.0.0.1 18099 < old-version.req | grep -v '^Date'
nc -U words.sock
curl -sSk --unix-socket told.sock https://a.two.test/
curl -sSk --unix-socket open.sock https://a.two.test/
cat streams.txt
# Mail: clients that the server which decides does not let in, the first one behind STARTTLS.
curl -sSkv --ssl-reqd --unix-socket imap.sock -u ben:secret imap://mail.test/ 2>&1 | grep '^[<>]'
curl -sSv --unix-socket pop3.sock -u ben:secret pop3://mail.test/ 2>&1 | grep '^[<>]'
curl -sSv --unix-socket smtp.sock --mail-from ben@client.test --mail-rcpt anna@mail.test -T letters.txt smtp://mail.test/client.test 2>&1 | grep '^[<>]'
nginx -s quit -p . -e error.log -c streams.conf | sleep 0.5
