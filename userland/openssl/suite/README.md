# openssl cases

The reference is OpenSSL 3.5.10 from Debian 13
([openssl(1ssl)](https://docs.openssl.org/3.5/man1/openssl/)). The cases read keys, certificates,
requests, lists, and packages of our own, which Debian's command made for them. `fixtures/pki.json`
holds them all: an authority, one below it, servers, and people, with RSA, P-256, P-384, Ed25519,
and X25519 keys. None of them is used anywhere else, and the password is `secret`.
`fixtures/files.json` has some of them again, next to files that were there before a command writes to
them, a link, two authorities of one name, and an authority that asks for a policy. The rest is one
fixture for each kind of work, again of our own and made with Debian's command:

| Fixture | What is in it |
| --- | --- |
| `data.json`, `text.json` | A text, its digests, signatures, and sealed forms |
| `office.json` | An authority of `ca` with its settings, its list, and requests |
| `mail.json` | Signed and sealed messages, and the people who wrote them and read them |
| `box.json` | PKCS #7 with certificates, lists, and damage |
| `status.json` | OCSP requests and answers, the list they come from, and answers with something wrong |
| `stamps.json` | An authority for times, its settings, requests, and answers |
| `groups.json`, `kem.json`, `quantum.json` | Keys of DH and DSA, X448, RSA, ML-KEM, ML-DSA, and SLH-DSA |
| `folder.json` | Folders of certificates and lists, with links that are right, old, and dead |
| `whole.json`, `few.json` | Certificates with Ed25519, Ed448, X25519, and ML-DSA, messages that they signed, and one whose own signature is wrong |
| `pss.json`, `sm2.json` | Keys for RSA-PSS alone and for SM2, their certificates, and signatures |
| `session.json` | Sessions of TLS 1.2 and 1.3, one of them with a certificate that is not trusted |
| `srp.json` | Files with verifiers of passwords, and their settings |
| `cmp.json`, `cmpfiles.json` | An authority for `cmp` with its settings, and the messages of several transactions with Debian's command on both sides |
| `unfit.json` | Parameters that make no group, a digest that is too short for its name, and a file with the name of a link |

| Cases | What they hold |
| --- | --- |
| `rsa-*`, `ec-*`, `ed-*`, `x25519-*`, `pkey-*`, `pkcs8-*`, `locked-*`, `key-*` | Keys as text, in PEM and in DER, in their old and new forms, with a password and without |
| `genrsa-*`, `genpkey-*`, `ecparam-*`, `gendsa-*` | Mistakes in making a key, and the names of curves |
| `dhparam-*`, `dsaparam-*`, `dsa-*`, `pkeyparam-*` | The numbers behind keys of DH and DSA, and those keys |
| `ca-*`, `spkac-*` | An authority with a list of what it signed: certificates, revocations, and lists of them |
| `cms-*`, `smime-*` | Signed, sealed, and packed messages, written, read, and refused |
| `pkcs7-*`, `crl2pkcs7-*`, `nseq-*` | Certificates and lists in one file |
| `ocsp-*` | Requests and answers about whether a certificate still counts, as a client and as a server with files |
| `ts-*` | Requests for a time, answers, and the check of them |
| `rehash*`, `storeutl-*` | The links by hash of a folder, and what a file or a folder holds |
| `x509-*` | What a certificate says, the forms of names and dates, its hosts and its end, and certificates made from requests |
| `req-*` | Requests, certificates that sign themselves, the settings file, and the questions at the terminal |
| `verify-*`, `crl-*` | Chains, and each reason to refuse one, and lists of revoked certificates |
| `p12-*` | Packages with a key and its certificates, of today and of old |
| `dgst-*`, `sha256-*`, `rmd160`, `mac-*`, `kdf-*` | Digests, their forms, codes with a key, and keys from passwords and secrets |
| `pkeyutl-*`, `rsautl-*` | Signatures, sealing, shared secrets, and wrapped keys, with keys against quantum computers among them |
| `rand-*`, `base64-*`, `enc-*`, `passwd-*`, `prime*` | Everything else that takes bytes, with files that the reference sealed |
| `version*`, `info-*`, `list-*`, `ciphers-*` | What the program has |
| `speed-*` | One round of each measure, and its mistakes |
| `asn1-*` | DER as a tree, damaged DER, and DER from a text |
| `file-*` | What is in an output file after a command that succeeds, and after one that fails, and its mode |
| `read-*`, `password-*` | A hyphen for standard input, input that stays open, and passwords from files |
| `next-*` | A block that is damaged, or that the password does not open, ahead of one that holds |
| `last-*`, `names-*` | Options that exclude each other, and several names of ciphers and digests |
| `trust-*` | Which authorities count |
| `pss-*`, `sm2-*` | Keys for RSA-PSS alone with their limits, and keys, certificates, signatures, and sealed text of SM2 |
| `sess-*` | What a file with a session says |
| `whole-*`, `check-itself*` | Messages by keys other than RSA and EC, and the signature of a root |
| `srp-*` | The file of verifiers: names that come, change, and go |
| `cmp-*` | Asking for certificates, keys, revocations, and lists, each with the server in the same program or with messages from files, and what is refused |
| `engine*`, `errstr*`, `fips-*`, `skeyutl*` | The commands around modules, with nothing loaded, and the numbers of errors |
| `nothing`, `help*`, `unknown-*`, `not-built`, `speed` | Mistakes, and what is not here |

Signatures with fixed bytes are RSA with PKCS #1 v1.5, Ed25519, and those of ML-DSA and SLH-DSA that
are asked for without chance. For what is random (new keys, ECDSA, PSS, salts, and serial numbers) the cases hold what does not change, such as a signature of
the reference that is checked here.

232 cases are written by hand, and `golden/ORACLE` gives the reason for each. Most are failures:
the reference ends them with lines that name a thread and a place in its source, which are left out.
The others are lists where the reference has more digests, ciphers, and curves, its version, a
damaged Base64 text, which is a mistake here, and rules of our own: an output file keeps its old content
when a command fails, a hyphen is standard input everywhere, an authority that asks for a policy is
refused, and so are parameters for DH that make no group and a digest of the wrong length in a time stamp.

The terminal of macOS shows the key that ends the input, so `hosts.tsv` gives `read-passwd-lines` a
screen of its own there.

What is random was also compared in both directions in a container: Debian's command read and checked
the messages, stamps, answers, keys, and signatures that ours made, and ours read and checked those of
Debian's.

`s_client` and `s_server` have no cases, because a case has no other machine. They were compared
with the reference in both directions in a container of its own, with a web server, with a mail
server for STARTTLS, with a peer that says nothing, and on a terminal.
