<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rsync-ssl.1. Do not edit it by hand. -->

# rsync-ssl

Copy files to and from an rsync daemon behind TLS.

Compared with **rsync 3.5.0**, the version in Debian 13, in 2 of its [5 test cases](../../userland/rsync-ssl/suite).

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

See which modules a daemon has:

```sh
rsync-ssl files.example.com::
```

Copy a module from a server with an authority of its own:

```
RSYNC_SSL_CA_CERT=ours.pem \
    rsync-ssl -a files.example.com::photos/ photos/
```

Answer for a daemon on the same computer:

```sh
socat OPENSSL-LISTEN:874,fork,reuseaddr,cert=server.pem,verify=0 \
    TCP:127.0.0.1:873
```

## Usage

```
rsync-ssl [--type=TYPE] argument ...
```

Run [rsync(1)](rsync.md) with the given arguments, and carry its connection in TLS. One of the arguments has to name a daemon, as in *host*::*module* or `rsync://host/module`.

The port is 874 unless `--port`, the URL, or `RSYNC_SSL_PORT` has another. The daemon itself knows no TLS, so a proxy such as `teapot` or [socat(1)](socat.md) answers there and passes the connection on to the daemon.

The certificate of the server has to be good, for the name of the host, and from an authority that the system trusts, or from one in `RSYNC_SSL_CA_CERT`.

## Options

- **`--type=TYPE`**\
  `openssl`, `gnutls`, or `stunnel`. It has to be the first argument. All of them mean the TLS of this command, which starts no other program for it. With `stunnel`, `RSYNC_SSL_CA_CERT` has to be set.

- **`--help`**\
  Show a summary, if it is the first argument.

- **`--version`**\
  Show the version, if it is the first argument.

Every other argument goes to `rsync`.

## Environment

- **`RSYNC_SSL_TYPE`**\
  What `--type` says otherwise.

- **`RSYNC_SSL_PORT`**\
  The port when nothing else names one.

- **`RSYNC_SSL_CA_CERT`**\
  A file with the certificates of the authorities to trust, in place of the system's. An empty value takes any server, so the connection is encrypted and nobody knows with whom.

- **`RSYNC_SSL_CERT`**, **`RSYNC_SSL_KEY`**\
  A file with a certificate to show to the server, and one with its private key. Without the second, the key is in the first. A key with a password asks for it on the terminal.

- **`RSYNC_SSL_SKIP_HOSTNAME_CHECK`**\
  With the value 1, a good certificate for another name will do.

- **`RSYNC_SSL_ALLOW_INSECURE_STUNNEL`**\
  With the value 1, the type `stunnel` needs no `RSYNC_SSL_CA_CERT`, and takes any server without it.

## Exit status

- **`1`**\
  The arguments are wrong, or none of them names a daemon.

- **`126`**, **`127`**\
  `rsync` cannot be started, or is not there.

Otherwise it is that of `rsync`. A server that is not to be trusted, or that is not there, gives 5. When the connection ends before TLS says so, which someone in between can also do, that is an error, too. So is a server that does nothing for a minute once rsync has ended.

## Notes

It gives itself to `rsync` as the remote shell, so an `-e` among the arguments puts another one in its place, and no TLS. The versions are TLS 1.2 and 1.3.

## Related

[rsync(1)](rsync.md), [socat(1)](socat.md)

[Manual page](../../userland/man/pages/man1/rsync-ssl.1) · [All commands](README.md)
