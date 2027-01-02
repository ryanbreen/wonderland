<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/wget.1. Do not edit it by hand. -->

# wget

Retrieve files over HTTP, HTTPS, FTP, and FTPS.

Compared with **GNU Wget 1.25.0**, the version in Debian 13, in 245 of its [254 test cases](../../userland/wget/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Logins](#logins) · [Exit status](#exit-status) · [Environment](#environment) · [Limits](#limits) · [References](#references) · [Related](#related)

## Examples

Download a file.

```sh
wget https://example.com/report.pdf
```

Go on with a download that broke off.

```sh
wget -c https://example.com/disk.img
```

## Usage

```
wget [OPTIONS] [URL ...]
```

Download each URL to the current directory. A directory URL uses index.html. Without continuation, timestamping, or recursion, an existing file receives a numbered sibling. HTTP redirects keep the original local file name, except when a same-host redirect adds a trailing slash during recursion. FTP uses passive binary transfers, and FTPS is FTP over TLS. Cookies that a reply sets go back to that site in later requests of the same run.

Settings come from `/etc/wgetrc`, then from the file that WGETRC names or `~/.wgetrc`, and then from the options. With `POSIXLY_CORRECT` set, the options end at the first URL. A line of such a file has the form *NAME = VALUE*, and a name is that of an option, with or without hyphens and underscores. The variables `http_proxy`, `https_proxy`, `ftp_proxy`, `ftps_proxy`, and `no_proxy` name proxies. No setting stands for `ftps_proxy`.

The name of a host can have letters outside ASCII, in UTF-8. It becomes the name that DNS has for it (RFC 5890 and UTS 46 for Unicode 17), so `http://bücher.example/` is `http://xn--bcher-kva.example/` in requests, in messages, and in the names of directories. The rest of a URL goes out in UTF-8.

## Options

- **`-h`**, **`--help`**\
  Show the option summary.

- **`-V`**, **`--version`**\
  Print the release number.

- **`-b`**, **`--background`**\
  Go on without the terminal. Messages go to wget-log unless `-o` or `-a` names another file.

  A run on a terminal also goes on when the terminal closes, which sends SIGHUP, or when it gets SIGUSR1. Its messages go to wget-log from then on, with the last 24 lines of those before. The same holds for a job of a shell in the background that has the terminal as its standard input, until it is in the foreground again. As in GNU wget, one that reads something else, as with \< `/dev/null`, writes to the terminal, and `-o` gives it a file. With `-o`, `-a`, or `-q` no such file is made. If there cannot be one, the messages stay where they are.

- **`-e`**, **`--execute=LINE`**\
  Take LINE as one of a settings file, after all of them.

- **`--config=FILE`**\
  Read FILE in place of `~/.wgetrc`. `--no-config` reads no settings file.

- **`-O`**, **`--output-document=FILE`**\
  Combine all downloads in FILE. Use a single dash for standard output. Except when continuing, truncate FILE before downloading. Recursive downloads with this option need a regular file. FILE gets the time that the server gives. Only its owner can set that. For anyone else there is a message, and the download counts all the same.

- **`-P`**, **`--directory-prefix=DIR`**\
  Save files below DIR, and make it if needed.

- **`-nc`**, **`--no-clobber`**\
  Skip a download whose local file exists, and send no request for it. A recursive run still follows the links of that file if its name ends in `.html`, `.htm`, or `.css` before any query. For the index.html of a directory whose URL lacks the final slash it does ask an HTTP server, for the type of the page and for the URL that the links start from. With `-O` the run ends with status 1. This option does nothing, and a warning says so, together with `-k` or `--convert-file-only`: the run gets every file again.

- **`--backups[=N]`**\
  Move a file that exists to FILE.1 before writing it again, and FILE.1 to FILE.2, up to N. A file that `-c` continues stays where it is, where GNU wget moves it and saves only the rest. A directory never moves. When one has the name of FILE, or is in the way of a file that has to move, the download fails and nothing moves. GNU wget loses the older FILE when a directory has the name of FILE.1. A file that this run writes itself, such as its log, does not move or make room either, and the download fails with status 3. GNU wget moves it.

- **`--unlink`**\
  Remove a file that exists before writing it again, as `-N` and `-r` do, so that its other links keep what they have, and a symbolic link gives way to a file. A plain download still takes the next free number, and leaves the file alone. With `--backups` the file is moved, not removed, and one that `-c` continues stays. The file of `-O` always goes, so with `-c` its download starts over. In a directory that the user cannot change, that file stays and is written again, and so is the target of a symbolic link there, as in GNU wget.

- **`--restrict-file-names=LIST`**\
  Escape what these systems cannot have in names: unix (the default), windows, or vms. LIST can add ascii, to escape all other bytes, nocontrol, to leave control characters alone, and lowercase or uppercase.

- **`--local-encoding=NAME`**\
  Take the arguments, the lines of a local list, and the URLs of `-i` and `--base` to be in this encoding, not UTF-8, and give files names in it. A name with a character that it lacks stays in UTF-8.

- **`--remote-encoding=NAME`**\
  Take pages, style sheets, and lists from a server to be in this encoding. Without it a Content-Type field tells the encoding, and then a meta element that stands for such a field. Where a redirect leads is in this encoding too, or in that of `--local-encoding` without this option. Links become UTF-8 before they are followed, except for what a page has percent-encoded.

  Both options know the encodings that [iconv(1)](iconv.md) lists, except UTF-7, UCS-2, UTF-16, UTF-32, ISO-2022-KR, and those in which the bytes of ASCII are other characters, such as EBCDIC. Any other name ends the run with status 2, and links of a page in another encoding keep their bytes. So does a byte that is no character. In `Shift_JIS` the bytes of a backslash and a tilde are a yen sign and an overline, as in GNU wget. Take a page whose links have a tilde to be in CP932, which keeps both. A name gets its encoding after `--restrict-file-names` has changed it. One in ISO-2022-JP whose bytes would have a slash stays in UTF-8. In a page in ISO-2022-JP a Japanese character can have the byte of a quotation mark, which ends a link in GNU wget and not here.

- **`--no-iri`**\
  Leave all of this alone. A host outside ASCII is an invalid name then.

- **`--default-page=NAME`**\
  Call the page of a directory NAME, not index.html.

- **`--protocol-directories`**\
  Start the directories with the name of the protocol.

- **`--start-pos=SIZE`**\
  Leave out the first SIZE bytes of each file. The rest replaces a file that is there. A robots.txt file and a list for `-i` from a server lose their first bytes too, as in GNU wget, so their first lines may no longer count, and neither do links in the first bytes of a page. After a lost connection another try goes on where the last one ended, where GNU wget saves the first part twice.

- **`--no-use-server-timestamps`**\
  Leave new files with the current time.

- **`--xattr`**\
  Note the URL, without a login, and the URL that a redirect came from, in the extended attributes of a file.

- **`--content-disposition`**\
  Take the file name that the server gives in Content-Disposition, without any directory. One in an encoding that it names becomes UTF-8, where GNU wget keeps the bytes, and one in parts goes by their numbers, and not by the order that they come in. A dot at its start becomes %2E, so that a server cannot leave a hidden file such as `.wgetrc`. After a redirect, the file name comes from the last URL if no Content-Disposition gives one.

- **`--trust-server-names`**\
  After a redirect, take the file name from the last URL.

  When files go right into the home directory, a dot at the start of a name there becomes %2E if the name comes from a redirect, a link, or a listing, and not from a URL of the user.

- **`-E`**, **`--adjust-extension`**\
  End the names of HTML pages in `.html`, and of style sheets in `.css`.

- **`-i`**, **`--input-file=FILE`**\
  Read additional URLs, one per line. A dash reads standard input, and FILE can be a URL. With `-F` or `--force-html` it is an HTML page, whose links start from the URL of `-B` *URL* or `--base=URL`. A FILE that is missing gives a message and does not change the exit status. A line that is no URL gives a message and status 1, and the others are still downloaded.

  A list from a server is saved like any download, and is an HTML page if the server says so or gives no type. With `-O` it goes to that file first, and the files of its URLs follow. Standard output and other files that take nothing back get the list alone. Its URLs are not downloaded then, and there is a message but no error, as in GNU wget. Save the list first to get them.

- **`-q`**, **`--quiet`**\
  Suppress ordinary diagnostics and progress messages.

- **`-nv`**, **`--no-verbose`**\
  Print one line for each file, and errors. `-v` ends this, and is an error together with `-q`.

- **`-o`**, **`--output-file=FILE`**, **`-a`**, **`--append-output=FILE`**\
  Write messages to FILE, or to its end. A dash selects standard output.

- **`--progress=TYPE`**\
  Show the progress as dots or as a bar. A terminal gets a bar, and anything else dots. The rows of dots come in four styles, dot:default, dot:binary, dot:mega, and dot:giga. With bar:force the bar shows without a terminal too, and with bar:noscroll a long name does not move in it.

- **`--show-progress`**\
  Show the progress even with `-q` or `-nv`.

- **`--report-speed=bits`**\
  Give speeds in bits.

- **`--rejected-log=FILE`**\
  Write a line of comma-separated values to FILE for each link that a recursive run leaves out, with the reason. Without `-r` or `-p` there is no such file. When it cannot be written, a message says so, and the run goes on.

- **`-d`**, **`--debug`**\
  Also write what goes to an HTTP server and the header that comes back, the commands of FTP and their replies, the addresses of names, and for each link of a recursive run whether it is followed. The password of FTP shows as "Turtle Power!", but an Authorization or Cookie field shows as it is, so give such a log to others with care.

- **`-S`**, **`--server-response`**\
  Print response headers or FTP replies on standard error, even in quiet mode.

- **`-c`**, **`--continue`**\
  Resume an interrupted download using the length of the partial file. If the server ignores the offset, replace the file. Use this only when the local prefix belongs to the remote file. A local file that is as long as that of the server, or longer, counts as complete and stays as it is, even when the server has a shorter one now. What comes with an error status is never a part of the file. When a server sends only a part of the rest, another try asks for what comes next, until the file is whole or the tries of `--tries` are used up. GNU wget keeps the first part there and reports success. A header that an earlier run saved with `--save-headers` counts as a part of the file.

  With `-O`, each download of the run starts at the length of the whole FILE, as in GNU wget. Something shorter that comes after another download, or after a list from a server for `-i`, counts as complete and adds nothing. Use `-c` and `-O` together for a single URL only.

- **`-N`**, **`--timestamping`**\
  Compare sizes and modification times and request changed files. For HTTP, send If-Modified-Since when a local copy exists. With `--no-if-modified-since` a HEAD request asks for the time and the size instead. A recursive run follows the links of a page that is here already in either case. GNU wget does so only with that option. A combined output file disables timestamping.

  A symbolic link to a file is compared as the file that it leads to, and so is a file with other names. When the server has a newer one, the download fails and changes nothing, unless `--unlink` is there to put a file of its own in that place. GNU wget writes through the link. A file from an FTP server takes the place of a link in either case, and what the link leads to stays, as in GNU wget.

- **`--user=NAME`**, **`--password=WORD`**\
  Log in to HTTP and FTP servers with this name and password.

- **`--ask-password`**\
  Ask for the password of `--user` on the terminal, or read it from standard input when there is none.

- **`--use-askpass=PROGRAM`**\
  Run PROGRAM with a question as its only argument, once for the name and once for the password, and take the first line that it writes. It is asked before each URL that lacks one of them, whether the server wants a login or not. An empty PROGRAM stands for that of `WGET_ASKPASS`, or else of `SSH_ASKPASS`.

- **`--http-user=NAME`**, **`--http-password=WORD`**\
  Use these in place of `--user` and `--password` for HTTP and HTTPS.

- **`--ftp-user=NAME`**, **`--ftp-password=WORD`**\
  Use these for FTP.

- **`--proxy-user=NAME`**, **`--proxy-password=WORD`**\
  Log in to the proxy with these.

- **`--no-proxy`**\
  Ignore the proxies of the environment.

- **`--auth-no-challenge`**\
  Send the login with Basic at once. Use it for a server that hides its challenge.

- **`--header=NAME: VALUE`**\
  Send this field with each HTTP request, in place of an earlier or a usual one of that name. An empty argument forgets the earlier ones. A Content-Length never replaces the size of a body, where GNU wget would send only as many bytes as it says. Another server does not get a Host, Authorization, Proxy-Authorization, or Cookie field, but the same host over HTTPS does when a redirect from HTTP leads there.

- **`-U`**, **`--user-agent=NAME`**, **`--referer=URL`**\
  Set these fields. An empty NAME sends no User-Agent, and the usual one is Wget/VERSION (Wonderland) with the version of this program. For the rules of robots.txt the name is Wget, as that of GNU wget. A file that a page links to gets the URL of that page as its Referer in any case.

- **`--save-headers`**\
  Save the header of the reply before the file.

- **`--ignore-length`**\
  Read each file to the end of its connection, for a server that sends a wrong length.

- **`--content-on-error`**\
  Save what comes with an error status, with the time of now. The run still fails.

- **`--no-cache`**\
  Ask caches on the way for a new copy.

- **`--compression=TYPE`**\
  With auto or gzip, ask for a gzip body, and decompress it. The default is none. A file whose name in the URL ends in `.gz` or `.tgz`, or whose type is that of a gzip file, stays as it is.

- **`--post-data=DATA`**, **`--post-file=FILE`**\
  Send DATA, or the contents of FILE, to each HTTP URL with POST. The media type is that of a web form unless `--header` gives another. A redirect repeats the request, and a 303 turns it into a GET.

- **`--method=VERB`**\
  Send VERB instead of GET. The body, if any, comes from `--body-data=DATA` or `--body-file=FILE` in the same way.

- **`--load-cookies=FILE`**, **`--save-cookies=FILE`**\
  Start with the cookies in FILE, or write them to FILE at the end. Its head names Wget (Wonderland), and GNU wget reads the file too. Session cookies are left out unless `--keep-session-cookies` is given. `--no-cookies` turns cookies off. No site can set a cookie for a domain that others share, such as co.uk or github.io. The command has the public suffix list of publicsuffix.org, as it was on March 28, 2025, which is the one in Debian 13. When `/usr/share/publicsuffix/public_suffix_list.dat` is newer, that file counts instead. Its line VERSION says when it was made, or else the time of the file.

- **`--max-redirect=N`**\
  Follow at most N redirects. The default is 20.

- **`-4`**, **`--inet4-only`**\
  Connect only to IPv4 addresses.

- **`-6`**, **`--inet6-only`**\
  Connect only to IPv6 addresses.

- **`--bind-address=ADDRESS`**\
  Connect from this address of the machine, given as a number or as a name. Data connections of FTP come from it too. Of a name with addresses of both kinds, each connection takes the first that suits the server. If there is no such address, the run ends with status 4, where GNU wget goes on from any address when it cannot look the name up.

- **`--prefer-family=KIND`**\
  Start with the addresses of this KIND, which is IPv4, IPv6, or none. The default is none, which keeps the order of the system. The next address starts a quarter of a second after the last one, or when that one fails, and the first that answers is used.

- **`--no-http-keep-alive`**\
  Open a connection for each request. Otherwise one connection serves requests in a row to the same server.

- **`-T`**, **`--timeout=TIME`**\
  Limit each connection attempt, and each wait for data, to TIME seconds. The suffixes m, h, and d stand for minutes, hours, and days. Zero is no limit. `--connect-timeout=TIME` and `--read-timeout=TIME` set one of the two. By default a connection has what the system gives it, and a read has 900 seconds. `--dns-timeout=TIME` is accepted, and the system limits its lookups itself.

- **`--no-dns-cache`**\
  Look a name up again for each connection.

- **`-t`**, **`--tries=N`**\
  Try each file up to N times when a connection breaks or times out. Use 0 or inf for no limit. The default is 20. Another try asks for the rest of the file. If the server then tells another size than in the first reply, another ETag, or another time, the file changed in between. The download then fails and keeps only the first part, where GNU wget can put the two together and report success.

  Standard output, a pipe, and a character device take nothing back, so another try asks for the rest of the file. From a server that sends all of it again, it skips what the output has. When the file changed in between, the download fails, where GNU wget can report success. There is no other try after a part of a body that `--compression` asked for, or of an FTP listing, went out.

  A server can close the connection of the last file just as the next request goes out, or while it does. That is a failed try.

  When the answer to a POST or a PATCH is cut after its headers, there is no other try, because the server could do the same thing twice, such as make a second record. The part that came stays. GNU wget sends the request again.

- **`--waitretry=TIME`**\
  Pause for one second before the second try, two before the third, and so on, up to TIME. The default is 10.

- **`--retry-connrefused`**, **`--retry-on-host-error`**\
  Also try again when a server refuses the connection, or when its name has no address.

- **`--retry-on-http-error=LIST`**\
  Also try again after these HTTP statuses, as in 503,429.

- **`-w`**, **`--wait=TIME`**\
  Pause between files. `--random-wait` varies the pause from half to one and a half times TIME.

- **`--limit-rate=SIZE`**\
  Receive at most SIZE bytes a second on average, with suffixes as for `--quota`.

- **`-Q`**, **`--quota=SIZE`**\
  Start no further file for `-r` or `-i` after more than SIZE bytes of file data have arrived. The current file is completed, and URLs on the command line are always retrieved. The text of an error that `--content-on-error` saves does not count, as in GNU wget. The suffixes k, m, g, and t stand for powers of 1024. Use 0 or inf for no limit.

- **`-r`**, **`--recursive`**\
  Follow same-origin links to depth five and create directories under the server name. Scan href, src, and CSS `url()` references. An escape in a reference of a style sheet, such as "a\\20 b" or "a\\(b", is the character that it stands for, where GNU wget asks for a name with the backslash. A blank at the start or the end of a reference in quotes there does not count, where GNU wget asks for %20. A tag in the text of a script counts too, and a base holds for the links up to the next one. In a broken page, a tag ends where the next one starts, one without its end is none, and a value in quotes that has both a line break and \< or > is taken for one that lost its closing quote, so its tag is none either. Nor is one that ends right after an equals sign, as in `<img src=a alt=>`. When a link element has two href, only the first counts, and so it is with two style or srcset in any tag. All of this is as in GNU wget, but only the first 1 MiB of a tag can show that it is none, and a comment of that length without an end hides the rest of the page. After a redirect from HTTP to HTTPS on the same host, accept links to both. What came already is not asked for again, also when a redirect led to it. A reply without a media type counts as an HTML page. For FTP, walk listings in the form of ls `-l`, of Windows, or of OpenVMS, where a file goes by its name without a version, which is the newest one. Any other form, such as that of OS/400 or EPLF, is an error with status 8, where GNU wget finds no files. An entry whose name has a slash is left out.

  When a page shares its name with a directory, as /docs and /docs/intro do, store the page as docs/index.html. If the download already stored another page there, add the first free number, as in docs/index.html.1. This never replaces a file, so a later run stores that page under another number. Only pages of the current download move out of the way of a directory. Any other file there stays and is an error, where GNU wget can remove it.

- **`-l`**, **`--level=DEPTH`**\
  Follow links to DEPTH instead of five. Use 0 or inf for no limit.

- **`-np`**, **`--no-parent`**\
  Restrict recursive links to the starting directory and its descendants. End a directory URL with a slash. With `-p`, what a page needs comes from the other directories too.

- **`-p`**, **`--page-requisites`**\
  Also get the images, scripts, frames, icons, and style sheets that a page needs, and what its style sheets need, at any depth. Without `-r` follow no other links.

- **`-k`**, **`--convert-links`**\
  After the downloads, change the links in saved pages. A link to a saved file becomes a relative one, and any other becomes a whole URL. This includes the address that a form is sent to, which no download follows, and a link inside the page itself. The base of the page becomes empty. `--convert-file-only` changes only the name of the file in a link, and leaves the way to it alone. A later run with `-N` or `-m` gets each page again and changes its links anew, unless `-K` kept what came. GNU wget ends at a page that the server has no newer one of.

- **`-K`**, **`--backup-converted`**\
  With `-k`, keep each original as FILE.orig, which `-N` then compares with the server's. A suffix that `-E` added goes from this name, so the original of page.html is page.orig if the URL ends in page. GNU wget does this with `.html`, and drops the dot after `.css`.

  An original never replaces a file. If something has the name already, such as the original of an earlier run or a page.orig that is the user's, it gets the next one of page.html.orig, page.html.orig.1, and so on. A page that is the same as the last file with these names, and no older than that file, gets no other original. So the original of each version of a page stays until the user removes it, and that of the page is the last one, where GNU wget writes over the one file.

  `-N` goes by an original only if there is one file with these names and it is no newer than the page. With several of them nothing tells which one the page came from, so `-N` gets the page again without a look at its time. Remove those that are no longer needed to have it compared.

- **`-A`**, **`--accept=LIST`**, **`-R`**, **`--reject=LIST`**\
  Save only, or do not save, files that fit LIST. An entry is the end of a file name or, with \*, ?, or \[, a pattern for the whole name. A query is not a part of the name when links are chosen, but it is in the name of the saved file. So `-A.png` downloads `image.png?v=1` and then removes it, as GNU wget does. The number that tells two files of one name apart is no part of it, where GNU wget removes the second. An HTML page that does not fit is read for its links and not saved. A redirect to FTP can bring a file that does not fit, and it goes again. GNU wget writes it over a file of that name that is here already, and then removes that. A file that an FTP URL of `-r` names has to fit too, and GNU wget saves it in any case.

- **`-I`**, **`--include-directories=LIST`**, **`-X`**, **`--exclude-directories=LIST`**\
  Follow links only into, or not into, these directories and those below them. An entry with \*, ?, or \[ stands for directories at its own depth only.

- **`-H`**, **`--span-hosts`**\
  Follow links to other hosts, as their robots.txt files permit.

- **`-D`**, **`--domains=LIST`**, **`--exclude-domains=LIST`**\
  Follow links only to, or not to, these domains and the names below them. For other hosts this needs `-H`.

- **`-L`**, **`--relative`**\
  Follow only relative links that do not start with a slash.

- **`--accept-regex=REGEX`**, **`--reject-regex=REGEX`**\
  Follow only links whose whole URL matches, or does not match. `--regex-type=TYPE` tells whether REGEX is posix (the default) or pcre.

- **`--follow-tags=LIST`**, **`--ignore-tags=LIST`**\
  Take only the links of these HTML elements, or none of theirs.

- **`--ignore-case`**\
  Compare names and directories without their case.

- **`--strict-comments`**\
  End an HTML comment as SGML does, where each `--` starts or ends one inside \<! and >. Without it a comment ends at the first -->.

- **`--follow-ftp`**\
  Follow links from HTML pages to FTP servers, also those of other hosts, unless `-D` or another option rules them out. As in GNU wget, `-L` and `-np` do not: they are about the links that lead to other pages over HTTP.

- **`--delete-after`**\
  Remove each file once it is complete and its links are known. It has a name of its own until then, so a file that is here already stays. Only a file from an FTP server with `--backups` takes the name of the one here, which moves to FILE.1 in place of an older one, as in GNU wget. A list for `-i` from a server is read and not removed.

- **`-nd`**, **`--no-directories`**\
  Save all files in one directory, and number those with the same name.

- **`-x`**, **`--force-directories`**\
  Make directories for a single file too. A file with the same name is replaced and gets no number, as with `-r`. A file that this run writes itself, such as its log or its cookies, is not replaced: the download fails with status 3. GNU wget loses one of the two. Where files get numbers, such a download takes the next one.

- **`-nH`**, **`--no-host-directories`**\
  Do not start with a directory for the host.

- **`--cut-dirs=N`**\
  Leave out the first N directories of the path.

- **`-m`**, **`--mirror`**\
  Recurse with timestamping, remove the depth limit, and keep FTP listings. A later `-l` sets a limit again.

- **`--spider`**\
  Test availability without writing files. An FTP server is asked for the listing of the directory. HTTP uses HEAD for a single resource and retrieves documents when following links, under names in `.tmp` that do not stay. When HEAD gets status 500 or 501, GET is the next try, so with `-t1` such a reply ends the run with status 4. When no file is in the way, the messages leave `.tmp` out of the name of a robots.txt file, and GNU wget writes there, over a file that has the name by `-E` or `--content-disposition`. The file of `-O` is left alone, where GNU wget empties it. With `-r`, a page for `-i` from a server stays as NAME.tmp.tmp. Without `-r` such a list is not retrieved, so its URLs are not tested. With `-O` they are not tested either, because the list is not kept.

- **`--no-passive-ftp`**\
  Let the FTP server open the data connection.

- **`--no-glob`**\
  Take \*, ?, and \[ in an FTP file name as they are. Otherwise they stand for the files of the directory that match. A question mark is a part of the name in a URL of FTP, which has no query.

- **`--no-remove-listing`**\
  Keep the listing of each FTP directory as `.listing`.

- **`--preserve-permissions`**\
  Give files the permissions that they have on the FTP server. A single file takes a listing of its directory for this, and gets its time from there too. Without the listing it is not retrieved. A file that `-nc` keeps takes none, where GNU wget asks for it first.

- **`--no-retr-symlinks`**\
  Make the symbolic links that a listing of an FTP server has, in a recursive run or for a pattern, and do not get what they lead to. A server can name any file of this system in one, so take care with what opens them later. This program never writes through them. A link does not take the place of a file that this run writes itself, which is the output of `-O`, a log, cookies, the known hosts of HSTS, or an archive. The run goes on without it, and ends with status 3. The same holds for the directories on the way to such a file, also when nothing is there yet, and for the name of a backup that `--backups` would make. GNU wget loses the output then, or writes it where the server says. With `--backups` an older file of that name gets a number first, where GNU wget loses it too. Neither `--spider` nor `--delete-after` makes any.

- **`--retr-symlinks`**\
  Get the files that links on an FTP server lead to, which is how a run begins.

- **`--ftps-implicit`**\
  For an ftps:// URL, begin with TLS at once, on port 990 unless the URL has another. Otherwise the connection goes to port 21 and asks for TLS with AUTH TLS (RFC 4217) before the login.

- **`--no-ftps-resume-ssl`**\
  Start a new TLS session for each data connection. By default it goes on with that of the control connection, which many servers insist on.

- **`--ftps-clear-data-connection`**\
  Have TLS for the commands only. Files and listings travel in clear text.

- **`--ftps-fallback-to-ftp`**\
  Go on without TLS when the server refuses AUTH TLS. The login travels in clear text then, and anyone on the way can bring this about. Without this option the run ends with status 1.

  Certificates get the checks that HTTPS has, with the same options. In the page that a directory becomes, links keep ftps://, where GNU wget writes `ftp://`. Bytes that arrive between the reply to AUTH TLS and the start of TLS end the connection, because anyone can have sent them.

- **`--https-only`**\
  In a recursive run, follow only links with HTTPS. Those with FTPS do not count.

- **`--hsts-file=FILE`**\
  Keep the hosts that ask for HTTPS (RFC 6797) in FILE, not in `~/.wget-hsts`. Its head names Wget (Wonderland), and GNU wget reads it too. A request to such a host goes out with HTTPS even when its URL has HTTP. A file that everyone can write is not used. At the end, what this run learned is added to the file as it is then, in a new file that takes the place of the old one. Runs that end together wait for each other, so none loses what another learned, where GNU wget can. If writing fails, the old file stays, and there is a message. There is none when the directory of FILE is missing, as in GNU wget. Nothing is kept then, so make the directory first. `--no-hsts` neither reads nor writes one.

- **`--ca-certificate=FILE`**\
  Trust the certificate authorities in FILE, and no others, where GNU wget trusts those of the system too. The certificate of a server is not one, where GNU wget accepts it. A FILE without an authority brings a message, and leaves those of the system.

- **`--ca-directory=DIR`**\
  Trust those in the files of DIR, and those of `--ca-certificate`, and no others. If there is none at all, as in an empty or a missing DIR, no server passes, and the run ends with status 5.

- **`--crl-file=FILE`**\
  Refuse a certificate that one of the revocation lists in FILE has. They have to be in PEM. This goes for the certificates of authorities in the chain too. As in GNU wget, an old list still counts, a certificate whose issuer has no list there passes, and the signature of a list is not checked, so get FILE from a source you trust. A FILE without a list, or with one in DER, ends the run with status 1.

- **`--certificate=FILE`**, **`--private-key=FILE`**\
  Show the certificate in the first file to a server that asks for one, and prove it with the key in the second. One file can hold both. Keys can be RSA of 2048 to 8192 bits, or EC on P-256, P-384, P-521, or a brainpool curve of 256, 384, or 512 bits, or Ed25519 or Ed448, without a password. If they cannot be used, the download fails.

- **`--certificate-type=TYPE`**, **`--private-key-type=TYPE`**\
  PEM (the default) or DER.

- **`--pinnedpubkey=KEY`**\
  Accept only a server with this public key. KEY is a file with the key, in PEM or DER, or sha256// and the hash of the key in base64. Several hashes have semicolons between them. With another key the run sends no request and ends with status 5. The certificate still has to pass its checks, unless `--no-check-certificate` is given.

- **`--ciphers=STRING`**\
  Limit the ciphers, the versions of TLS, and the groups with a priority string of GnuTLS, such as `SECURE128:-VERS-TLS1.3`. It wins over `--secure-protocol`. Names of what this program does not have take nothing in, and a string that leaves nothing ends the download with status 4. NORMAL has the ciphers and key exchanges under [Limits](#limits) and all fields of RFC 7919, but no key exchange with ML-KEM, which GnuTLS has no name for here. PFS takes the RSA key exchange away. +SHA256 and +SHA384 add the CBC suites with those hashes.

  What is weak or little examined is not in NORMAL or in a word for a whole kind, and needs its own name: +VERS-TLS1.1 and +VERS-TLS1.0, which also allow the versions in between, +CAMELLIA-256-CBC and +CAMELLIA-128-CBC, and with a short tag +AES-256-CCM-8 and +AES-128-CCM-8.

  With TLS 1.2, %FORCE\_SESSION\_HASH ends the download with status 4 if the server has no extended master secret (RFC 7627), and %FORCE\_ETM does if it picks a CBC suite without encrypt-then-MAC (RFC 7366). With %NO\_ETM beside it no CBC suite is left. The marks that are only there for old servers, or that make a check weaker, change nothing.

- **`--secure-protocol=NAME`**\
  With `TLSv1_3`, use nothing older. The names auto, PFS, and `TLSv1_2` allow TLS 1.2 and 1.3, and SSLv2 and SSLv3 are refused. `TLSv1_1` also allows TLS 1.1, and TLSv1 allows 1.0 too. Both versions are weak: their signatures rest on MD5 and SHA-1, and RFC 8996 forbids them. Use them only for a server that no one can update, on a network that you trust. PFS does without the RSA key exchange, where whoever learns the key of the server later can read what was recorded.

  The variable SSLKEYLOGFILE can name a file that gets the secrets of each connection, in the lines of RFC 9850, for a program that shows what someone recorded on the network. The lines go to the end of the file. Whoever reads it can read those connections, so a new one is for its owner alone, where GNU wget leaves that to umask(1). Nothing tells that it cannot be written.

- **`--no-check-certificate`**\
  Go on, with a warning for each fault, when no authority vouches for the certificate, it is out of date, or it is for another name. The connection remains encrypted, but an impostor can supply the file. Without this option, HTTPS requires a valid certificate and trusted roots, which are those in `/etc/ssl/certs/ca-certificates.crt`, or without any there those in all files of `/etc/ssl/certs`. When that directory is absent, Breenix uses its bundled roots. On macOS the system decides instead, with its own roots and those that its owner added, and the certificate must pass the checks here as well.

- **`--warc-file=NAME`**\
  Also write each request and each reply, as it came, to the archive NAME.warc.gz (WARC 1.0, ISO 28500), with files that came over FTP, the arguments, and the messages of the run. The archive replaces a file of that name. It cannot go with `--spider`, and it turns off `-c`, `-N`, `-nc`, and `--start-pos`. When the archive cannot be written, the run ends with status 3. A request goes in with its login and its cookies, and the arguments with any password in them, so give an archive to others with care.

- **`--no-warc-compression`**\
  Write NAME.warc, without gzip.

- **`--warc-header=NAME: VALUE`**\
  Add this field to the record that describes the archive.

- **`--warc-max-size=SIZE`**\
  Begin another file, with a number in its name, after SIZE bytes. The last records are in NAME-meta.warc.gz.

- **`--warc-cdx`**\
  Write an index of the replies to NAME.cdx.

- **`--warc-dedup=FILE`**\
  Read the index FILE of an earlier archive, and note a body that it has as a repetition instead of storing it again.

- **`--no-warc-digests`**, **`--no-warc-keep-log`**\
  Leave out the SHA-1 digests, or the messages of the run. With the messages in the archive the progress shows as dots, on a terminal too.

- **`--warc-tempdir=DIR`**\
  Keep a body in DIR while it arrives. Its file there has no name.

## Logins

A login can be part of a URL, as in `http://user:password@host/`, or come from the options below. The URL wins, for the name and the password separately. Percent-encode special characters in a URL login. Other users can see arguments in a process list, so prefer `-i` for a URL with a password.

For HTTP and HTTPS, answer a challenge with NTLM when the server offers it, then with Digest (MD5, SHA-256, or SHA-512-256), and otherwise with Basic. Nothing is sent before the server asks. Later requests to that server then include the login. Only the scheme, host, and port of the URL given by the user receive it, and HTTPS on the same host when a redirect from HTTP leads there. A redirect to another one continues without it, and a redirect or link that contains a login is refused. An FTP server that a redirect or a link names gets the login of `~/.netrc` or an anonymous one, never that of the options. When `-i` reads its list from a server, only URLs with the scheme, host, and port of the list get the login of the options, and an Authorization or Cookie field of `--header`. GNU wget sends these to all of them.

NTLM is for old servers of Windows. The user can be *DOMAIN\\USER* or `DOMAIN/USER`. It takes two more requests, with the body of a POST or PUT in each. All three go over one connection, which then belongs to that user at that server. Later requests of the same login share it without a field. The answer has version 2 when the server allows that, and version 1 otherwise. GNU wget always sends version 1, and fails with a name or password outside ASCII and with a server that asks again on the same connection. NTLM protects a password poorly: whoever records the exchange can try passwords against it. A proxy gets Basic alone.

Basic and FTP send the password in clear text unless the URL uses HTTPS or FTPS. A proxy that `ftps_proxy` names fetches an ftps:// URL itself, so the login and the file go to it and come from it in clear text. A server without a login here gets that of `~/.netrc`, unless `--no-netrc` is given, and so does a name without a password. In that file, quotes hold a word with spaces, a backslash takes the next character as it is, a word that starts with # starts a comment, and only FTP uses the entry *default*.

## Exit status

- **`0`**\
  All downloads succeeded. A quota that ends a recursive download is a success.

- **`1`**\
  A quota left URLs of the input file unread, a URL or a line of a list is invalid, `-r` has an unsuitable output file, options exclude each other, or `-nc` found the file of `-O`.

- **`2`**\
  An option or a setting is invalid.

- **`3`**\
  A local file cannot be read or written.

- **`4`**\
  The network or the start of TLS failed, or the last try ended with a status of `--retry-on-http-error`. A malformed first line of a reply counts as such a failure too. When the connection ends in that line, after the status, GNU wget takes the reply, writes an empty file, and ends with 0. So does a reply in chunks that ends before the last one, which GNU wget can take for the whole file. The answer to a POST or a PATCH that is cut after its headers fails at once, whatever `--tries` says.

- **`5`**\
  The certificate of the server was refused, or the one to show is unusable.

- **`6`**\
  The server requires a login, or refused the one given.

- **`7`**\
  A reply broke the protocol in its header or its chunks. GNU wget takes some of these replies, and tries others again.

- **`8`**\
  The server reported an error.

After several errors, the status is the lowest of their numbers, but 1 only if there is no other.

## Environment

- **`LC_ALL`**, **`LC_MESSAGES`**, **`LANG`**, **`LANGUAGE`**\
  The first of `LC_ALL`, `LC_MESSAGES`, and LANG that is not empty names the language of messages and of `--help`. LANGUAGE can then name several, as in de:fr, and they are tried in turn. Messages are in English in C, POSIX, C.UTF-8, and English, and where no translation is installed. `--version` and this page are always in English.

## Limits

File data streams to the destination. Each URL and request target can hold 8192 bytes. HTTP headers and trailers each have a 64 KiB budget. A redirect from HTTPS to HTTP is followed, as in GNU wget, without the login and the cookies that are for HTTPS only. A connection that holds bytes past the end of a reply serves no other file.

Recursion has no limit on URLs, links, or the size of a page or FTP listing. It keeps every URL it has found in memory. Use `--quota` and `--level` to bound a download from a site that generates endless pages. A listing line can hold 16 KiB, and a robots.txt file 512 KiB.

HTTPS uses TLS 1.3 or 1.2 with AES-128-GCM, AES-256-GCM, ChaCha20-Poly1305, or AES-128-CCM, and in TLS 1.2 also AES-256-CCM and AES in CBC mode. TLS 1.1 and 1.0 are there for a user who names them: a server that has nothing newer ends the download with status 4, unless `--secure-protocol` or `--ciphers` names its version. That is a choice, and will stay. The key exchange is X25519MLKEM768, X25519, P-256, X448, P-384, P-521, ffdhe2048, or ffdhe3072, without the first and the last two in TLS 1.2. There a server can also choose a finite field of 2048 bits or more, or take a secret that its RSA key opens. It renegotiates nothing. In TLS 1.3 a server can request one retry with a cookie.

The handshake accepts up to 1 MiB and twelve certificates. The trust store reader considers up to 4096 entries, 8 MiB, and 2048 roots. Names must match a DNS or IP subject alternative name. RSA keys need 2048 to 16384 bits and an odd exponent from 3 on, which has at most 64 bits in a key of more than 4096 bits. Signatures in the chain need SHA-256 or better. A certificate that limits the use of its key has to allow signatures. For the RSA key exchange, key encipherment or key agreement is enough too. Unsupported critical extensions and unsupported constraints prevent trust. There is no online revocation check.

A string of `--ciphers` that wants stricter checks of certificates, as SECURE192, SECURE256, and SUITEB128 do, ends one with TLS too. Its words for Camellia in GCM mode and for SHA-1 and SHA-224 signatures take nothing in. `--dns-servers` and `--bind-dns-address` are unknown, as in builds of GNU wget without them.

The options for FTP over TLS are only about ftps:// URLs. An ftp:// URL goes over plain FTP with them too, the login included, as in GNU wget.

A name of a host with a character that no name can have is an error here, where GNU wget looks up the name as it is. So is one where a character that joins letters, such as U+200D, has none to join. GNU wget leaves that character out, and then asks for ‘ss’ in the place of ‘ß’. The names for `--domains` do not become those of DNS, as in GNU wget.

A file over FTP that ends before the size that the server gave is asked for again, and the run ends with status 4 if the rest never comes. GNU wget keeps the short file, and calls it a success. A file that is here already stays as it is until the first bytes of the new one arrive. One that `-nc` keeps does not get the time that the server has for it, and `--spider` finds a file in the first directory of a server too. A listing in a form that is not known, such as that of OS/400 or of EPLF, gives a page without links, and status 0, as in GNU wget. With `-r` or a pattern such as `*.txt` the status is 8, because the files that you want can be there. GNU wget gives status 0 for the pattern, and no file. It gives status 8 for an empty directory with `-r` too, where it is 0 here.

A file that a listing has and that the server does not send gives a run with `-r` or a pattern status 8, unless it is a link that leads nowhere. GNU wget calls that a success. The login of an FTP URL goes to the proxy that fetches it.

There is no login with Negotiate. A server that offers nothing that is known here gets no answer, and the run ends with status 6, as in GNU wget.

`--random-file`, `--egd-file`, and `--keep-badhash` change nothing in Debian's build of GNU wget either.

A server that asks for the certificate of `--certificate` sees it before its own is checked, as with GNU wget. One that is refused then gets no request.

The log is that of GNU wget 1.25.0, with these differences. With `-d` its head names Wget VERSION (Wonderland), and it leaves out the notes of GNU wget about its own workings, such as its sockets. It hides the password of a URL or an option, also where a request has it for a proxy or for a login with Basic, and the page that an FTP directory becomes leaves the login out. Control characters from a server show as escapes, such as \\033, and so does a byte outside UTF-8 in the name of a file. That is so with `-d` too, where GNU wget sends them to the terminal.

A download over FTP that goes on from a part of a file, and whose size the server does not give, shows no percentage. An address that has not answered when the next one starts gets the words "no answer yet." A Digest answer has its fields in another order. A `-k` run with `-K` does not touch a page that an earlier run converted and that is still current.

A URL in quotes in a refresh has no quotes, and a number such as \&#233; in a link is its character. In `url(&quot;a&quot;)` in a style attribute, the quotes count as a part of the name, so the request is for %22a%22. GNU wget asks for \&quot;a\&quot;, and a browser for a. In a tag in the text of a script or a style element, a converted link gets no quotes that it did not have, and one that has more than the plain characters of a URL stays as it is, as in `"<a href='" + base + "'>"`. GNU wget changes both, and can so end a string of the script. A script element that ends in its own tag, as `<script src="a.js"/>` does in XHTML, has no such text. An attribute without a value, whose name counts as a link, also stays as it is, and where a tag is inside a `url()` only the outer link changes. GNU wget damages such pages. A converted link has %XX for each byte that a URL cannot have, and keeps its fragment in a style sheet. An apostrophe in it is escaped in an attribute between apostrophes, which it ends in a page that GNU wget converted. In CSS it also has %XX for quotes, parentheses, and angle brackets, and a fragment alone stays as it is, as it is one of the document that has the style.

A run that finds a file current or complete still follows the links in it, and a page whose name turns out to be that of a directory keeps its place as index.html there. With `-O` a robots.txt file still counts. A page that /robots.txt leads to is saved under its own name too, where a link to it opens robots.txt after GNU wget.

A symbolic link in the place of a new file is refused unless `--unlink` is given, except for the file of `-O` and one from an FTP server.

Of the rules of a robots.txt file that fit a path, the longest counts, as RFC 9309 asks, and not the first, and # starts a comment anywhere. The rules say nothing about a query, and \* stands for more only at the end of one. Cookies go by RFC 6265, but for the path of one that names none: that is the directory of the URL with the slash at its end, as in GNU wget, so such a cookie from /a/set goes to /a/b and not to /a. One for /a goes to /a/b and not to /ab, where GNU wget sends it too. A server can set one for another path than that of the request, only HTTPS or this machine can set one that is for HTTPS only, one that GNU wget calls a syntax error can count here, and the cookie of a shared domain itself goes back to that host alone.

An archive differs from that of GNU wget 1.25.0 in these ways. Its first record names Wget/VERSION (Wonderland) as the software. Its URLs leave the login out. The record of a request still has all that was sent, and that of the arguments all that was typed, so both can hold a password, as with GNU wget. The record of a repetition has the digest of what it holds. The record of the arguments has no other text after them, and with `--no-warc-digests` no record has a field for a digest.

## References

RFC 3492, RFC 4217, RFC 5246, RFC 5280, RFC 5890, RFC 6265, RFC 6797, RFC 7616, RFC 7617, RFC 8305, RFC 8446, RFC 9110, RFC 9112, RFC 9309, RFC 9850, and MS-NLMP.

## Related

[ftp(1)](ftp.md)

[Manual page](../../userland/man/pages/man1/wget.1) · [All commands](README.md)
