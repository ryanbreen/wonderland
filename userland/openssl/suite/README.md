# openssl cases

The reference is OpenSSL 3.5.10 from Debian 13
([openssl(1ssl)](https://docs.openssl.org/3.5/man1/openssl/)). The cases read keys, certificates,
requests, lists, and packages of our own, which Debian's command made for them. `fixtures/pki.json`
holds them all: an authority, one below it, servers, and people, with RSA, P-256, P-384, Ed25519,
and X25519 keys. None of them is used anywhere else, and the password is `secret`.

| Cases | What they hold |
| --- | --- |
| `rsa-*`, `ec-*`, `ed-*`, `x25519-*`, `pkey-*`, `pkcs8-*`, `locked-*`, `key-*` | Keys as text, in PEM and in DER, in their old and new forms, with a password and without |
| `genrsa-*`, `genpkey-*`, `ecparam-*` | Mistakes in making a key, and the names of curves |
| `x509-*` | What a certificate says, the forms of names and dates, its hosts and its end, and certificates made from requests |
| `req-*` | Requests, certificates that sign themselves, the settings file, and the questions at the terminal |
| `verify-*`, `crl-*` | Chains, and each reason to refuse one, and lists of revoked certificates |
| `p12-*` | Packages with a key and its certificates, of today and of old |
| `dgst-*`, `sha256-*`, `pkeyutl-*` | Digests, their forms, HMAC, and signatures |
| `rand-*`, `base64-*`, `enc-*`, `passwd-*`, `prime*` | Everything else that takes bytes, with files that the reference sealed |
| `version*`, `list-*`, `ciphers-*` | What the program has |
| `asn1-*` | DER as a tree, damaged DER, and DER from a text |
| `nothing`, `help`, `unknown-*`, `not-built`, `speed` | Mistakes, and what is not here |

Signatures with fixed bytes are RSA with PKCS #1 v1.5 and Ed25519. For what is random (new keys,
ECDSA, PSS, salts, and serial numbers) the cases hold what does not change, such as a signature of
the reference that is checked here.

Forty cases are written by hand, and `golden/ORACLE` gives the reason for each. Most are failures:
the reference ends them with lines that name a thread and a place in its source, which are left out.
The others are lists where the reference has more digests, ciphers, and curves, its version, and a
damaged Base64 text, which is a mistake here.

`s_client` and `s_server` have no cases, because a case has no other machine. They were compared
with the reference in both directions in a container of its own, with a web server, and with a mail
server for STARTTLS.
