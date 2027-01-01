<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/curl.1. Do not edit it by hand. -->

# curl

Transfer data to or from a URL.

Compared with **curl 8.14.1**, the version in Debian 13, in 1,076 of its [1,077 test cases](../../userland/curl/suite).

> [!NOTE]
> See [Limits](#limits-1) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Configuration](#configuration) · [Requests](#requests) · [Authentication](#authentication) · [Kerberos](#kerberos) · [TLS](#tls) · [FTP](#ftp) · [SFTP and SCP](#sftp-and-scp) · [Mail](#mail) · [Mailboxes](#mailboxes) · [WebSocket](#websocket) · [Dictionaries, gopher, and telnet](#dictionaries-gopher-and-telnet) · [Directories](#directories) · [MQTT](#mqtt) · [RTSP](#rtsp) · [RTMP](#rtmp) · [SMB](#smb) · [Hosts](#hosts) · [Files of this computer](#files-of-this-computer) · [Output](#output) · [Connections](#connections) · [Exit status](#exit-status) · [Limits](#limits-1) · [References](#references) · [Related](#related)

## Examples

Show what a URL has.

```sh
curl https://example.com/
```

Save a file under the name that it has in the URL.

```sh
curl -O https://example.com/report.pdf
```

Save it under another name, and follow redirects to the place where it is now.

```sh
curl -L -o report.pdf https://example.com/latest
```

Send the fields of a form with POST.

```sh
curl -d name=Ann -d city=Paris https://example.com/form
```

Send JSON.

```sh
curl --json '{"name": "Ann"}' https://example.com/people
```

In a script, show no progress, and fail when the server reports an error.

```sh
curl -fsS -o report.pdf https://example.com/report.pdf ||
    echo 'no report' >&2
```

## Usage

```
curl [OPTIONS] URL ...
```

Fetch each URL. With no output option, the body goes to standard output. The schemes are http, https, ftp, ftps, sftp, scp, tftp, smtp, smtps, imap, imaps, pop3, pop3s, ws, wss, dict, gopher, gophers, ldap, ldaps, telnet, mqtt, rtsp, rtmp, rtmps, smb, smbs, file, ipfs, and ipns. A URL without one uses HTTP, or DICT, FTP, IMAP, LDAP, POP3, or SMTP when the first name of its host is dict, ftp, imap, ldap, pop3, or smtp.

A pattern in a URL stands for several URLs. {one,two} stands for each of its words, \[1-9] and \[a-z] for each number and letter, \[001-100] for numbers with leading zeros, and \[1-9:2] for every second one. Put a backslash before a brace or a bracket that means itself, or use `-g`. In a file name after `-o`, #1 is what the first pattern stands for now, #2 the second, and so on.

HTTPS uses HTTP/2 when the server offers it, and HTTP/1.1 otherwise. HTTP uses HTTP/1.1. HTTP/3 takes `--http3`, `--http3-only`, or a server that `--alt-svc` knows. A connection serves the next URL or redirect too if it leads to the same server or proxy. If the server closes such a connection before it answers, the request goes out once more on a new one.

## Configuration

- **`-K`**, **`--config FILE`**\
  Read options from FILE, or from standard input for a dash, as if they stood here. Each line holds one long option without its dashes and the value, with a space, an equals sign, or a colon between them, or an option as on the command line. Put a value with spaces in double quotes, where \\", \\\\, \\t, \\n, \\r, and \\v have their usual meanings. A number sign starts a comment line. Any number of spaces, equals signs, and colons can stand after the name, which starts its line. A value without quotes ends at a space, and a warning says so when more than a comment follows.

  Reading ends at the first mistake. In FILE it ends the command with status 26, and in the file below, what comes before it counts and the transfers go ahead. The message gives the number of the line, where the original leaves out comments and empty lines when it counts. A value for a switch is a mistake. The switch counts all the same, except with the value false, no, off, or 0, where the original turns it on too. A second URL with `--etag-save` or `--etag-compare` is one as well, and does not count, where the original lets each URL of the file below replace the tag of the last. A `next` before the first URL of a file does nothing. A line that ends in a carriage return is as good as any other, where the original takes that character for a part of it.

  Without this option, read the first of these files that exists before the command line, and also when there is none: `.curlrc` in `$CURL_HOME`, curlrc in `$XDG_CONFIG_HOME`, `.curlrc` in `$HOME`, and `.config/curlrc` in `$HOME`, or in `$CURL_HOME` if it is set. The last one counts only without `$XDG_CONFIG_HOME`.

- **`-q`**, **`--disable`**\
  As the first argument, do not read that file.

- **`-:`**, **`--next`**\
  Start again with no options for the URLs that follow. Those that apply to the whole run stay: `-s`, `-S`, `-v`, `-Z`, `-#`, and the ones about traces, messages, the progress meter, and the rate.

- **`--url URL`**\
  Fetch this URL. With `@FILE`, also without the option, fetch each URL that a line of FILE holds.

- **`--variable NAME=TEXT`**, **`--variable NAME@FILE`**, **`--variable %NAME`**, **`--expand-OPTION VALUE`**\
  Set a variable to TEXT, to the content of FILE, or to a variable of the environment, after which =TEXT or `@FILE` can give a value for one that is unset. NAME\[A-B] keeps only those bytes. In the value of any long option whose name follows `--expand-`, {{NAME}} stands for the value. Functions can follow the name, each after a colon: trim, json, url, b64, and 64dec. A backslash before the braces keeps them.

- **`-h`**, **`--help [OPTION|CATEGORY]`**\
  Show a summary, or what this page says about an option such as `-X`. A category, such as http or tls, lists its options with a few words about each, all lists every option, and category lists the categories.

- **`-M`**, **`--manual`**\
  Show this page.

- **`-V`**, **`--version`**\
  Show the version, the protocols, and the features.

## Requests

- **`-4`**, **`--ipv4`**\
  Connect only to IPv4 addresses.

- **`-6`**, **`--ipv6`**\
  Connect only to IPv6 addresses. Without either option, try all addresses of a server, one of each kind in turn, and take the first that answers. In a URL, an IPv6 address stands in brackets.

- **`--local-port FIRST[-LAST]`**\
  Connect from this port, or from the first free one of a range.

- **`--happy-eyeballs-timeout-ms N`**\
  Try the next address when one has not answered for N milliseconds (default 200). One that fails gives way at once.

- **`--http1.1`**, **`--http2`**, **`--http2-prior-knowledge`**\
  Speak only HTTP/1.1, ask for HTTP/2 even without TLS, or speak HTTP/2 from the first byte. The last of these counts. A server that does not take HTTP/2 answers the second in HTTP/1.1.

- **`--http3`**, **`--http3-only`**\
  Speak HTTP/3 with a server at an https URL, over QUIC and UDP. The first starts a connection over TCP too when the one over QUIC is not there after a quarter of the time of `--happy-eyeballs-timeout-ms` or fails, and the first of the two that is ready carries the request, as HTTP/3, HTTP/2, or HTTP/1.1. The second tries nothing else, and ends with status 3 for an http URL or a proxy, where the first goes on without HTTP/3. These two and the options for the other versions replace each other, and the last one counts. QUIC has TLS 1.3 only, so `--tls-max` with an older version leaves no HTTP/3, and `--ciphers` does not count. With `--no-alpn`, both use HTTP/1.1 over TCP for an https URL, as in the original.

- **`-0`**, **`--http1.0`**, **`--http0.9`**\
  Speak HTTP/1.0, or take a reply that has no header at all.

- **`-I`**, **`--head`**\
  Request just the headers with HEAD.

- **`-X`**, **`--request METHOD`**\
  Change the method word. This also applies on redirects.

- **`--request-target TARGET`**\
  Send this instead of the path and the query, as in \* with OPTIONS. A whole URL also names the server over HTTP/2, and the signature of `--aws-sigv4` covers the target that goes out, not the one in the URL.

- **`--path-as-is`**\
  Send /./ and /../ in the path as they are, instead of resolving them first.

- **`--url-query DATA`**\
  Add DATA to the query, in the forms that `--data-urlencode` takes. After a plus sign, add it as it is.

- **`-H`**, **`--header FIELD`**\
  Add a header or replace a default. Use a name followed by a colon to omit that field. End the name with a semicolon to send an empty value. A FIELD with no name does nothing. An argument starting with @ reads lines from a file. Each line of FIELD is a header of its own. A name with a blank or another character that no name of a field has ends the command with status 43, where the original sends it. A Cookie field takes the place of the text of `-b`, but the cookies of a file go out too. A body whose length is not known goes out in chunks, unless there is a Transfer-Encoding field here: one with chunked in it always gives chunks, and any other never does.

- **`-d`**, **`--data DATA`**, **`--data-ascii DATA`**\
  Send form data with POST. Join repeated parts with an ampersand. An initial @ reads a file, discarding carriage returns, line feeds, and zero bytes. Use @- for standard input.

- **`--data-binary DATA`**, **`--data-raw DATA`**\
  Keep file bytes intact, or treat an initial @ as ordinary text.

- **`--data-urlencode DATA`**\
  Escape the value in `name=value` or the entire argument for a bare value. A space becomes a plus sign. Use name@file to read the value from a file. When the file is empty, name= is sent, where the original curl leaves the name out.

- **`-F`**, **`--form NAME=CONTENT`**, **`--form-string NAME=VALUE`**\
  Send a multipart form with POST. CONTENT is the value itself, `@FILE` to attach a file, or \<FILE to take the value from one. Separate several attached files with commas, and use a dash for standard input. The first dash gets all of that, and a later one, even after `--next`, gets nothing, as in the original curl. Put content with a comma or a semicolon in double quotes. Any of these can follow: `;type=MEDIA/TYPE`, `;filename=NAME`, ;`headers="FIELD: VALUE"`, and `;encoder=NAME` for binary, 8bit, 7bit, base64, or quoted-printable. The fields between =( and =) form one part of their own, whose type is multipart/mixed unless ;type= says otherwise. The second option sends its value as it is, so use it for text that you did not write. When a Content-Type field of `-H` names another type than multipart/form-data, the parts are attachments and not fields of a form.

- **`--form-escape`**\
  Escape quotation marks in the names of a form with backslashes, not as %22.

- **`--json DATA`**\
  Send binary data with JSON request and response media types.

- **`-G`**, **`--get`**\
  Append the data to the query instead of sending a body.

- **`-T`**, **`--upload-file FILE`**\
  Send FILE, or standard input for a dash, with PUT, STOR, SFTP, scp, SMB, RTMP, or a TFTP write. A URL that ends in a slash gets the name of the file. The name can be a pattern, as in {one,two}. A dot sends standard input too. The length of a file goes ahead of it, and one that gets shorter on the way ends the transfer with status 26.

  Standard input, a pipe, and a device have no length, and go out as they are read: in chunks over HTTP/1.1, in frames over HTTP/2 and HTTP/3, in blocks over TFTP, and as they are to an FTP, an SFTP, or a mail server. The reply shows while the upload is still on its way. For standard input, this is so with a dash and with a dot, and `-s` hides the progress meter with either, where the original shows it with a dot. When you know the length, give it with `-H Content-Length:` and leave the chunks out with `-H Transfer-Encoding:`. With the first of these alone, the request has both chunks and a length, as in the original, and servers can disagree about its end. HTTP/1.0, HTTP/1.1 with only the second, a server that wants a Digest over the body (auth-int), and MQTT get nothing before the command has read all of the input. For HTTP/1.0 the original ends with status 25, for that field it sends an empty body, and its Digest is always that of an empty body. An IMAP server has to know the length of a mail, so the input ends with status 25 there, and an upload over SMB with status 55.

  A read error ends the transfer with status 26, and no server hears that the upload is complete, except over FTP and SFTP, which have no way to say so: there, the server keeps what came before the error. A directory is refused before anything goes out. The original takes an error for the end, and sends a directory as an empty file. `-m` counts for the wait for input too. Input from a file that is also the target of a file:// URL, or the output, is read before the file is emptied. The original loses it.

  A server can reply over HTTP/1.1 before it has all of the upload. The rest goes out while the reply shows. If the server goes away before that, the status is 55, unless the reply said that the connection ends with it.

  After a redirect or a request for a login, a server needs the body again. A file on standard input starts over, without a password that the command read from it before. What came through a pipe is gone, and the transfer ends with status 65. A second try with `--retry` needs it too, unless nothing came yet. A TFTP server is not told a size that nobody knows, where the original names a size of 0. After a redirect with status 303, which asks for a page, no server can tell where `-C -` goes on, and the status is 33.

- **`--crlf`**\
  End each line of an upload with a carriage return and a line feed. This counts for the data of `-d` and `-F` too, and it means nothing to telnet. Over HTTP/1.1, such a body goes out in chunks.

- **`--expect100-timeout SECONDS`**\
  Wait this long (default 1) for the server to agree to a body before sending it. A body of more than a megabyte asks first, and so does one with an "Expect: 100-continue" field.

- **`-A`**, **`--user-agent STRING`**, **`-e`**, **`--referer URL`**, **`-r`**, **`--range RANGE`**\
  Set the user agent, referring URL, or byte range. The usual user agent is curl/VERSION (Wonderland) with the version of this program, so a server that looks for curl/ at the start finds it. After ;auto, the referring URL follows the redirects. Over FTP and SFTP, a range that ends beyond the file gives what there is, and one that starts beyond it ends with status 36. When an SFTP server does not tell the size of the file, `A-B` and `A-` give what there is from A on, and `-N` ends with status 33. So does `-N` when the server tells the size of a path alone, and the open file ends elsewhere. The original gives the whole file then, whatever the range. A listing over FTP has no start to choose, as in the original: `A-B` gives as many bytes as that range holds, `-N` gives N, and `A-` gives everything, each time from the first byte on. A listing over SFTP and a transfer with scp take no range at all.

- **`-b`**, **`--cookie DATA|FILE`**\
  Send the cookies in DATA, as in `"a=1; b=2"`. Without an equals sign the argument names a cookie file to start from, which can be missing. It has lines as those that `-c` writes, or the header of a reply, such as `-D` writes. A Set-Cookie field in it counts only with a Domain, while the original sends one without it to every address of numbers. The option also makes later requests send the cookies that replies set. The operations around `--next` share these, but one without this option or `-c` sends and keeps none.

- **`-c`**, **`--cookie-jar FILE`**\
  Keep the cookies that replies set, and write them to FILE after each transfer. A dash selects standard output. A cookie returns only to the host or domain and the path it is for (one for /a/ also to /a), and a Secure one only over HTTPS or to this machine. No site can set a cookie for a domain that others share, such as co.uk or github.io. The command has the public suffix list of publicsuffix.org, as it was on March 28, 2025, which is the one in Debian 13. When `/usr/share/publicsuffix/public_suffix_list.dat` is newer, that file counts instead. Its line VERSION says when it was made, or else the time of the file. Unlike with the original, the cookie of a shared domain itself goes back to that host alone, also when a cookie file has it. Like the files of `--hsts` and `--alt-svc`, FILE stays as it is when nothing asked a web server. The head of each names curl (Wonderland), and the original reads all of them. Each of the three is a new file that takes the place of the old one in one step, with its owner, group, and permissions. Where the user may not do that, or the directory takes no new file, the old one gets the text. The original makes the file one of the user, and leaves it empty in such a directory. A symbolic link gives way to a new file of the user, as in the original, which also empties the file that the link leads to. That one stays as it is here, and so does the link where the directory takes no new file, with a warning.

- **`-j`**, **`--junk-session-cookies`**\
  Leave out the cookies in the file of `-b` that last only for a session.

- **`--etag-save FILE`**, **`--etag-compare FILE`**\
  Save the entity tag of the reply, or ask only for what has another tag than the one in FILE. A file that is missing or empty asks for everything. These take a single URL. The tag goes to the file once the transfer has succeeded, and that of an HTTP error does not.

- **`--compressed`**\
  Ask for a body in deflate, gzip, br (brotli), or zstd, and decompress it. A server can apply up to four codings, one over another, and their names can stand in several fields. Anything else ends with status 61. A zstd frame or a brotli stream can ask for a window of 128 or 16 MiB, and that is the most memory it takes, twice over for brotli.

- **`--tr-encoding`**\
  Ask for a transfer coding, and undo it. Without this option, a reply that has one other than chunked ends with status 61.

- **`--raw`**\
  Write the body as it arrives, with its chunks and its compression.

- **`--ignore-content-length`**\
  Read until the server closes the connection, whatever length it names. A reply that never has a body, as with status 204 or 304, ends at once. Over FTP, do not ask for the size of the file.

- **`--max-filesize SIZE`**\
  End with status 63 before or while fetching anything larger, over any protocol. No more than SIZE bytes of the body reach the output, counted after decompression. The suffixes k, m, and g stand for powers of 1024.

- **`-z`**, **`--time-cond DATE|FILE`**\
  Fetch only what changed after the date, or after the file did. With a dash in front, fetch only what did not. With an equals sign in front, ask the server with a Last-Modified field. A plus sign means nothing. Dates are as in "20260101", "1 Jan 2026 12:00:00", or `"Thu, 1 Jan 2026 12:00 -0500"`. A time zone is a number of hours and minutes, a letter of the military ones, or a name such as EST. Without one, a date is in GMT. Otherwise write nothing, and leave the output file alone, but `-i` and `-I` still write the header, except for a file:// URL. With `-i`, a file that holds something stays as it is, where the original puts the header in its place. A server that ignores the date is held to it by the Last-Modified field of its reply, and `%{http_code}` is then 304. Without such a field, or with `-r` or `-C`, what the server sends is what you get. The page of an error, and a redirect, always count as they are, where the original takes one with an old date for a 304. A server that refuses with 412, for a date with a dash in front, gives 412, and the file stays, where the original writes the page of the error over it.

- **`-g`**, **`--globoff`**\
  Send braces and brackets in the URL as they are.

- **`-L`**, **`--location`**, **`--max-redirs N`**\
  Follow redirects, up to a limit of N (default 50, and `-1` for none). Any status from 300 to 399 with a Location field is one. A 301, 302, or 303 drops the POST body. An upload goes again, except after a 303. Requests that a login needs count as redirects here. A redirect can lead to an FTP server too, but to other protocols only if `--proto-redir` names them. Outside HTTP, the server gets the login of its own URL, never that of `-u`, the token of `--oauth2-bearer`, or the certificate of `--cert`.

- **`--post301`**, **`--post302`**, **`--post303`**\
  Send the POST again after a redirect with this status.

- **`--proto LIST`**, **`--proto-redir LIST`**\
  Allow only some of the schemes above, at all or after a redirect. Without the options, a redirect can lead to http, https, ftp, and ftps. An unknown name counts for nothing. Commas separate the names. An equals sign in front allows only that one, a minus sign forbids it, and a plus sign or nothing adds it. The word all stands for every one.

- **`--proto-default SCHEME`**\
  Use this scheme for URLs without one.

- **`--disallow-username-in-url`**\
  Refuse a URL that holds a login, with status 67.

- **`--ipfs-gateway URL`**\
  Fetch ipfs:// and ipns:// through this gateway. Without it, use the variable `IPFS_GATEWAY` or the file gateway in `$IPFS_PATH` or in `.ipfs` of the home directory.

- **`--resolve HOST:PORT:ADDRESS`**\
  Choose a connection address without changing the origin. Commas separate several addresses, of which those of IPv6 are tried first. A \* stands for any host without an entry of its own, and `-` in front with no address takes an earlier entry for the same host or \* back.

- **`--alt-svc FILE`**\
  Follow the servers that say in an Alt-Svc header where else they give the same replies (RFC 7838), and keep those places in FILE for later runs. An empty name keeps them for this run only. The next https request for that server then goes to the first place that speaks HTTP/3, HTTP/2, or HTTP/1.1, as the options allow, with an Alt-Used header that names it. The place needs a certificate for the server that the URL names. If the connection there fails, so does the transfer, and a place for HTTP/3 fails with status 3 when a proxy is in use, as in the original. A new Alt-Svc header replaces all that the server said before. The original keeps what it said over another version of HTTP, even when the server takes it back. A match of `--connect-to` comes first, HTTP/1.0 uses no such place, and an open HTTP/2 connection to the server itself goes on.

- **`--doh-url URL`**\
  Ask the web server at this https URL for the addresses of names (RFC 8484), and not the system. The address of that server itself comes from the system, or from `--resolve`. The name localhost, and any name that ends in `.localhost`, always stands for this machine, and no server is asked. An empty URL turns this off. `--cacert`, `--capath`, `--crlfile`, `--interface`, `--resolve`, and the variables for proxies count for that server too, and `-k` does not. If the server gives no address, the transfer ends with status 6, and `-v` says why.

- **`--doh-insecure`**, **`--doh-cert-status`**\
  Skip the check of that server's certificate, which lets anyone in between send you to another machine, or ask the server to prove that the certificate still counts.

- **`--connect-to HOST1:PORT1:HOST2:PORT2`**\
  For requests to the first host and port, connect to the second instead. The URL, the certificate check, and the headers keep the first. An empty part matches anything, or changes nothing.

- **`-x`**, **`--proxy [SCHEME://][USER:PASSWORD@]HOST[:PORT]`**, **`--proxy1.0 HOST[:PORT]`**\
  Send requests through a proxy, on port 1080 unless the argument says otherwise, or 443 for an HTTPS proxy. SCHEME is http (the default), https for TLS to the proxy, socks4, socks4a, socks5, or socks5h. HTTPS goes through a CONNECT tunnel of an HTTP proxy, so the proxy sees only the name of the server. The second option asks for that tunnel with HTTP/1.0.

  An HTTP proxy reads an ftp:// URL too, and answers in HTTP: it gets the login of the URL and the method that an http:// URL would have, with no cookies, and none of its redirects count. With `-p` or a match of `--connect-to`, and for ftps, the commands and the data go through tunnels instead. So they do with a SOCKS proxy. With `-P`, the server still connects to this machine past any proxy. TFTP can use no proxy.

  Without this option, the variables `http_proxy`, `https_proxy`, `HTTPS_PROXY`, `ftp_proxy`, `FTP_PROXY`, and so on for the other protocols, and then `all_proxy` and `ALL_PROXY` name the proxy. An empty one does not count, and an empty argument turns them off.

- **`-p`**, **`--proxytunnel`**, **`--suppress-connect-headers`**\
  Use a tunnel for HTTP too, or leave the reply about a tunnel out of what `-i`, `-I`, and `-D` write.

- **`-U`**, **`--proxy-user USER:PASSWORD`**\
  Log in to the proxy. A login in the URL of the proxy counts before this one.

- **`--proxy-basic`**, **`--proxy-digest`**, **`--proxy-ntlm`**, **`--proxy-negotiate`**, **`--proxy-anyauth`**\
  Send that login with Basic at once (the default), wait for a Digest challenge, start with NTLM at once, show a ticket of Kerberos instead, or take the best of what the proxy offers, as for a server below. One of these counts, and `--proxy-anyauth`, `--proxy-negotiate`, `--proxy-ntlm`, and `--proxy-digest` come first, in this order. When a proxy asks for no login, the body of a request goes to it all the same. The original sends an empty one with `--proxy-digest`.

- **`--proxy-header FIELD`**\
  Add a header for the proxy alone, but not for one that reads an ftp:// URL. A Proxy-Authorization field from `-H` reaches only a proxy for HTTP, never the server at the end of a tunnel.

- **`--proxy-http2`**\
  Speak HTTP/2 with an HTTPS proxy that agrees to it. When the proxy then asks for HTTP/1.1 after all, the request goes there again that way. When it says so to the request for a tunnel, the transfer ends with status 56, as in the original curl.

- **`--proxy-cacert FILE`**, **`--proxy-capath DIR`**, **`--proxy-crlfile FILE`**, **`--proxy-insecure`**, **`--proxy-pinnedpubkey PIN`**, **`--proxy-ciphers LIST`**, **`--proxy-tls13-ciphers LIST`**\
  Do for the TLS to a proxy what the options without proxy- in their names do for the server. Of the other options about TLS, only `--capath` and `--crlfile` reach a proxy that has none of its own, and the variables that name authorities do not.

- **`--proxy-cert FILE`**, **`--proxy-key FILE`**, **`--proxy-cert-type TYPE`**, **`--proxy-key-type TYPE`**, **`--proxy-pass PASSWORD`**\
  Show this certificate to a proxy that asks for one, as the options without proxy- do for a server.

- **`--proxy-tlsuser NAME`**, **`--proxy-tlspassword PASSWORD`**, **`--proxy-tlsauthtype SRP`**\
  Log in to an HTTPS proxy during the handshake, as the options without proxy- do at a server.

- **`--haproxy-protocol`**, **`--haproxy-clientip ADDRESS`**\
  Start each connection with a PROXY line of version 1, which names this side, or ADDRESS, as the client. This counts for every protocol over TCP, and for the data connections of FTP too.

- **`--socks4`**, **`--socks4a`**, **`--socks5`**, **`--socks5-hostname [USER:PASSWORD@]HOST[:PORT]`**, **`--socks5-basic`**, **`--socks5-gssapi`**\
  Send requests through a SOCKS proxy, as `-x` does with a scheme. With the second and the fourth, the proxy looks up the name of the server, so that this machine asks no name server about it. `--socks5-basic` is the usual login with a name and a password, which a proxy that asks for one sees in clear text. With `--socks5-gssapi` instead, the proxy gets no password, but this curl cannot log in to a SOCKS proxy with GSSAPI. The original offers to, and then ends with status 97 at a proxy that agrees. A proxy that refuses the login or the connection ends the transfer with the same status.

- **`--preproxy [SCHEME://]HOST[:PORT]`**\
  Reach the proxy of `-x` through this SOCKS proxy.

- **`--unix-socket FILE`**, **`--abstract-unix-socket NAME`**\
  Connect to this Unix socket instead of any server or proxy. The URL still gives the request and the name in the certificate. Abstract names exist only on Linux.

- **`--noproxy LIST`**\
  Use no proxy for these hosts, the names below them, and addresses in ranges such as 127.0.0.0/8 and fd00::/8. A dot at the start or the end of a name makes no difference. Commas separate them, not blanks alone, and \* is every host. This replaces `no_proxy` and `NO_PROXY`.

- **`--connect-timeout SECONDS`**, **`-m`**, **`--max-time SECONDS`**\
  Limit the time for the lookup of the name, TCP, and TLS, or total transfer time, respectively. A fraction can follow the number, and what comes after that does not count, so 5m means five seconds. For FTP and mail, the setup lasts until the server knows the user. With FTP over TLS, the handshake on each data connection then has as much time once more. A TFTP server has that time to answer the request, which goes out again now and then. A handshake that waits for data to send ahead with `--tls-earlydata` has only the limit of `-m`.

- **`-Y`**, **`--speed-limit SPEED`**, **`-y`**, **`--speed-time SECONDS`**\
  Give up, with status 28, when fewer than SPEED bytes a second (default 1) arrive or leave for SECONDS (default 30). The header of a request does not count.

- **`--limit-rate SPEED`**\
  Keep the average at or below SPEED bytes a second. It counts from the start of the transfer, so data that follow an upload or a wait can come faster. The suffixes k, m, and g stand for powers of 1024. TFTP has no limit. With `--tls-earlydata`, the bytes of the first second go out at once.

- **`--rate N/UNIT`**\
  Start at most N transfers for each s, m, h, or d. A number can stand before the unit, as in 3/15s.

- **`-Z`**, **`--parallel`**, **`--parallel-max N`**, **`--parallel-immediate`**\
  Do the transfers at the same time, up to N of them (default 50, and 300 at the most). Those to the same place share one connection of HTTP/2 or HTTP/3, for up to 100 of them or as many as the server allows. The others wait until the first one knows whether its connection is such a one, and over HTTP/1.1 each has its own. What is more than the server allows at that time goes over another connection. With the last option, none of them waits, so each can open a connection. A transfer that fails leaves the others and the connection as they are, and the last one to end gives the status, which can hide a failure before it. When a server leaves, those that it did not look at move to another connection. The meter shows one line for all.

- **`--fail-early`**\
  Stop at the first transfer that fails, and return its status. With `-Z`, the others end at once, as failures with status 42. The original can return 42 for all of them, and can wait up to a second.

- **`--retry N`**\
  Try up to N more times after a timeout, a name that no address was found for, an FTP reply from 400 to 499, or an HTTP status of 408, 429, 500, 502, 503, 504, 522, or 524. The pause starts at one second and doubles, up to ten minutes. A Retry-After field in the reply can make it longer. Each try starts the output file over, or from where `-C` began. An upload from a pipe cannot go out again, so there is no other try once some of it went out, and the status is 65. The original sends an empty upload then, which can replace the file on the server with nothing.

  A POST, or another request that changes something, goes out only once if a server has accepted it with a status from 200 to 399. When the page after a redirect or the rest of the answer fails then, that failure is the end, and a warning says so. The original sends the request again from its start, and an order can be there twice.

- **`--retry-delay SECONDS`**, **`--retry-max-time SECONDS`**\
  Set a fixed pause, or try no more once this much time has gone by since the first try. What a Retry-After field asks for has to end before that.

- **`--retry-connrefused`**, **`--retry-all-errors`**\
  Also try again when the server refuses the connection, or after any error. Output that already reached standard output stays there.

## Authentication

- **`-u`**, **`--user NAME[:PASSWORD]`**\
  Use this login, prompting on the terminal if the password is omitted. Without a terminal, the password is the first line of standard input, and the lines after it are there for `-T`. The list of processes shows an asterisk for each letter of it, as it does for the other options with a password. So it does with `--expand-user`, where the original shows the value if a variable is in it. The value of `--variable` stays there to see. Until the command has read that option, others can see it. Your shell can keep it in its history, so a file for `-n` or `-K` is the better place.

- **`-n`**, **`--netrc`**, **`--netrc-file FILE`**, **`--netrc-optional`**\
  Select a machine or default login from `.netrc` in the home directory, or from FILE. The last option permits a missing file, and a login with a password in the URL counts before the file. A readable file without a match supplies no login. A user in the URL gets the password of the entry with that login, or else of an entry for the machine, or a default one, without a login. The original also sends that user with the password of another one. A redirect to another server looks that one up, and sends no login if it is not there.

- **`--basic`**, **`--digest`**, **`--ntlm`**, **`--negotiate`**, **`--anyauth`**\
  Send Basic immediately (the default), wait for Digest, start with NTLM or with Kerberos immediately, or take the best of what the server offers. Negotiate comes first, if there is a ticket, then Digest, then NTLM, and then Basic. Several of these options together also wait for the offer, and choose among themselves. Basic needs HTTPS for privacy. With `--digest` or `--ntlm` alone, the first request of an upload or a POST has an empty body, as the server only has to send its challenge. If it asks for no login, the body goes out after all. The login of `-u` or of the URL applies only to the original scheme, host, and port.

  NTLM is for old servers of Windows. The user can be *DOMAIN\\USER*. It takes two more requests on the same connection, and the first of them leaves out the body of a POST or PUT. When the server takes that one as it is, the request goes out again with its body. The connection then belongs to that user, so other logins get their own. After `--proxy-ntlm`, only transfers that let the proxy use NTLM share it, and mail never does.

  **Warning:** a server that needs no login takes that first request for the whole one, as it does with the original curl. A PUT then leaves an empty file until the second request brings the content. If the second one fails, the file stays empty, and with an If-Match field it does fail, as the first one changed the file. A POST without data arrives twice. Use `--anyauth` where a server may not ask for the login.

  Names and passwords can have letters beyond ASCII. NTLM needs HTTP/1.1, and this curl leaves HTTP/2 for it. It protects a password poorly: whoever records the exchange can try passwords against it.

  With `--negotiate`, the server gets a ticket of Kerberos for the user who signed in with kinit(1), and no password. The usual `-u` with nothing but a colon does no harm, and neither does a name in it, which does not count. The first request has the token already, and when there is no ticket for the server, it goes out without one, and `-v` says why. See `KERBEROS` below.

- **`--service-name NAME`**, **`--proxy-service-name NAME`**\
  Ask for a ticket for this service at the host, or at the proxy, instead of HTTP.

- **`--delegation LEVEL`**\
  Give the server a ticket with which it can act as the user elsewhere: `none` (the default), `policy` for a server that the realm marks as fit for that, or `always`. The ticket that kinit(1) got has to be a forwardable one. A server that has it can do whatever the user can, so trust it. A proxy gets one too.

- **`--aws-sigv4 MAKER[:MAKER2[:REGION[:SERVICE]]]`**\
  Sign the request in place of a login, with version 4 of Amazon's signatures. `-u` gives the access key and the secret key. An empty value stands for aws:amz, and MAKER2, which names the fields, is MAKER unless it is given. A host such as `SERVICE.REGION.example.com` gives the parts that are missing.

  The signature covers the method, the path, the query, the host, the fields of `-H`, and the body of `-d`. What `-T` or `-F` sends stays out of it. The request tells the service s3 so, and other services refuse it. An X-Amz-Date field of your own sets the time, and an X-Amz-Content-Sha256 field the digest of the body. For a temporary key, give the X-Amz-Security-Token field. The path, the query, and the host are those of the URL, whatever `--request-target` says, so a service refuses a request with another target, as it does with the original curl. `--path-as-is` does not go with a signature. Credentials apply only to the original scheme, host, and port. So do the cookies of `-b` and a Host, Authorization, or Cookie field of `-H`, except that a redirect from HTTP to HTTPS on the same host takes the cookies of `-b` and the Host along. The original also sends those two to the same host at another port. A redirect to another host gets a login only from `.netrc`, for that host. One whose URL has a login ends the transfer with status 3, where the original sends that login.

- **`--oauth2-bearer TOKEN`**\
  Send this token with Bearer instead of a login, to the original origin only. With an option for a way to log in, such as `--anyauth` or `--basic`, the first request has no token. It goes out when the server asks for Bearer, and otherwise the login of `-u` serves for the other ways.

- **`--location-trusted`**\
  Follow redirects, and send the login of `-u`, the token, and the cookies given on the command line to every server they lead to. Use it only when you trust them all. A login in the URL or from `.netrc`, and the certificate of `-E`, stay with the first server.

## Kerberos

A ticket comes from the cache that `KRB5CCNAME` names, from `default_ccache_name` in the configuration, or from `/tmp/krb5cc_UID`. It is one of these:

- FILE:PATH, or a path alone, for a file.
- DIR:PATH for a folder of files, or DIR::FILE for one of them.
- KCM: for what the daemon of SSSD or Heimdal keeps for the user, or KCM:NAME for one cache. The daemon listens at the socket that `kcm_socket` in \[libdefaults] names.
- KEYRING:persistent:UID, KEYRING:user:NAME, KEYRING:session:NAME, or KEYRING:NAME for keyrings(7) of the kernel, each with `:CACHE` behind it for one cache alone. Only a system with keyrings has these, such as Linux.

Of several caches, the one whose user is in the realm of the server counts, and otherwise the one that kswitch(1) chose. A cache of another type, such as API, ends the transfer with status 94, and so does KEYRING where the system has no keyrings. curl only reads the cache. The tickets that it asks for serve one run, where the original stores them. The search for a ticket keeps to `-m`, and for mail and a directory to `--connect-timeout` too, also where the original waits longer for a name server or a KDC that does not answer.

The configuration is `/etc/krb5.conf`, or what `KRB5_CONFIG` names. These settings count: in \[libdefaults], `default_ccache_name`, `default_tgs_enctypes`, `permitted_enctypes`, `dns_canonicalize_hostname`, `dns_lookup_kdc`, `dns_uri_lookup`, `kcm_socket`, `qualify_shortname`, rdns, and `udp_preference_limit`; in \[realms], kdc; and `[domain_realm]`. The files can include others. A `module` line ends the transfer with status 94. A realm without a kdc is looked up in the DNS, in the records URI and SRV. The realm of a server is the one that `[domain_realm]` gives, and otherwise the user's own realm says where to go on, through as many other realms as it takes. The section \[capaths] does not count, and a server that speaks Kerberos only over HTTPS cannot be reached.

The ticket is for the host of the URL, or for the name that DNS has for it when `dns_canonicalize_hostname` and rdns say so, as they do unless the file sets them. With `--insecure` for a server, `--proxy-insecure` for a proxy, or a `--delegation` other than none for both, no answer from DNS changes the name, whatever the file says. There the ticket is the only proof of the server, or the server gets one that it can use as the user. A name without a dot still gets the domain of `qualify_shortname`, or else a search domain of `/etc/resolv.conf`.

Only the four kinds of encryption with AES work: aes128 and aes256, with SHA-1 and with SHA-2. A ticket with RC4, DES, or Camellia is refused.

Over HTTPS, the token holds for this one connection, as it names the certificate of the server. When the server sends a proof of its own that is wrong, the transfer ends with status 94, where the original takes the reply.

## TLS

HTTPS uses TLS 1.3 or 1.2, whichever is the newest that the server takes. The certificate of the server must name the host of the URL and lead to an authority that this machine trusts. These are the authorities in `/etc/ssl/certs/ca-certificates.crt`, and those in the files of `/etc/ssl/certs` that `--capath` would take. Without the first file, Linux trusts no one and curl ends with status 77, and other systems trust every authority in the directory. On macOS the system decides, with its own authorities and those that its owner added, and the certificate must pass the checks here as well. The limits in [wget(1)](wget.md) apply, except that AES-CCM needs one of the lists below, that signatures with SHA-224 count, that key encipherment or key agreement is always enough as the use of a key, and that a certificate whose subjectAltName has no DNS name or address can name the host in the last common name of its subject. The system on macOS takes no such name, so there it needs `--cacert` or `--capath`.

Without the options below, the variable `CURL_CA_BUNDLE` can name a file of authorities to trust instead. If it is unset or empty, `SSL_CERT_FILE` can name a file and `SSL_CERT_DIR` a directory. They count as the two options below. A file without a certificate ends the transfer with status 77.

The variable SSLKEYLOGFILE can name a file that gets the secrets of each TLS and QUIC connection, in the lines of RFC 9850, for a program that shows what someone recorded on the network. The lines go to the end of the file. Whoever reads it can read those connections, so a new one is for its owner alone, where the original leaves that to umask(1). Nothing tells that it cannot be written.

- **`--cacert FILE`**, **`--capath DIR`**\
  Trust the certificates in FILE, or in the files of DIR whose names are a hash of eight digits, a period, and a number, as c\_rehash(1ssl) names them. DIR can be several directories with colons between them. As with the original curl in Debian, FILE stands in for `/etc/ssl/certs/ca-certificates.crt` alone and DIR for `/etc/ssl/certs` alone, so the other one of the two still counts. To trust no other authorities, give both options. On macOS only what they name counts. The certificate of a server can be in FILE too, and then needs no authority.

- **`--dump-ca-embed`**\
  Print nothing, as this curl has no authorities built in.

- **`-E`**, **`--cert FILE`**, **`--key FILE`**\
  Show the certificate in the first file to a server that asks for one, with the intermediate ones that follow it there, and prove it with the private key in the second. One file can hold both. Keys can be RSA of 2048 to 8192 bits, for PSS alone too, or EC on P-256, P-384, P-521, or a brainpool curve of 256, 384, or 512 bits, or Ed25519 or Ed448. A password for the key can follow the name of the certificate and a colon. Put a backslash before a colon of the name itself. Only the scheme, host, and port of the URL see the certificate, and no server that a redirect leads to does.

- **`--pass PASSWORD`**\
  The password for the private key, unless a later `--cert` has one. Without either, ask for it on the terminal, or on standard error and read it from standard input when there is none. Transfers at the same time ask one after another. A key in PEM can be locked in the way of PKCS #8, with PBKDF2 or scrypt, or in the older way, with fields that start with DEK-Info. The cipher is AES or Triple DES in CBC mode. A key in DER can have no password.

- **`--cert-type TYPE`**, **`--key-type TYPE`**\
  PEM (the default) or DER. A certificate can also be in a file of type P12, which is PKCS #12, with its key and perhaps a password, and then `--key` does not count. Its other certificates go along, each issuer after the certificate that it signed. As with the original curl in Debian, files locked with RC2 or RC4 do not open. The types ENG and PROV, and names that start with pkcs11:, end with status 58, as there are no engines, providers, or tokens.

- **`--pinnedpubkey PIN`**\
  Go on only if the public key of the server is this one, and end with status 90 otherwise, even with `-k`. PIN is a file with the key in PEM or DER, or sha256// and the Base64 form of the SHA-256 digest of the key in DER. Separate several digests with semicolons.

- **`--ciphers LIST`**, **`--tls13-ciphers LIST`**\
  Offer only these suites for TLS 1.2, or for TLS 1.3. The names are those of OpenSSL, as in ECDHE-RSA-AES128-GCM-SHA256 and `TLS_AES_128_GCM_SHA256`, or of the RFCs. Colons, commas, semicolons, or spaces separate them. An unknown name beside a known one changes nothing, and a list that leaves no suite ends with status 59.

  In the list for TLS 1.2, a word can stand for several suites: ALL, HIGH, and FIPS; the exchanges ECDHE, DHE, kRSA, and SRP; the keys ECDSA, aRSA, and aSRP, which is SRP without a certificate; the ciphers AES, AESGCM, AESCCM, AESCCM8, AES128, AES256, CHACHA20, CAMELLIA, CAMELLIA128, and CAMELLIA256; the hashes SHA, SHA256, and SHA384 of the suites without an AEAD; and the versions TLSv1.2, TLSv1, and SSLv3 that first had them. A plus joins words that all have to fit. An exclamation mark in front keeps the suites out, a minus takes them out for now, and a plus moves them to the end. DEFAULT can come first, for what curl offers without the option, and then no word adds more. `@STRENGTH` puts the longest keys first, and `@SECLEVEL=1` allows RSA keys and Diffie-Hellman fields from 1024 bits on, which are weak, where 2048 is the least otherwise. `@SECLEVEL=0` also allows suites with a short tag, and TLS 1.0 and 1.1 if you ask for them with `--tlsv1.0`. The levels 3 to 5 are not there.

  The suites with AES-CCM, such as AES128-CCM and `TLS_AES_128_CCM_SHA256`, go out only when a list has them, as with the original. Two kinds are weak, or little examined, and go out only when a word names just them. Those with Camellia need CAMELLIA or their own name, so that ALL and HIGH leave them out, where the original takes them in. Those with a short tag need AESCCM8, AESCCM, or their own name, such as `TLS_AES_128_CCM_8_SHA256`, and `@SECLEVEL=0` in the list for TLS 1.2. `ALL:@SECLEVEL=0` leaves them out too, where that of the original has them. Their tag has 8 bytes, which makes a forged record likelier to pass. There are none with ARIA or PSK.

- **`--curves LIST`**, **`--sigalgs LIST`**\
  Offer only these groups for the exchange of keys, or only these signature algorithms, the preferred ones first. Colons separate them, and no name depends on case. An unknown name ends with status 59, unless it follows a question mark.

  The groups are X25519, X448, P-256, P-384, P-521, ffdhe2048, ffdhe3072, ffdhe4096, ffdhe6144, ffdhe8192, brainpoolP256r1tls13, brainpoolP384r1tls13, brainpoolP512r1tls13, MLKEM512, MLKEM768, MLKEM1024, X25519MLKEM768, SecP256r1MLKEM768, and SecP384r1MLKEM1024. TLS 1.2 has the first five, and without any of them only the suites that need no curve can work there. DEFAULT stands for what curl offers without the option, which is X25519MLKEM768, X25519, P-256, X448, P-384, P-521, ffdhe2048, and ffdhe3072. The first message has a key for the first group, or for each one that follows an asterisk. A minus takes a group away again.

  The signature algorithms have the names of RFC 8446, as in `ecdsa_secp256r1_sha256`, ed25519, and `rsa_pss_rsae_sha256`, or those of a key and a hash, as in ECDSA+SHA256, RSA-PSS+SHA256, and RSA+SHA256. Those against quantum computers are mldsa44, mldsa65, and mldsa87, which TLS 1.3 alone has. None with SHA-1 is safe enough to offer, and there is no support for DSA.

- **`--tlsuser NAME`**, **`--tlspassword PASSWORD`**, **`--tlsauthtype SRP`**\
  Log in with this name and this password during the handshake (TLS-SRP, RFC 5054). The server sees the name in clear text, as does anyone on the way, but no one sees the password, and a server that does not know it cannot go on. SRP is the one type there is, and the other two options need no `--tlsauthtype`. Only TLS 1.2 has this login. A server that speaks TLS 1.3 never looks at it, so add `--tls-max 1.2` to insist on it. All suites for TLS 1.2 are then those with SRP, unless `--ciphers` names others. The login goes to the first server only, and not to one that it redirects to. The name and the password go in as the bytes that were typed, as with the original curl, and not in the one form that RFC 5054 asks for. So an accented letter has to be written as it was when the server learned the password.

  A server can have no certificate with this. The password is then the one thing that vouches for it, which only `-k` accepts, and `--pinnedpubkey` and `--cert-status` have nothing to look at. A server that picks a group of numbers outside of RFC 5054 ends the transfer. Suites with a DSA certificate have no support.

- **`--cert-status`**\
  Ask the server for proof from its authority that the certificate still counts (OCSP, as RFC 6066 has a server pass it on), and end with status 91 when there is none, when it is too old, or when it says otherwise. The server has to send the certificate of its authority too. With `-k` no proof is good enough. It does not reach a proxy.

- **`--crlfile FILE`**\
  Refuse the certificates that a list in FILE revokes. FILE holds lists in PEM, one from each authority between the server and the root, which must be there and be current. It takes the whole way there, even when `--cacert` names a certificate on it. If several authorities signed the one below them, the first certificate that fits decides, and those of `--cacert` come before those that the server sends. There is no second try with another when its list is too old, so put the one with current lists first. If two lists from one authority differ, a certificate that either revokes does not count. Lists of changes and lists for some reasons only have no support. A file without a list ends the transfer with status 82. On macOS, name the authorities with `--cacert` as well.

- **`--hsts FILE`**\
  Use HTTPS for the hosts that FILE lists, and add those whose replies ask for that (RFC 6797). The file has the format of the original curl.

- **`--tlsv1.2`**, **`--tlsv1.3`**\
  Require at least this version. Without an option it is TLS 1.2, and a server that has nothing newer than 1.1 ends the transfer with status 35.

- **`-1`**, **`--tlsv1`**, **`--tlsv1.0`**, **`--tlsv1.1`**\
  Allow this version too, and all newer ones, if `--ciphers` has `@SECLEVEL=0`. Without that they mean TLS 1.2, as with the original.

  TLS 1.0 and 1.1 are weak. Their signatures and their checks rest on MD5 and SHA-1, and RFC 8996 forbids them. Use them only for a server that no one can update, on a network that you trust.

- **`--tls-max VERSION`**\
  Allow nothing newer than 1.0, 1.1, 1.2, or 1.3. The first two need `@SECLEVEL=0` as well, and end the transfer with status 35 without it.

- **`--proxy-tlsv1`**\
  The same as `--tlsv1` for an HTTPS proxy, with `@SECLEVEL=0` in `--proxy-ciphers`.

- **`--no-alpn`**\
  Do not offer HTTP versions in TLS, which leaves HTTP/1.1.

- **`-k`**, **`--insecure`**\
  Skip peer certificate checks. This permits impersonation.

- **`--no-sessionid`**\
  Start every connection anew. Without this, a connection takes up the TLS session of an earlier one to the same server with the same options, which spares the certificates. Sessions end with the run of curl.

- **`--tls-earlydata`**\
  Send the start of a request along with the first message of TLS, which saves a round trip. This takes a session of TLS 1.3 from an earlier transfer with this option, a server that allows it, and an agreement on HTTP by ALPN, and it is not for HTTP/3 or for connections through a proxy. The request and its body go ahead, up to 16384 bytes over HTTP/2, 65536 over HTTP/1.1, or what the server allows. If the server refuses them, they go out again after the handshake.

  Someone on the way can send such a request to the server once more. So use this only where doing it twice does no harm.

  `%{tls_earlydata}` of `-w` is the number of bytes that the server took, or below 0 the number that it refused.

## FTP

Transfers from one server with the same login and the same options about both share a session, and each goes from the first directory of that session to its own. A command of `-Q` can change what the next transfer finds there. Another address for `--haproxy-clientip` starts a session of its own, where the original goes on in the one of the first address.

- **`-l`**, **`--list-only`**\
  List only the names in a directory.

- **`-a`**, **`--append`**\
  Add an upload to the end of the file on the server.

- **`-B`**, **`--use-ascii`**\
  Transfer text, with the line ends of this machine. This works for TFTP too. For the web and for mail, this is `--crlf`. At the end of an ftp:// URL, `;type=A` does the same for that one, `;type=D` gives the names as with `-l`, and ;type= with another letter transfers the file as it is. A question mark in such a URL ends the path, and what comes after it does nothing. Write %3F for one in a name.

- **`-Q`**, **`--quote COMMAND`**\
  Send COMMAND before the transfer. After a dash, send it afterward. After a plus sign, send it just before the file. A \* then lets the command fail.

- **`--ftp-method METHOD`**\
  Reach a file in a directory with a CWD for each part of the path (multicwd, the default), with one for the whole directory (singlecwd), or with none (nocwd).

- **`--ftp-create-dirs`**\
  Make the directories of an upload that the server does not have.

- **`-P`**, **`--ftp-port ADDRESS`**, **`--ftp-pasv`**\
  Let the server connect to ADDRESS of this machine for the data, or to the address of the control connection for a dash. ADDRESS can be an IP address, a name, or an interface. After it, `:N-M` gives a range of ports to choose from, and an IPv6 address needs brackets then. As in the original, one port alone counts for nothing. An address that this machine does not have goes to the server as it is, which helps behind a router. Status 6 is for a name that is unknown, and 2 for a range without a free port. The second option goes back to connecting to the server.

- **`--disable-epsv`**, **`--disable-eprt`**, **`--no-ftp-skip-pasv-ip`**, **`--ftp-skip-pasv-ip`**, **`--ftp-pret`**\
  Do not use EPSV, or EPRT. Connect to the address that the PASV reply names, which lets the server choose any machine, or else to the server itself, as usual. Send PRET before PASV. When the port in the reply to EPSV cannot be reached, PASV gets its turn.

- **`--ftp-account TEXT`**, **`--ftp-alternative-to-user COMMAND`**\
  Answer a request for an account, or send COMMAND when the server refuses the name of the user.

- **`--ssl`**, **`--ssl-reqd`**, **`--ftp-ssl-control`**, **`--ftp-ssl-ccc`**, **`--ftp-ssl-ccc-mode MODE`**\
  Ask the server of an ftp:// URL for TLS before the login. With the first, the transfer goes on without TLS when the server refuses, so anyone in between can read the password. The second ends with status 64 then. Both protect the data as well, and the third only the commands and the login. An ftps:// URL has TLS from the start, on port 990 unless it names one, for the commands and for the data. None of this counts for an ftp:// URL that an HTTP proxy reads, as in the original: the login goes to that proxy, and what follows is up to it.

  The connections for data take up the TLS session of the commands, as many servers demand, so `--no-sessionid` can keep a transfer from working.

  The last two go back to clear commands after the login, which helps a firewall that has to follow them. MODE tells who ends TLS first: the server (passive, the default) or this side (active). The original curl 8.14.1 fails after that. This one goes on in the clear, and keeps TLS for the data. Until the server ends TLS, it waits, for as long as `-m` lets it.

  `--ssl`, `--ssl-reqd`, and `--ftp-ssl-control` count for mail too.

- **`--krb LEVEL`**\
  Log in with GSSAPI alone. The command cannot do that, so it ends with status 8 before it sends a password. The original ends the same way with every server, as it gets a ticket and then does not send it.

## SFTP and SCP

Both go over SSH, at port 22 unless the URL names another. A path starts at the root of the server, and one that starts with /\~/ at the home of the user. `sftp://HOST/DIR/` lists a directory, in the words of the server, and `-l` gives the names alone. With sftp come `-r`, `-C`, `-a`, `-R`, `-T`, `--ftp-create-dirs`, and `--create-file-mode` with their usual meaning. `-I` tells by the status whether something is there.

scp copies a whole file one way or the other, and the server runs its own program of that name for it. As in the original, the options `-r`, `-a`, `-l`, `-z`, `-R`, and `-Q` mean nothing to it, nor does `-C` for a download. It has to know the size of an upload, so standard input and a pipe end with status 25. A path with a line end in it ends with status 3, because a server whose shell is csh would take what follows for another command, as it does with the original. sftp takes such a path.

### The key of the server

Before the login, the server has to prove that it has a key that the file `~/.ssh/known_hosts` lists for it. A key that is not there, or that is another one, ends the transfer with status 60, and nothing about the user goes out. Without that file, the status is 2. The file is only read, and [ssh(1)](ssh.md) can add a server to it.

A line there has the names of a host, separated by commas, the kind of the key, and the key in Base64. A name can be hashed, have a port as in \[host]:2222, or hold the patterns \* and ?, and one after an exclamation mark takes a host out again. A name without a port stands for each port but those that have a line of their own. A pattern for any port, such as \*, is no such line. The original takes the key of either line then. A line that starts with `@revoked` ends any transfer from a server with its key, also when another line lists that key, where the original goes on then. For a port that has a line of its own, one of these without a port does not count, as with [ssh(1)](ssh.md). Lines with `@cert-authority` do not count.

The keys can be Ed25519, ECDSA with P-256, P-384, or P-521, or RSA of 1024 to 8192 bits with SHA-256 or SHA-512.

- **`--hostpubsha256 SUM`**, **`--hostpubmd5 SUM`**\
  Go on only if the key of the server has this SHA-256 digest, in Base64, or this MD5 digest, in 32 hexadecimal digits, and end with status 60 otherwise, even with `-k`. The file of known hosts does not count then. With both, both have to fit. MD5 is broken, so prefer the first.

- **`-k`**, **`--insecure`**\
  Take any key. This lets someone in between read all that goes over the connection, the password included.

### The login

The name and the password come from `-u`, the URL, or `-n`. A key comes first, then the password, then a key of the agent whose socket `SSH_AUTH_SOCK` names, and then the answers to what the server asks, for which the password stands. When none of them works, the status is 67.

- **`--key FILE`**\
  The private key. Without this, it is the first that exists of `~/.ssh/id_rsa`, `~/.ssh/id_dsa`, `id_rsa`, and `id_dsa`, as in the original, so a key with another name needs the option. It can be of the same kinds, in the format of OpenSSH or in PEM.

- **`--pubkey FILE`**\
  The public key that belongs to it. The private one tells it too, so this only makes sure that the two belong together.

- **`--pass PASSWORD`**\
  The password of a private key. There is no question for one that is missing. A key that begins with "BEGIN OPENSSH PRIVATE KEY", as [ssh-keygen(1)](ssh-keygen.md) writes it, needs one more program for its password: bcrypt-pbkdf, from `https://github.com/ryanbreen/bcrypt-pbkdf`. The command looks for it in the folders of PATH, but not in one that is not named from / on, and it takes no program that someone other than you and root owns or can replace. When there is none, the message says so. The agent can hold such a key instead, and `"ssh-keygen -p -m PKCS8"` can turn a copy of it into PEM, which needs no other program.

- **`--compressed-ssh`**\
  Compress what goes both ways, if the server agrees. This helps on a slow line only.

### Commands

- **`-Q`**, **`--quote COMMAND`**\
  Do something on the server over SFTP before the transfer, or after it when COMMAND starts with a dash. After a star, which comes behind the dash, it can fail. Otherwise a failure ends with status 21. A name with spaces needs quotes, and between them a backslash keeps the next letter as it is. Commands are in lower case, except for pwd. A plus sign in front is for FTP, and such a command is left out, as in the original.

  - **`mkdir DIR`**, **`rmdir DIR`**, **`rm FILE`**, **`rename OLD NEW`**\
    Make or remove a directory, remove a file, or give it another name.

  - **`ln TARGET LINK`**, **`symlink TARGET LINK`**\
    Make a symbolic link. The original makes it too, but reports a failure.

  - **`chmod MODE FILE`**, **`chown UID FILE`**, **`chgrp GID FILE`**\
    Change the permissions, in octal, the owner, or the group, by number. The original leaves the group as it is.

  - **`atime DATE FILE`**, **`mtime DATE FILE`**\
    Set the time of the last access or change to a date as `-z` takes it.

  - **`statvfs PATH`**, **`pwd`**\
    Write the numbers about the file system of PATH, or the path of the URL, to the file of `-D`.

  A command that lacks a word ends with status 21, where the original never ends.

### Limits

Transfers with the same server and login share a session, and up to five wait for later transfers. With `--parallel`, those at the same time have one each.

The session uses the key exchanges mlkem768x25519-sha256, curve25519-sha256, and ecdh-sha2-nistp256, and for older servers diffie-hellman-group-exchange-sha256 in a group of 2048 to 8192 bits and diffie-hellman-group14-sha256, the ciphers chacha20-poly1305, AES in GCM, and AES in CTR, and HMAC with SHA-256 or SHA-512. It has no other Diffie-Hellman group, no SHA-1, no CBC, and no DSA, and a server that has nothing else ends the transfer with status 2. After a gigabyte each way, or when the server asks, both agree on new keys. Certificates for hosts and for users have no support: a server that has a key as well shows that one, and a certificate for `--pubkey` is refused with a message. From a server that wants both, the login works with the key first and then the password, not the other way around.

A connection that is lost in the middle gives status 79 over SFTP and 18 with scp. What arrived stays in the output.

## Mail

A URL of smtp or smtps names the server that takes a mail, and its path is the name that this machine gives itself there. Without a path that is the name of the host, or that of the file of `-T`, which the server then sees. The ports are 25 and 465, and smtps starts with TLS.

- **`--mail-from ADDRESS`**\
  The sender, which the server tells when it cannot deliver the mail.

- **`--mail-rcpt ADDRESS`**\
  Someone to send the mail to. Give the option once for each. The addresses can stand in angle brackets.

- **`--mail-rcpt-allowfails`**\
  Send the mail as long as the server takes one of the recipients.

- **`--mail-auth ADDRESS`**\
  Who wrote the mail, for a server that trusts the user of `-u`.

The mail is the file of `-T`, headers and all, or the parts of `-F` with the headers of `-H`. A server wants lines to end with CR LF, which `--crlf` takes care of. Without a mail, the command asks the server about each `--mail-rcpt` with VRFY, or for HELP when there is none. `-X` gives another command.

`--ssl-reqd` secures the connection of a smtp URL with STARTTLS before it sends anything else, and ends with status 64 when the server cannot. `--ssl` goes on without TLS then. `--ftp-ssl-control` is like `--ssl-reqd` here, but `--ssl` overrides it, before or after it. A server that says more than its go-ahead before TLS starts ends the transfer. A later mail with the same login can go over a connection that has TLS, even if it does not ask for TLS.

With a login, the command takes the first of EXTERNAL, GSSAPI, DIGEST-MD5, CRAM-MD5, NTLM, PLAIN, and LOGIN that the server offers, or OAUTHBEARER or XOAUTH2 with `--oauth2-bearer`. `--negotiate`, `--digest`, `--ntlm`, and `--basic` with one of them leave only GSSAPI, DIGEST-MD5, NTLM, or PLAIN and LOGIN. EXTERNAL needs a URL or an option that asks for it, and no password. PLAIN and LOGIN show the password to anyone on the way when there is no TLS.

GSSAPI shows a ticket of Kerberos (see `KERBEROS`), and counts only for `-u` with nothing in front of the colon, as the ticket says who the user is. The transfer ends with status 94 when there is no ticket for the server, whatever else that offers. A server whose first word after the ticket does not prove who it is gets no more than a cancel, and the transfer ends with status 67. The original goes on with the next mechanism that the server offers, without a user, so it can end up in another account. GSSAPI only signs the login: the mail itself is as open as it was, unless there is TLS.

- **`--login-options AUTH=NAME`**\
  Use only this mechanism, or any for `AUTH=*`. A URL can say so too, as in `smtp://user;AUTH=PLAIN@host`.

- **`--sasl-ir`**\
  Start the login in the first command instead of waiting for the server to ask.

- **`--service-name NAME`**\
  Ask for the login to this service in DIGEST-MD5 and GSSAPI (default smtp, imap, pop, or ldap).

- **`--sasl-authzid NAME`**\
  Act as another user, which PLAIN and GSSAPI can ask for.

## Mailboxes

IMAP and POP3 read the mail that a server keeps for a user, on the ports 143 and 110. The schemes imaps and pop3s start with TLS, on the ports 993 and 995. The options about TLS and logins that [Mail](#mail) names work here too. Without SASL, IMAP has a login of its own, which `AUTH=+LOGIN` asks for. POP3 has two: `AUTH=+APOP`, which hides the password, and `AUTH=+LOGIN`, with USER and PASS. An IMAP server that forbids its login before TLS gets no password.

- **`imap://HOST/MAILBOX;UID=N`**\
  Write one message. `MAILINDEX=N` counts from the first message of the mailbox instead, `SECTION=NAME` after it (`;SECTION=1.2` or `;SECTION=HEADER`) takes a part of the message, and `PARTIAL=START.LENGTH` a few bytes. `MAILBOX;UIDVALIDITY=N` fails with status 78 if the server has given out new numbers since.

- **`imap://HOST/MAILBOX?WORDS`**\
  Search, as in ?SUBJECT%20Hello or ?UNSEEN. The answer is a line of numbers.

- **`imap://HOST/MAILBOX`**\
  List what is below MAILBOX, or every mailbox without a name. A name with a special character needs percent signs. `-X` sends another command to that mailbox, or without one to the server, and writes the lines of the reply.

- **`-T FILE imap://HOST/MAILBOX`**\
  Add FILE to the mailbox as a message. The server has to know its length first, so this takes no standard input that is not a file. The parts of `-F` work too.

- **`--upload-flags LIST`**\
  Mark the new message. Commas separate answered, deleted, draft, flagged, and seen, and a minus sign takes one back. Without the option, the message is seen.

- **`pop3://HOST/N`**\
  Write the message with the number N, or list the numbers and sizes of all of them without N. With `-l`, ask only for the size of that message. With `-X`, send another command, such as UIDL or "TOP 1 0", with N behind it if there is one. `-I` writes no body.

`-Q` does nothing here. Quoted lines of a POP3 message come out as they were before the server quoted them.

## WebSocket

A URL of ws or wss asks a web server for a WebSocket, on the ports 80 and 443, and the text of each message goes to the output until the server ends the connection. The request has the login and the fields of any other over HTTP/1.1, but no cookies and no wish for compression. Redirects do not count, and neither does a request for a password: any reply but 101 ends with status 22. The command answers pings and sends no message. The text of a pong and of a close frame, which starts with a number of two bytes, is a part of the output, as in the original. `-i`, `-O`, and `-w` work as usual, except that `-i` shows no header. Use `-D` for it. `%{size_download}` counts the frames as they came, with their heads. A mistake in a frame ends with status 56.

## Dictionaries, gopher, and telnet

All that these servers send is the output, until they end the connection.

- **`dict://HOST/d:WORD:DATABASE`**\
  Look a word up in a database of a server on port 2628. The words define and lookup do the same as d. Without DATABASE, the first one that has the word answers.

- **`dict://HOST/m:WORD:DATABASE:STRATEGY`**\
  List the words that match, as in `dict://HOST/m:curl::prefix`. The words match and find do the same as m.

- **`dict://HOST/COMMAND`**\
  Send another command, with a colon for each space in it, as in /show:db.

- **`gopher://HOST/T/PATH`**\
  Get a document of a server on port 70. T is one character for the type of the document, such as 0 for text and 1 for a menu, and the server does not see it. A search has its words after %09 or a question mark. The scheme gophers is the same with TLS from the start. `-D` writes the line that goes out.

- **`telnet://HOST:PORT`**\
  Send standard input, or the file of `-T`, to a server, which is on port 23 without PORT, and write what it says. The end of the input does not end the connection. Only the server or `-m` does. A path means nothing.

- **`-t`**, **`--telnet-option NAME=VALUE`**\
  Tell a telnet server something if it asks for it: `TTYPE=NAME` is the type of a terminal, `XDISPLOC=NAME` an X display, `NEW_ENV=NAME,VALUE` a variable, and `WS=80x24` the size of a window. `BINARY=0` refuses the exchange of bytes with eight bits. The option can repeat. The name of `-u` is the variable USER, which can have no control character, and nothing sends the password. An unknown name ends with status 48, and a wrong value with status 49. A value with a character that is not ASCII does not count, as in the original.

No proxy can read these protocols, so an HTTP proxy makes a tunnel for them. `--limit-rate` and `--speed-limit` do nothing for telnet, as in the original.

## Directories

`ldap://HOST/BASE?ATTRIBUTES?SCOPE?FILTER` searches a directory on port 389 (RFC 4516). BASE names the entry where the search starts. ATTRIBUTES are the ones to show, with commas between them, or all of them. SCOPE is base for that entry alone, as without one, or one, sub, or children for the entries right below it, for it and all below it, or for all below it. FILTER says which entries count, as in `(&(cn=a*)(!(sn=Lee)))`, and can be one comparison without parentheses. An escape such as %20 stands for its character, and a comma or a question mark within a name needs one: %2C or %3F.

Each entry is a line with its name after "DN: ", a line for each value with a tab, the name of the attribute, and ": " in front, an empty line after the values of an attribute, and another one after the entry. A value that starts or ends with a blank, or that has bytes other than printable ASCII, is in Base64 after ":: ", and so is any value of an attribute whose name ends in ";binary".

`-u` gives the name of an entry and its password, as in `-u cn=ann,dc=example,dc=com`, which go out as they are. With `--login-options`, `--anyauth`, `--digest`, `--ntlm`, `--negotiate`, or `--oauth2-bearer`, the login uses SASL, as [Mail](#mail) says, and `-u` names a user. A URL with a login ends with status 3, as in the original. The scheme ldaps starts with TLS, on port 636, and `--ssl-reqd` and `--ssl` ask a server of ldap for TLS before the login. TLS that fails then ends with status 64, whatever the reason is.

A search that the server refuses ends with status 39, and one that found more than the server gives with status 0, after what it gave. `%{response_code}` is the result of the server, which is 0 after a search that went well, or 4 if there was more. `-I` logs in and writes nothing.

## MQTT

`mqtt://HOST/TOPIC` names a topic of a server of MQTT 3.1.1 on port 1883. An escape such as %20 in the topic stands for its character, and the topic starts after the first slash.

With `-d` or one of its relatives, the data go to the topic as one message, and the transfer ends. Nothing tells whether the server got it. Without them, the command subscribes to the topic, and each message is a part of the output until the server leaves or `-m` ends the wait. As in the original, the output has the length of the topic in two bytes, the topic, and then the message, with nothing between it and the next one. `-u` or the URL gives a login, which goes out as it is, but one of the URL with a control character ends with status 3.

`--max-filesize` is a limit for all messages together, where the original takes any number of messages below it. After a minute without a word, the command asks whether the server is still there. As in the original, `--limit-rate` and `--speed-limit` do nothing here, `-I` ends with status 8 at the first message, `-F` and `-T` send nothing, and `%{size_download}` is the size of the last message. Debian's curl has no mqtts, and this one has none either.

## RTSP

`rtsp://HOST/PATH` asks a server of RTSP (RFC 2326) on port 554 what it can do. As with the original command, the request is always `OPTIONS *`, whatever the path is, so no stream starts, and the reply is its header. `-i`, `-I`, and `-D` write it. A body goes by unseen, and the connection ends after it.

`-r`, `-H`, `-A`, `-e`, and the options for logins count, and `-r` goes out as you give it, so it needs its unit, as in `npt=0-`. `-X` only changes `%{method}`. The data of `-d` and its relatives do not go out, and neither do cookies. `-C` ends with status 33, as there is nothing to go on with, and the file of `-o` stays as it is, where the original adds the header of `-i` first. A reply to another request than this one ends with status 85, and so does a field CSeq of `-H`, which numbers the requests.

## RTMP

`rtmp://HOST/APPLICATION/STREAM` names a stream of video or sound on a server of RTMP on port 1935, which can be live or a stored file. rtmps is the same inside TLS, on port 443; the original names it too, but no server can talk to it. The last part of the path is the stream, with any text after a question mark, where many services want a key, and up to three parts in front of it are the application. As in the original, the name goes out without a `.flv` at its end, and `.mp4`, `.f4v`, and `.mp3` get the mp4: or mp3: in front that servers want. A slash after the question mark ends a part too, because an application can have such a text of its own, so write a slash in a key as %2F, as in `rtmp://HOST/live/camera?key=ab%2Fcd`.

A download writes an FLV file until the stream ends, so give `-m` or press `Ctrl-C` for a live one. The file is whole up to there. `-T` publishes an FLV file as a live stream, as fast as the server takes it. Its times stay as they are, so `--limit-rate` with the rate of the file keeps it at the speed of a player. Standard input and a pipe work too.

The status is 2 for an application or a stream that the server refuses, also when it does so after the last part of an upload, with its reason in the line before that, 18 for a connection that ends in the middle of a stream, 26 for an upload that is not an FLV file, and 55 for a server that goes away during an upload. The original reports success for four of these: a cut stream, a cut upload, an upload whose file ends within a tag, and one that the server refuses at its end.

`-I`, `-r`, `-d`, and `-u` do nothing here, as in the original, and a login in the URL does not go out. `-C` leaves out the first bytes, which is right for a stored stream only. The original appends the whole stream to the part that is there.

## SMB

`smb://HOST/SHARE/FILE` names a file in a share of a server of Windows or Samba on port 445, and FILE can have folders in front of its name. smbs is the same inside TLS, on the same port, which only a server behind a TLS proxy has. A space in a name is %20 in the URL. `-u`, the URL, or `-n` has to give a login, which can be `DOMAIN/USER` or *DOMAIN\\USER*, and without a domain, the host of the URL stands for it. `-u` : asks for what a guest can have.

A download writes the file, and `-R` gives it the time that it has on the server. `-T` makes a file or takes the place of one. It has to know the length ahead, so standard input and a pipe end with status 55. There are no listings, and nothing makes a folder or deletes a file.

The status is 3 for a URL without a share, 7 for a server that does not speak this dialect, 67 without a login or for a wrong one, 78 for a share or a file that is not there, 9 for a file that the user may not open, 56 for a folder, 25 for an upload that the server does not take, and 18 for a file that ends before the length that the server gave, where the original reports success. `-I` ends with status 8, as in the original.

As in the original, `-r` does nothing here, and the whole file comes. `-C` leaves out the first bytes of a download, while the original appends the whole file to the part that is there. For an upload, it does nothing, as in the original, and the whole file goes out. `--limit-rate` and `--speed-limit` count, and in the original they do not.

**Warning:** the dialect is NT LM 0.12 of SMB 1, the only one that the original has. It dates from 1996, and nothing in it is secret but the password. Whoever hears the login can find the password, and whoever is on the path can change the file. Servers of today refuse the dialect until someone allows it: Samba needs both "server min protocol = NT1" and "ntlm auth = ntlmv1-permitted". Use sftp where you can.

## Hosts

A host in a URL can have letters that are not ASCII, in UTF-8 whatever the locale is, and DNS gets the name in its ASCII form (RFC 3492), after the changes that UTS 46 has for Unicode 17. The case of the letters does not count, and a letter with a mark of its own is the same as one accented letter. A name with a character that no name can have is refused, and so is one where a character that joins letters has none to join. The original leaves such a character out, and takes one that stands for a slash. Escapes such as %41 stand for their characters. An IPv4 address can have fewer than four numbers, which can be octal or hexadecimal, so 127.1 and 0x7f000001 are 127.0.0.1. The request, a proxy, and `-w` get the usual form.

A name comes from `/etc/hosts`, or from the name servers in `/etc/resolv.conf`, by the rules of resolv.conf(5). The other sources of nsswitch.conf(5) and the words in brackets there count too, as [getent(1)](getent.md) says. On Linux, gai.conf(5) has a say in the order of the addresses.

## Files of this computer

- **`file:///PATH`**, **`file://localhost/PATH`**, **`file://127.0.0.1/PATH`**, **`file:/PATH`**\
  Read a file, or write it with `-T`. Another host, a port, or a user in such a URL ends with status 3. A directory gives the names in it, except for those that start with a dot. The parts . and .. of the path go away first, unless `--path-as-is` keeps them. A file that `-T` sends to itself, under this name or another one, stays as it is, where the original empties it.

## Output

URLs given with `--url` and on their own share one sequence. The first `-o` or `-O` applies to the first URL, the second applies to the second URL, and so on.

- **`-o`**, **`--output FILE`**\
  Write to FILE. A dash selects standard output. A file:// URL that names the output file itself ends with status 23, and the file stays as it is. FILE can be one that the request still sends with `-T` or `-F`: the server gets all that it held. From the first byte of the reply on, a copy without a name in the same folder has that, or the memory if it is less than 1 MiB or the folder takes no file. The original empties the file, and the upload ends with status 26 if some of it was still to go out.

- **`-O`**, **`--remote-name`**, **`--remote-name-all`**\
  Use the final path component of the original URL. The last one does so for each URL that comes after it and has no `-o` of its own. A URL without such a component gives the name `curl_response`.

- **`-J`**, **`--remote-header-name`**\
  With `-O`, use the name that the server gives in Content-Disposition, without any directory. A file that already has that name stays, and the transfer fails, unless there is `--clobber`. Even then, it stays when the server says that there is nothing newer, as with `-z` or a field If-None-Match of `-H`, where the original empties it. With `-i`, the original writes the header of such a reply over the file. This does not combine with `-C` and a dash. With `-C` and an offset, a server that gives a name ends the transfer with status 23.

- **`--output-dir DIR`**\
  Put the files of `-o` and `-O` in DIR, even one whose name starts with a slash.

- **`-R`**, **`--remote-time`**\
  Give the file the modification time that the server reports, which scp does not do. For an upload over FTP, the command only asks for the time of the file there, as the original does, and changes none.

- **`--no-clobber`**, **`--skip-existing`**\
  Leave an existing file alone, and write to its name with .1 or the next free number after it, or do not fetch the URL at all. In the second case, `-w` still writes its text.

- **`--remove-on-error`**\
  Remove the output file when the transfer fails, if it is a regular file.

- **`--create-file-mode MODE`**\
  Give a file that `-T` makes at a file://, sftp://, or scp:// URL these permissions, in octal (default 0644), without those that the umask takes away there. With 000, nobody but the superuser can open it, where the original takes that for the default and lets everyone read it. The files of `-o` and `-O` have the usual ones.

- **`--libcurl FILE`**\
  Write a program in C to FILE that makes the same transfers with the library libcurl, or to standard output for a dash. It has a setting for each option, and the text of the original curl for the same command line, except that the first line and the user agent name this curl, the lists of protocols hold those of this one, a character that is not ASCII stands as %XX in a URL that the command adds something to, and its transfers come out right in the cases that [Limits](#limits-1) names. FILE also holds the passwords of the command line. With `--next` there is one program for all, and the last of several such options counts. The program transfers one URL after the other, also with `--parallel`. If FILE cannot be written, the command warns, and its status stays the same.

- **`--xattr`**\
  Note the URL, the type, and the referring URL in extended attributes of the file.

- **`--create-dirs`**\
  Create missing parent directories with mode 0750, subject to the umask, when opening the output file or the ones of `-D` and `--etag-save`.

- **`-C`**, **`--continue-at OFFSET`**\
  Skip OFFSET bytes of the source, and append the rest to the output. With a dash, resume a download from the length of the local file, and an upload over FTP or SFTP from the length of the file on the server. An upload that is there in whole sends nothing, and one to an FTP server that names no length starts over. Over SFTP, only a file that is not there starts over. When the server does not tell the length, or refuses to, the status is 79 or 9, and the file there keeps what it has, where the original empties it first. With `--crlf`, the length counts the bytes as they went out, with both bytes at the end of a line. Over SFTP, the length is that of the open file. When a server tells only about paths, and the length there changed while the file was opened, another file can have taken its place, so the status is 79, and nothing goes out. The original takes the length for a place in the input, and leaves out a part of that. Over HTTP, a dash sends all of the file, and an OFFSET at the end of the file or behind it ends with status 18. When standard input or a pipe ends before OFFSET, the status is 26, or 31 over FTP. With `-B`, that length does not tell how many lines the server has, as some servers keep the end of a line as two bytes and others as one. So once the server has more than the first line, the command reads the last 64 KiB of the file there, and goes on behind them. When they are not in the local file or no one may read them, it does what the original always does, which takes the length for a place in the local file and can leave out a part of it. Either way, the file at the server keeps what it has. Before appending, check that the server returned a partial response starting at that offset. A complete response of exactly OFFSET bytes succeeds without appending, and so does a 416 response, unless its page breaks off. When a 416 response names a total length above OFFSET, the local file is not whole, and the status is 33, where the original ends with 0. A local file that is longer than the server's counts as complete, as with the original. With a dash, a local file whose length changes before the data arrives ends the transfer with status 23. Servers of IMAP, POP3, SMTP, TFTP, DICT, and Gopher send all of the source again. The command leaves OFFSET bytes of that out, and ends with status 36 when there are not so many, as with a source that is empty. The original curl appends all of it, so the file gets its start twice. The offset means nothing to telnet and to a WebSocket, whose output goes to the end of the file. A file that starts with the headers of `-i` does not tell where to resume, so a dash with both ends with status 36 and leaves that file alone. The original counts the headers as a part of the source, and spoils the file. Combining this option with `-r` is unsupported.

- **`-i`**, **`--include`**\
  Include response headers. With `-L`, both `-i` and `-I` print redirect headers immediately on standard output. For named files, they hold up to 3200 KiB per transfer until the final response, or until the first byte from a server of another protocol. The original empties the file before that. When no final response comes, what a proxy or an interim response said goes only to a file that holds nothing yet.

- **`-D`**, **`--dump-header FILE`**\
  Write each response's headers in arrival order across redirects and successive URLs. A dash selects standard output.

- **`-f`**, **`--fail`**, **`--fail-with-body`**\
  Exit 22 for HTTP status 400 or above, without the body, or with it for the second option. If a redirect chain ends in an HTTP error, leave the output file untouched. The header that `-I` asks for goes there all the same, and that of `-i` only when the file holds nothing yet, where the original replaces what it holds. When a proxy refuses a tunnel, the status is 22 with the first option, and 56 with the second, without either, or when the proxy speaks HTTP/2.

- **`-s`**, **`--silent`**, **`-S`**, **`--show-error`**\
  Show no progress meter, errors, or warnings. The second restores the errors.

- **`--stderr FILE`**\
  Write messages to FILE, or to standard output for a dash.

- **`--no-progress-meter`**, **`-#`**, **`--progress-bar`**\
  Without the first of these, a transfer whose body does not go to a terminal shows how far it is, once a second. The others show a bar instead of the table.

- **`-v`**, **`--verbose`**\
  Tell on standard error what happens. An asterisk starts a note, > a line that goes out, \< one that arrives, and { or } the size of data. The notes tell each step of TLS, what the two sides agree on, and whose certificate the server has. Logins show, so take care where you post it. Control characters in the names of a certificate show as \\ and two hexadecimal digits, as \\0A for a new line. So they do in errors and in `%{certs}`. The original writes them as they are, which lets a server add notes of its own, such as that a certificate is good.

- **`--trace FILE`**, **`--trace-ascii FILE`**\
  Write that and every byte to FILE, with hexadecimal digits or without. A dash selects standard output, and % standard error.

- **`--trace-time`**, **`--trace-ids`**, **`--trace-config LIST`**\
  Start each line with the time, or with the numbers of the transfer and the connection. LIST can hold time, ids, and all. Other names change nothing.

- **`--styled-output`**\
  Show the names of header fields in bold. A terminal gets this without the option.

- **`-N`**, **`--no-buffer`**\
  Write to standard output as soon as data arrives. Without this, what goes to a pipe or to a file waits until there are 4096 bytes of it, or until its transfer ends.

- **`-w`**, **`--write-out FORMAT`**\
  Print FORMAT after each transfer, or the content of FILE for `@FILE`. Use %% for a percent sign, and \\n, \\r, and \\t for a new line, a carriage return, and a tab. `%{NAME}` stands for one of the values below. An unknown name produces a warning.

  - `%{http_code}`, `%{response_code}`, `%{http_connect}`, `%{http_version}`, `%{method}`, `%{scheme}`, `%{content_type}`, `%{redirect_url}`, `%{referer}`, `%{url}`, `%{urlnum}`, `%{url_effective}`, `%{exitcode}`, and `%{errormsg}` tell about the request and how it went. Before any response the status is 000. `%{http_connect}` is what a proxy answers to CONNECT, over HTTP/2 as well. After a redirect, the URL has no password, which the original shows in it, and in `%{redirect_url}` too.
  - `%{url.PART}` and `%{urle.PART}` give a part of the URL as given or as last fetched: scheme, user, password, options, host, port, path, query, fragment, or zoneid.
  - `%{size_download}`, `%{size_upload}`, `%{size_header}`, `%{size_request}`, `%{speed_download}`, and `%{speed_upload}` count bytes.
  - `%{time_namelookup}`, `%{time_connect}`, `%{time_appconnect}`, `%{time_pretransfer}`, `%{time_posttransfer}`, `%{time_starttransfer}`, `%{time_redirect}`, `%{time_queue}`, and `%{time_total}` count seconds since the start.
  - `%{num_connects}`, `%{num_headers}`, `%{num_redirects}`, `%{num_retries}`, `%{num_certs}`, `%{conn_id}`, `%{xfer_id}`, `%{local_ip}`, `%{local_port}`, `%{remote_ip}`, `%{remote_port}`, `%{proxy_used}`, `%{ssl_verify_result}`, `%{proxy_ssl_verify_result}`, `%{tls_earlydata}`, `%{certs}`, `%{ftp_entry_path}`, and `%{filename_effective}` give the rest. `%{num_certs}` counts the certificates that came with the last new connection, and `%{certs}` describes each, before the certificate in PEM. The two about verification are numbers of verify(1ssl), as 20 for an unknown authority, and 0 when all is well.
  - `%{json}` is an object with all of these, and `%{header_json}` one with the header fields. `%header{NAME}` is one field. `%{stdout}`, `%{stderr}`, `%output{FILE}`, and `%output{>>FILE}` choose where the text after them goes, and `%{onerror}` leaves out what follows after a success.

## Connections

- **`--interface NAME`**\
  Start each connection at this interface, such as eth0, or at this address of the machine, which can also be a name for it. if!NAME takes only an interface, host!NAME only an address or a name for one, and ifhost!NAME!HOST starts at HOST and goes out over the interface NAME. Status 45 says that this cannot be done. On Linux, a connection stays on the interface. Elsewhere it starts at the interface's address, and the system chooses the way.

- **`--ip-tos VALUE`**, **`--vlan-priority N`**\
  Mark the packets of the connection, for a network that treats some of them better. The first sets the byte for the type of service, to a number up to 255 or to one of CS0 to CS7, AF11 to AF43, EF, VOICE-ADMIT, LE, ECT0, ECT1, CE, LOWDELAY, THROUGHPUT, RELIABILITY, MINCOST, and LOWCOST. The second sets the priority from 0 to 7 on Linux, and nothing on other systems.

- **`--keepalive-time N`**, **`--keepalive-cnt N`**, **`--no-keepalive`**\
  The system probes a connection on which nothing has moved for N seconds, 60 unless given, and again after as many. After 9 probes without an answer, or as many as the second option says, the connection ends. The third turns the probes off.

- **`--tcp-fastopen`**\
  Send the first data with the packet that opens the connection, once the server has allowed that before. This works on Linux, and other systems open the connection as usual. A server that refuses such a connection gives status 56. An FTP or SMTP server without TLS speaks first, so a connection to one opens as usual, where the original curl waits for the server until its time is over.

- **`--mptcp`**\
  Let the connection use several paths at once, with a server that can. Without support in the system, the connection fails with status 7.

These options are about new connections. A later transfer after `--next` goes over a connection that is open already, whatever these options say, as in the original.

- **`--tftp-blksize N`**\
  Ask a TFTP server for blocks of N bytes, from 8 to 65464. Without this option, or with a smaller N, that is 512. A server can choose smaller ones, or 512 when it knows no options.

- **`--tftp-no-options`**\
  Ask for the file alone, for a server that fails on requests with options.

## Exit status

The final transfer sets the status. Success returns 0. Common failures include 1 for a protocol that `--proto` forbids, 2 for a wrong option, 3 for a malformed URL, 5 for the lookup of a proxy, 6 for lookup, 45 for the start at an interface, 7 for connection, 8 for a reply that makes no sense, 18 for a transfer that is not whole, 22 for HTTP failure with `-f`, 23 for output, 26 for input, 28 for timeout, 47 for excessive redirects, 35 for a failed start of TLS, 94 for a login with Kerberos that cannot be trusted, 52 for an empty reply, 55 for a refused mail, 56 for a refused proxy tunnel, 58 for a client certificate, 59 for a list of suites, 60 for TLS verification, 61 for a compression that is unknown or broken, 63 for a file that is too large, 64 for a server without TLS, 65 for an upload that cannot start over, 67 for a refused login, 77 for a file of authorities, 90 for another public key, 92 for HTTP/2, 95 for HTTP/3, 96 for QUIC over a Unix socket, 97 for a SOCKS proxy, and 100 for a request header of 1 MiB or more, or for a line of 100 KiB or more in the header of a reply.

## Limits

This is missing. After it comes where the command differs from the original.

- An SSH key with a password in the format of OpenSSH needs the program bcrypt-pbkdf. See `--pass` under [SFTP and SCP](#sftp-and-scp).
- A server with TLS 1.1 or older needs both `--tlsv1.0` and `--ciphers DEFAULT:@SECLEVEL=0`. The original needs only the second. Certificates with a signature that rests on SHA-1 count for nothing here, whatever the level is, so such a server can need `-k` too, or its own certificate in `--cacert`.
- The original has more protocols: rtmpt, rtmpts, rtmpe, and rtmpte, which hide RTMP in HTTP or in a cipher that no one has published. A URL with one of them ends with status 1.
- With an HTTPS proxy that speaks HTTP/2, `%{http_connect}` is the status that it gave, such as 200 or 403, where the original has 000.
- For a file:// URL, `-r -N` with an N above the size of the file gives all of it, as a server does, where the original ends with status 36. A directory gives its names in order, where the original leaves them as the system has them.

- **`--dns-interface`**, **`--dns-ipv4-addr`**, **`--dns-ipv6-addr`**, **`--dns-servers`**, **`--ech`**, **`--ssl-sessions`**\
  Unsupported, as in Debian's build of the original, which ends with status 2 as well. To choose a name server, use `--doh-url` or the system's configuration.

- **`--engine NAME`**\
  There are no engines, so this ends with status 53. The name list says so.

### The notes of -v

A few notes differ from the original's. With `-4`, the addresses of localhost say "IPv6: (none)", where the original names ::1. After an empty reply the connection is closing, where the original says shutting down. A bad chunk, and a body in chunks that is larger than `--max-filesize` allows, give one note about the reason, where the original adds a second one. When a length in the header is above that size, the end of the header comes ahead of the note, and not after it. At the limit of `--max-redirs` the last note says that the connection is closing, where the original says first that it is left intact.

### HTTP

Compressed data that end too early give status 18, though the body has the length that the server named. The original curl reports success, and what is missing goes unseen. A gzip body can have several members, as [gzip(1)](gzip.md) writes them, where the original stops after the first one with status 23. Data with two compressions, one inside the other, go out in parts of 64 KiB, even with `-N`.

A reply whose first line has HTTP in small letters, or a version such as HTTP/2.0, counts as one of HTTP/1.0 with the status that the line gives, or 200 if it gives none. The original reports status 200 for it, whatever it says, so that a 100 in small letters ends the transfer there, where the body goes out here. Two lengths that differ in one header, or a length such as 2x, end the transfer with status 8, where the original goes on. A header that breaks off gives status 18, where the original reports success. The header of a reply over HTTP/1 can have up to 300 KiB.

A server can reset an HTTP/2 stream without an error before its reply ends. When the reply names no length, it may be cut off, and the transfer fails with status 92, where the original curl reports success. So it does for a header over HTTP/1.1 that has no end, which gives status 18 here.

The lines of a header over HTTP/1.1 can end in a line feed alone, and go on in a line that starts with a blank. A header with a null character ends the transfer with status 8. So does a Content-Length that is no number, that is too large, or that is there with two values, where the original uses the last one or none. One that goes on in a second line gives status 56, and so does a Transfer-Encoding. When the body comes in chunks, no length counts. The query of a URL that ends in a question mark goes out without it.

### HTTP/3

An HTTP/3 connection has the same limits, and like that of the original, it starts anew each time: no TLS session is taken up again, and nothing goes out before the handshake is over. When the server ends the connection, the status is 56, or 7 before the first request, and when it ends only the stream of a reply, 95, or 18 in the middle of the body. The messages are those of the original, and `-v` adds the reason and the number that the server gave. Fields that follow the body go where `-i` and `-D` put those of a header, as over the other versions. The original writes them into the body over HTTP/3, so a file has more in it than the server's. A path that carries no datagrams of 1200 bytes has no QUIC. A server that asks for a Retry with a token of more than 944 bytes gets no answer to it.

### Connections

Up to five connections of HTTP/1.1, as many of the later versions, as many of FTP, and as many of SSH stay open for later requests. One that holds bytes past the end of its last HTTP/1.1 reply is closed. Each request over HTTP/2 can have a reply header of up to 64 KiB and interim replies of up to 64 KiB together, and no server push. A reply with status 300 or higher ends a body that is still on its way, and over HTTP/1.1 the connection with it. After any other reply, the rest of the body goes out first, also when something follows the reply over HTTP/1.1, where the original stops with status 0 though the server does not have all of it. A server that takes nothing more can keep the command waiting, as it does with the original, until `-m` ends the transfer. Over HTTP/2 and HTTP/3, `%{size_upload}` is what went out, where the original adds what it still held.

With `--limit-rate`, a reply that comes before the end of an upload is seen sooner than by the original, which first sends the data of a whole second. So `%{size_upload}` is smaller then, and with a `--max-time` below a second a reply such as 413 or 307 can end the transfer with its own status, where the original gives 28 and writes nothing. After a 200 the status is 28 in both, but here the body of the reply is in the output.

A server can close an open connection just as the next request goes out. If that ends an HTTP/1.1 or HTTP/3 connection without a word, the request goes out once more over a new one, whatever its method is. The server can then see a POST twice if it did act on the first. An HTTP/2 request goes out again, up to five times, only when the server says that it did not take it. One that the server took goes on when the server leaves, whatever its reason is. No option turns this off. A run of curl with one URL and no redirect starts with a new connection, so it sends the request once over HTTP/1.1. An FTP session that ends without an answer to the first command of a transfer, or with the reply 421, gives way to a new one in the same way, where the original fails with status 56 or 28.

`--interface` refuses a value with an empty name, such as "host!", with status 2. The original ignores it and connects from anywhere. A name with addresses of both families, such as localhost, works with a server of either one, where the original tries only the first. The option also counts for the server of `--doh-url`, and `--local-port` counts together with an interface. Outside Linux, the address of ifhost!NAME!HOST has to be one of that interface, or the transfer ends with status 45. A transfer after `--next` with another value starts a connection of its own.

An answer of the server of `--doh-url` counts only for the name in the question and for the aliases that lead on from it. The original also takes the address of any other name in the answer. With `-4` or `-6`, only that kind of address is asked for.

For `--alt-svc`, the command follows each place that a header names, and the original stops after the first one that has a parameter. The word clear removes the places of a server, which it does not in the original. A host or a port that cannot be one does not count, and the time that a cache has held a reply counts against its places. With `-k`, the places that a server names go into the file too, although nobody checked who it is. When the option comes twice, the last file counts, as in the original.

### Mail and mailboxes

A login to a mail server cannot use SCRAM, as in Debian's build of the original. The command refuses an address with a control character in it, and a line of the server that is longer than 64 KiB. It takes the words of a server in small letters too, and it waits two minutes for each reply.

The command refuses a control character in the user name or the password for a mailbox. It takes nothing from inside a message for a reply of the server. A POP3 message that the server does not end gives status 18, where the original curl reports success. With `--crlf` an IMAP server gets the length of what it will read, where the original names the length of the file and leaves the server waiting or with a cut message. A mailbox connection serves another transfer only with the same options about the login, such as `--digest` or `--login-options`, and so does one for SMTP, where the original also takes one that another kind of login opened. After a command of `-X` that can open or close a mailbox, the next transfer opens its own again, where the original sends its command to the wrong one. News about the flags of a message does not end the wait for the message that the URL names, as it does in the original.

### WebSocket, gopher, and telnet

A WebSocket that ends within a frame or a message gives status 18, where the original curl reports success. A ping that arrives in parts gets an answer with all of its text, and none of that goes to the output. Like the original, the command does not check Sec-WebSocket-Accept. It answers a close frame with one of its own and ends the transfer, where the original says nothing and waits for the server to end the connection.

The command refuses the end of a line in a gopher URL, which has no place there. The original curl sends it, so a URL from somewhere else could give commands to a server of another protocol on your network. A telnet server that asks for a type of terminal or a display that no `-t` names gets no answer, where the original curl crashes. A command right after a carriage return counts, and is not a part of the output. In the parameters of an option, `-v` shows a dot for each control character.

### Directories, MQTT, and RTSP

When an LDAP server names another server that has more, the output goes on with the next entry, where the original loses all that come after that and ends with status 0. No URL or part of one leads to that other server. A value or a name with the end of a line in it is in Base64, where the original writes it as it is, so that a server can add lines to the output. A wrong escape in the URL or one that means a NUL ends with status 3, where the original searches with a part of the text. A server that does not speak LDAP ends the transfer with status 56 at once, where the original waits, and so does a message of more than 256 MiB. A connection serves another transfer only with the same options about the login, where the original also takes one that another kind of login opened.

A reply of an MQTT server that is no reply ends with status 8. The original takes some of them as good ones, waits for ever after others, or loses messages and ends with status 0. A message of 256 MiB or more, which MQTT does not have, ends with status 55 before it goes out.

For RTSP, a field Transport of `-H` goes out once, where the original also puts it in front of the next field without the end of its line. The requests over one connection have the numbers 1, 2, 3, and so on, where the original gives 0 to each one of another URL. A Content-Length of `-H` does not go out, as no body follows it. Media that come before a reply are not taken for one. `--aws-sigv4` signs with the names that you give, which the original does not look at here. NTLM works, where the original opens a new connection for each request and never gets in. A Proxy-Authorization of `-H` does not go to the server behind a proxy, where the original sends it.

### RTMP and SMB

The start of an FLV file from `rtmp` always says that it has video and sound, where the original looks at the first parts. A stream whose times are all zero arrives, where the original writes nothing. When a publisher leaves, the download ends, where the original waits for the next one.

SMB has no dialect after SMB 1 here, as in the original. A server that would take the password itself, without a challenge, does not get it. The older one of the two answers to a challenge, which is the easiest to break, does not go out: its place has the newer one. A name with letters that are not ASCII goes out in UTF-16, so the server finds it, where the original sends its bytes and ends with status 78 for most servers. An upload with `--crlf` arrives in whole, where the original leaves out a byte at the end for each line. When the server goes away in the middle of a file, the status is 56, where the original waits for ever.

### The program of --libcurl

The program of `--libcurl` holds every text in whole, where the original cuts one after 2,000 bytes and still names the full length of the data, so that its program sends whatever lies behind them in memory. Ours also calls `curl_easy_reset()` before a transfer that lacks a setting of an earlier one, which would otherwise count again, such as the data of a POST. A transfer without cookies after one with them gets a handle of its own, where the program of the original sends it the cookies. With `--parallel`, the original writes a program that transfers nothing.

### Options that change nothing

Scripts can give the next options, and they change nothing. Either the system or this curl already behaves as they ask, or they are about a protocol, a kind of proxy, or a login that has no support.

- **`--ca-native`**, **`--false-start`**, **`--ssl-auto-client-cert`**, **`--ssl-no-revoke`**, **`--ssl-revoke-best-effort`**\
  Change nothing.

- **`--tcp-nodelay`**, **`--no-tcp-nodelay`**\
  Send small pieces at once, which is the default, or let the system gather them.

- **`--socks5-gssapi-nec`**, **`--socks5-gssapi-service NAME`**\
  Change nothing.

- **`--proxy-ca-native`**, **`--proxy-ssl-auto-client-cert`**\
  Change nothing.

- **`--ssl-allow-beast`**, **`--proxy-ssl-allow-beast`**\
  Change nothing. They ask to go without the protection from an attack on TLS 1.0, which splits each record in two. It is always there here.

- **`-2`**, **`--sslv2`**, **`-3`**, **`--sslv3`**, **`--egd-file FILE`**, **`--metalink`**, **`--no-npn`**, **`--ntlm-wb`**, **`--random-file FILE`**\
  Do nothing anymore, in the original curl either.

## References

RFC 854, RFC 855, RFC 856, RFC 858, RFC 1034, RFC 1035, RFC 1073, RFC 1091, RFC 1096, RFC 1143, RFC 1350, RFC 1436, RFC 1572, RFC 1928, RFC 1929, RFC 1939, RFC 2195, RFC 2229, RFC 2326, RFC 2347, RFC 2348, RFC 2349, RFC 2449, RFC 2474, RFC 2595, RFC 2597, RFC 2743, RFC 2831, RFC 3168, RFC 3207, RFC 3246, RFC 3492, RFC 3501, RFC 3596, RFC 3961, RFC 3962, RFC 4120, RFC 4121, RFC 4178, RFC 4217, RFC 4251, RFC 4252, RFC 4253, RFC 4254, RFC 4256, RFC 4266, RFC 4344, RFC 4422, RFC 4511, RFC 4512, RFC 4513, RFC 4515, RFC 4516, RFC 4559, RFC 4954, RFC 5034, RFC 5092, RFC 5246, RFC 5280, RFC 5321, RFC 5647, RFC 5656, RFC 5865, RFC 5929, RFC 6066, RFC 6455, RFC 6668, RFC 6761, RFC 6806, RFC 6960, RFC 7292, RFC 7366, RFC 7468, RFC 7541, RFC 7628, RFC 7838, RFC 7914, RFC 7932, RFC 8009, RFC 8018, RFC 8305, RFC 8308, RFC 8332, RFC 8446, RFC 8484, RFC 8622, RFC 8684, RFC 8709, RFC 8731, RFC 8878, RFC 8999, RFC 9000, RFC 9001, RFC 9002, RFC 9110, RFC 9112, RFC 9113, RFC 9114, RFC 9204, RFC 9850, RFC 9987, RFC 10042, the drafts draft-ietf-secsh-filexfer-02, draft-ietf-sshm-strict-kex, and draft-ietf-sshm-chacha20-poly1305 of the IETF, the OASIS standard MQTT 3.1.1, and Microsoft's MS-CIFS, MS-NLMP, and MS-SMB, and Adobe's Real-Time Messaging Protocol 1.0, Action Message Format AMF 0, and Video File Format 10.1.

## Related

[wget(1)](wget.md)

[Manual page](../../userland/man/pages/man1/curl.1) · [All commands](README.md)
