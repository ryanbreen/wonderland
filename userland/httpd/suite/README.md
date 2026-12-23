# httpd cases

The daily options are `-i -h -c -p -u -d -e`. The interface is BusyBox's httpd, as its help and output show it,
[RFC 9110](https://www.rfc-editor.org/rfc/rfc9110),
[RFC 9112](https://www.rfc-editor.org/rfc/rfc9112), and
[RFC 3875](https://www.rfc-editor.org/rfc/rfc3875).

The reference is BusyBox 1.37.0, the official static build in the pinned image
(`tools/bcapture/linux.Dockerfile`), run only as a black box.

The cases run `-i`, as inetd does, with the request as standard input. Only
the reply of a program has no Date field, so they cover the programs: status
lines, a body, the environment with a login, a directory without an index,
and a configured interpreter. The others cover `-d`, `-e`, and the errors
before httpd serves. bcapture and breplay let these scripts run.

Every case sets `BTEST_ROOT` and `BTEST_UNPRIVILEGED`, so btest and breplay
run it as an ordinary account, as bcapture runs the reference, and the suite
is never mixed. The usage cases are manual, because bcapture records no usage
text, and `golden/ORACLE` says what the reference did for each.

## Exceptions

A wrong use prints Wonderland's short message where BusyBox prints its usage,
with the same status 1. An operand is an error, and BusyBox passes over it.

httpd differs from the reference where that is safer or follows the RFCs:

- A reply to HEAD has no body, and a part of a file keeps the file's type.
- A program's input ends at Content-Length. The reference can give it more.
- The header fields Proxy and Authorization, and names with an underscore, are
  not in a program's environment.
- Password paths match in upper and lower case alike.
- An address in the configuration, or a directory's httpd.conf, that can't be
  read denies the request.
- A change of user drops every other group, and a failed one ends httpd.
- A configured server that doesn't answer gets the client the error 502.

Links are followed, as the reference follows them. Its documentation refuses
none.

## Host tests

`cargo test -p httpd` runs httpd on loopback, at a port the kernel picks:
the header, tags, ranges, and gzip; paths that try to leave the root, plain,
encoded, and through cgi-bin; hidden files; passwords as text and as hashes;
the rules of a directory, and rules that can't be read; the programs'
environment, with shell characters in the query; and a proxy.
