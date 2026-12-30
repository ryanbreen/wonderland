<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/openssl.1. Do not edit it by hand. -->

# openssl

Make, show, and check keys and certificates, and try servers with TLS.

Compared with **OpenSSL 3.5.10**, the version in Debian 13, in all of its [262 test cases](../../userland/openssl/suite).

> [!NOTE]
> **What's missing:** `ca`, `cms`, `ocsp`, `pkcs7`, `smime`, `speed`, `ts`, and some others. Keys for DH and DSA, and those against quantum computers. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Commands](#commands) · [Configuration](#configuration) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files-1) · [Limits](#limits) · [Related](#related)

## Examples

Make a key and a certificate that signs itself, for trying a web server on this machine.

```sh
openssl req -x509 -newkey rsa:2048 -noenc -days 365 -keyout key.pem -out cert.pem \
    -subj /CN=localhost -addext subjectAltName=DNS:localhost,IP:127.0.0.1
curl --cacert cert.pem https://localhost/
```

Ask an authority for a certificate.

```sh
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out key.pem
openssl req -new -key key.pem -out request.pem -subj /CN=www.example.com
```

See what a certificate says, and whether it ends within 30 days.

```sh
openssl x509 -in cert.pem -noout -text
openssl x509 -in cert.pem -noout -checkend 2592000
```

See when the certificate of a server ends, and whether anyone trusts it.

```sh
openssl s_client -connect www.example.com:443 </dev/null | openssl x509 -noout -dates
openssl s_client -brief -verify_return_error -connect www.example.com:443 </dev/null
```

Be an authority of your own, and sign the request of a server.

```sh
openssl req -x509 -newkey rsa:3072 -days 3650 -keyout ca.key -out ca.pem -subj "/CN=My authority" \
    -addext basicConstraints=critical,CA:TRUE
openssl x509 -req -in request.pem -CA ca.pem -CAkey ca.key -days 365 -out cert.pem \
    -copy_extensions copy
openssl verify -CAfile ca.pem cert.pem
```

Take a key and its certificates to a machine that wants them in one file, and back.

```sh
openssl pkcs12 -export -inkey key.pem -in cert.pem -out site.p12
openssl pkcs12 -in site.p12 -noenc -out site.pem
```

Lock a file with a password, and open it.

```sh
openssl enc -aes-256-cbc -pbkdf2 -in notes.txt -out notes.enc
openssl enc -d -aes-256-cbc -pbkdf2 -in notes.enc
```

Sign a file, and check that.

```sh
openssl dgst -sha256 -sign key.pem -out notes.sig notes.txt
openssl pkey -in key.pem -pubout -out public.pem
openssl dgst -sha256 -verify public.pem -signature notes.sig notes.txt
```

Make a random password, and the line of a web server's list of users.

```sh
openssl rand -base64 24
openssl passwd -apr1
```

## Usage

```
openssl command [options] [argument]...
```

Each task has a command of its own, such as `openssl req` for a certificate. The name of a digest or of a cipher is a command too: `openssl sha256` is `openssl dgst -sha256`, and `openssl aes-256-cbc` is `openssl enc -aes-256-cbc`. `openssl help` lists all of them, and `-help` after the name of a command its options.

Keys are RSA of 1024 to 8192 bits, on the curves P-256, P-384, P-521, and brainpool (256, 384, and 512 bits, r1), Ed25519, Ed448, and X25519.

### Files

A file in PEM has Base64 between a BEGIN and an END line, and one in DER the bytes alone. What is read can be either, as long as no option names a format. A file can have several blocks of PEM: a command takes the first one of the kind that it wants, and reads no further than its END line. A certificate, a key, or a list of revoked ones that is damaged is passed over, and so is a key that the password does not open. Of requests, only the first one counts. No file for a key or a certificate can have more than 64 MiB. A hyphen in place of a file is standard input, or standard output.

An output file gets its new content only when the command has succeeded. Until then the old one is as it was, so it can also be the file that the command reads, and nothing stays behind after an error or `Ctrl-C`. A file that was there keeps its owner, its group, and its mode, and a link is followed. When anything private goes into it, others lose their rights to it, and the group keeps its own. A new file with anything private in it gets the mode 0600. A file with several names is written in place, and if that fails, the error names the file that still has all of the new content. Two outputs that lead to the same file are one file with both parts. Written to standard output, a key is for anyone who sees that.

Of options that exclude each other, the last one counts. Only one cipher and one digest can be named.

### Passwords

An option such as `-passin` or `-passout` says where the password is:

- **`pass:password`**\
  On the command line, where everyone on the machine can see it.

- **`env:variable`**\
  In the environment.

- **`file:path`**\
  The first line of a file. When the input and the output have the same file, the first line is the password of the input, and the second one that of the output.

- **`fd:number`**\
  The first line of an open file.

- **`stdin`**\
  The first line of standard input.

A line that is not there is an error, and an empty one an empty password. Without such an option, a command that needs a password asks for it on the terminal, which does not show it.

### Names

A name such as that of `-subj` is written `/C=US/O=Example, Inc./CN=www.example.com`, with a backslash before a slash, a plus sign, or a backslash that means itself. Names are shown with control characters and other bytes escaped, so that a certificate from a stranger cannot do anything to a terminal. `-nameopt utf8` shows letters outside of ASCII as they are.

## Commands

### genrsa

`openssl genrsa [OPTION]... [BITS]`

Make an RSA key of 2048 bits, or of as many as asked for. The name of a cipher, such as `-aes256`, locks the file with a password.

An exponent other than 3 and 65537 is made with `genpkey -pkeyopt rsa_keygen_pubexp:`.

- **`-out FILE`**\
  Write the key to this file, and not to standard output.

- **`-passout SOURCE`**\
  Where the password of the file comes from.

- **`-3`**\
  Take 3 as the public exponent.

- **`-F4`**\
  Take 65537 as the public exponent, which is the default.

- **`-f4`**\
  The same as the option before it.

- **`-traditional`**\
  Write the form of RSA keys alone, and not PKCS #8.

- **`-verbose`**\
  Tell what is made.

- **`-quiet`**\
  Tell nothing.

### genpkey

`openssl genpkey [OPTION]...`

Make a private key. The name of a cipher, such as `-aes256`, locks the file with a password.

- **`-algorithm NAME`**\
  Make a key of this kind: RSA, EC, ED25519, ED448, or X25519.

- **`-pkeyopt NAME:VALUE`**\
  Set `rsa_keygen_bits`, `rsa_keygen_pubexp`, or `ec_paramgen_curve`.

- **`-paramfile FILE`**\
  Make a key on the curve in this file.

- **`-genparam`**\
  Write the parameters of a curve, and make no key.

- **`-out FILE`**\
  Write the key to this file, and not to standard output.

- **`-outpubkey FILE`**\
  Write the public key to this file too.

- **`-outform FORMAT`**\
  The format of the key: PEM or DER.

- **`-pass SOURCE`**\
  Where the password of the file comes from.

- **`-text`**\
  Show the key as text too.

- **`-quiet`**\
  Tell nothing, which is so anyway.

- **`-verbose`**\
  Tell what is made, which is nothing here.

### rsa

`openssl rsa [OPTION]...`

Show an RSA key, or write it in another form. The name of a cipher, such as `-aes256`, locks the output with a password.

- **`-in FILE`**\
  Read the key from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM, DER, or P12; any of them without this.

- **`-passin SOURCE`**\
  Where the password of the input comes from.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-passout SOURCE`**\
  Where the password of the output comes from.

- **`-pubin`**\
  The input is a public key.

- **`-pubout`**\
  Write the public key.

- **`-noout`**\
  Write no key.

- **`-text`**\
  Show the numbers of the key.

- **`-check`**\
  Check that the numbers of a private key belong together.

- **`-modulus`**\
  Show the modulus in hexadecimal digits.

- **`-RSAPublicKey_in`**\
  The input is a public key in the form of RSA alone.

- **`-RSAPublicKey_out`**\
  Write the public key in that form.

- **`-traditional`**\
  Write a private key in the form of RSA alone, and not PKCS #8.

### ec

`openssl ec [OPTION]...`

Show a key on an elliptic curve, or write it in another form. The name of a cipher, such as `-aes256`, locks the output with a password.

- **`-in FILE`**\
  Read the key from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM, DER, or P12; any of them without this.

- **`-passin SOURCE`**\
  Where the password of the input comes from.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-passout SOURCE`**\
  Where the password of the output comes from.

- **`-pubin`**\
  The input is a public key.

- **`-pubout`**\
  Write the public key.

- **`-noout`**\
  Write no key.

- **`-text`**\
  Show the numbers of the key.

- **`-check`**\
  Check that the numbers of a private key belong together.

- **`-param_out`**\
  Write the name of the curve and no key.

- **`-no_public`**\
  Leave the public point out of a private key.

- **`-conv_form FORM`**\
  How a public point is written: compressed or uncompressed.

- **`-param_enc HOW`**\
  How the curve is written, which has to be `named_curve`.

### pkey

`openssl pkey [OPTION]...`

Show a key of any kind, or write it in another form. The name of a cipher, such as `-aes256`, locks the output with a password.

- **`-in FILE`**\
  Read the key from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM, DER, or P12; any of them without this.

- **`-passin SOURCE`**\
  Where the password of the input comes from.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-passout SOURCE`**\
  Where the password of the output comes from.

- **`-pubin`**\
  The input is a public key.

- **`-pubout`**\
  Write the public key.

- **`-noout`**\
  Write no key.

- **`-text`**\
  Show the numbers of the key.

- **`-check`**\
  Check that the numbers of a private key belong together.

- **`-text_pub`**\
  Show the numbers of the public key alone.

- **`-pubcheck`**\
  Check the public key.

- **`-traditional`**\
  Write a private key in the form of its own kind, and not PKCS #8.

- **`-ec_conv_form FORM`**\
  How a public point is written: compressed or uncompressed.

- **`-ec_param_enc HOW`**\
  How the curve is written, which has to be `named_curve`.

### pkcs8

`openssl pkcs8 [OPTION]...`

Bring a private key into PKCS #8 or out of it, with a password or without one.

- **`-in FILE`**\
  Read the key from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER.

- **`-passin SOURCE`**\
  Where the password of the input comes from.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-passout SOURCE`**\
  Where the password of the output comes from.

- **`-topk8`**\
  Write PKCS #8, and do not read it.

- **`-nocrypt`**\
  The PKCS #8 file has no password.

- **`-traditional`**\
  Write the form of the kind of the key, and not PKCS #8.

- **`-v2 CIPHER`**\
  Lock it with this cipher, which is aes-256-cbc without this.

- **`-v2prf NAME`**\
  The hash for the password, which has to be hmacWithSHA256.

- **`-iter NUMBER`**\
  How often to hash the password, 2048 times without this.

- **`-noiter`**\
  Hash the password once.

### ecparam

`openssl ecparam [OPTION]...`

Name an elliptic curve in a file, and make a key on it.

- **`-name CURVE`**\
  Take this curve, such as prime256v1, P-256, or secp384r1.

- **`-list_curves`**\
  List the curves.

- **`-genkey`**\
  Make a private key on the curve too.

- **`-in FILE`**\
  Read the curve from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-noout`**\
  Do not write the curve.

- **`-text`**\
  Show the names of the curve.

- **`-check`**\
  Check the curve, which is always one that is known here.

- **`-check_named`**\
  The same as the option before it.

- **`-conv_form FORM`**\
  How a public point is written, which has to be uncompressed.

- **`-param_enc HOW`**\
  How the curve is written, which has to be `named_curve`.

- **`-no_seed`**\
  Leave the seed out, which a named curve does not have.

### pkeyutl

`openssl pkeyutl [OPTION]...`

Make or check the signature of a digest, or of a file with `-rawin`.

- **`-sign`**\
  Sign the input, as it is done without any of these.

- **`-verify`**\
  Check the signature of the input.

- **`-verifyrecover`**\
  Take out what an RSA signature signs.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-rawin`**\
  The input is no digest, but what one is made of.

- **`-digest DIGEST`**\
  The digest to make of it, which is SHA-256 without this.

- **`-sigfile FILE`**\
  The signature to check.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-inkey FILE`**\
  The key.

- **`-keyform FORMAT`**\
  The format of that: PEM, DER, or P12; any of them without this.

- **`-passin SOURCE`**\
  Where the password of the key comes from.

- **`-pubin`**\
  The key is a public one.

- **`-certin`**\
  The key is that of a certificate.

- **`-pkeyopt NAME:VALUE`**\
  Digest, `rsa_padding_mode`, or `rsa_pss_saltlen`.

- **`-rev`**\
  Turn the input around.

- **`-hexdump`**\
  Write the result as hexadecimal digits.

- **`-asn1parse`**\
  Show the ASN.1 of the result.

### req

`openssl req [OPTION]...`

Make or show a request for a certificate, or make a certificate that signs itself. The name of a digest, such as `-sha384`, is an option too.

Without `-subj` the names are asked for, as the section `distinguished_name` of the settings says; an empty answer takes the default, and a dot leaves the name out.

- **`-in FILE`**\
  Read the request from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-new`**\
  Make a request, and ask for its names.

- **`-x509`**\
  Make a certificate and not a request.

- **`-x509v1`**\
  The same; it has version 3 when it has extensions.

- **`-key FILE`**\
  The private key to use.

- **`-keyform FORMAT`**\
  The format of that: PEM, DER, or P12.

- **`-newkey KIND`**\
  Make a key: rsa, rsa:BITS, ec:FILE with the curve, or ed25519.

- **`-pkeyopt NAME:VALUE`**\
  An option for the new key, as in genpkey.

- **`-keyout FILE`**\
  Write the private key to this file.

- **`-noenc`**\
  Do not lock the new key with a password.

- **`-nodes`**\
  The same as the option before it.

- **`-cipher NAME`**\
  Lock the new key with this cipher, and not with aes-256-cbc.

- **`-passin SOURCE`**\
  Where the password of the key comes from.

- **`-passout SOURCE`**\
  Where the password of the new key comes from.

- **`-subj NAME`**\
  The subject, such as "/C=US/O=Example/CN=www.example.com".

- **`-multivalue-rdn`**\
  Nothing: a plus sign always joins two parts of a name.

- **`-utf8`**\
  Names are in UTF-8, and not in Latin-1.

- **`-config FILE`**\
  Read the settings from this file.

- **`-section NAME`**\
  Take this section of the settings, and not req.

- **`-extensions SECTION`**\
  Add the extensions of this section.

- **`-reqexts SECTION`**\
  The same as the option before it.

- **`-addext NAME=VALUE`**\
  Add this extension, such as `subjectAltName=DNS:example.com`.

- **`-copy_extensions HOW`**\
  Take the extensions of the request over: none, copy, or copyall.

- **`-precert`**\
  Mark the certificate as one that is not valid yet (RFC 6962).

- **`-CA FILE`**\
  Sign with this certificate, which gives a certificate.

- **`-CAkey FILE`**\
  The private key of that.

- **`-days NUMBER`**\
  How long the certificate counts, 30 days without this.

- **`-not_before TIME`**\
  When it begins to count: \[CC]YYMMDDHHMMSSZ or today.

- **`-not_after TIME`**\
  When it ends, in the same form.

- **`-set_serial NUMBER`**\
  The serial number, which is a random one without this.

- **`-sigopt NAME:VALUE`**\
  How to sign, such as `rsa_padding_mode:pss`.

- **`-verify`**\
  Check the signature of the request.

- **`-noout`**\
  Write no request and no certificate.

- **`-text`**\
  Show it as text.

- **`-reqopt WORDS`**\
  What the text leaves out, such as `no_pubkey`.

- **`-nameopt WORDS`**\
  How names are shown, such as RFC2253 or oneline.

- **`-subject`**\
  Show the subject.

- **`-pubkey`**\
  Show the public key.

- **`-modulus`**\
  Show the modulus of an RSA key.

- **`-newhdr`**\
  Write NEW in the first and the last line.

- **`-batch`**\
  Ask nothing.

- **`-verbose`**\
  Tell which settings are used.

- **`-quiet`**\
  Tell nothing about new keys, which is so anyway.

### x509

`openssl x509 [OPTION]...`

Show, check, or sign a certificate. The name of a digest, such as `-sha256`, is an option too, for a fingerprint or for a signature.

The options that show something do so in their order. The exit status of `-checkend`, `-checkhost`, `-checkip`, and `-checkemail` is 1 when the answer is no.

- **`-in FILE`**\
  Read the certificate from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM, DER, or P12.

- **`-passin SOURCE`**\
  Where the password of a key or a package comes from.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-noout`**\
  Write no certificate.

- **`-nocert`**\
  The same as the option before it.

- **`-text`**\
  Show the certificate as text.

- **`-certopt WORDS`**\
  What the text leaves out, such as `no_pubkey` or `no_sigdump`.

- **`-nameopt WORDS`**\
  How names are shown, such as RFC2253 or oneline.

- **`-dateopt FORM`**\
  How dates are shown: `rfc_822` or `iso_8601`.

- **`-subject`**\
  Show the subject.

- **`-issuer`**\
  Show the issuer.

- **`-serial`**\
  Show the serial number.

- **`-next_serial`**\
  Show the number after that.

- **`-dates`**\
  Show when it begins and when it ends.

- **`-startdate`**\
  Show when it begins.

- **`-enddate`**\
  Show when it ends.

- **`-fingerprint`**\
  Show its digest, which is SHA-1 unless an option names another one.

- **`-pubkey`**\
  Show the public key.

- **`-modulus`**\
  Show the modulus of an RSA key.

- **`-ext NAMES`**\
  Show these extensions, such as subjectAltName,keyUsage.

- **`-email`**\
  Show the addresses for mail.

- **`-ocsp_uri`**\
  Show where to ask for its status.

- **`-ocspid`**\
  Show the hashes that such a question has.

- **`-purpose`**\
  Show what it can be for.

- **`-hash`**\
  Show the hash of the subject, by which a folder names its files.

- **`-subject_hash`**\
  The same as the option before it.

- **`-issuer_hash`**\
  Show that of the issuer.

- **`-subject_hash_old`**\
  Show the hash of the subject that version 0.9.8 had.

- **`-issuer_hash_old`**\
  Show that of the issuer.

- **`-alias`**\
  Show the other name of a trusted certificate, which none has here.

- **`-checkend NUMBER`**\
  Fail if it ends in so many seconds.

- **`-checkhost HOST`**\
  Fail if it is not for this host.

- **`-checkip ADDRESS`**\
  Fail if it is not for this address.

- **`-checkemail ADDRESS`**\
  Fail if it is not for this address for mail.

- **`-req`**\
  Read a request, and make a certificate from it.

- **`-new`**\
  Make a certificate from nothing.

- **`-x509toreq`**\
  Make a request from the certificate.

- **`-key FILE`**\
  Sign with this private key, so that the certificate signs itself.

- **`-signkey FILE`**\
  The same as the option before it.

- **`-keyform FORMAT`**\
  The format of that: PEM, DER, or P12.

- **`-CA FILE`**\
  Sign with this certificate.

- **`-CAform FORMAT`**\
  The format of that: PEM, DER, or P12.

- **`-CAkey FILE`**\
  The private key of that, which can be in the same file.

- **`-CAkeyform FORMAT`**\
  The format of that: PEM, DER, or P12.

- **`-CAserial FILE`**\
  The file with the last serial number.

- **`-CAcreateserial`**\
  Make that file if it is not there.

- **`-set_serial NUMBER`**\
  Take this serial number.

- **`-days NUMBER`**\
  How long it counts, 30 days without this.

- **`-not_before TIME`**\
  When it begins to count: \[CC]YYMMDDHHMMSSZ or today.

- **`-not_after TIME`**\
  When it ends, in the same form.

- **`-preserve_dates`**\
  Keep the dates of the certificate that is read.

- **`-set_subject NAME`**\
  Take this subject, such as /C=US/CN=www.example.com.

- **`-subj NAME`**\
  The same as the option before it.

- **`-set_issuer NAME`**\
  Take this issuer.

- **`-force_pubkey FILE`**\
  Put this public key into it.

- **`-extfile FILE`**\
  Add the extensions in this file.

- **`-extensions SECTION`**\
  Add those of this section of it.

- **`-copy_extensions HOW`**\
  Take the extensions of a request over: none, copy, or copyall.

- **`-clrext`**\
  Leave out the extensions of the certificate that is read.

- **`-sigopt NAME:VALUE`**\
  How to sign, such as `rsa_padding_mode:pss`.

### verify

`openssl verify [OPTION]... [FILE]...`

Tell whether someone who is trusted vouches for each certificate.

It also takes the options under Trust below. Those under Checks of a certificate count too.

- **`-trusted FILE`**\
  Trust the certificates of this file and no others.

- **`-untrusted FILE`**\
  Certificates that can stand between, but need a voucher.

- **`-CRLfile FILE`**\
  Lists of revoked certificates.

- **`-show_chain`**\
  Show the way to the trusted certificate.

- **`-verbose`**\
  Nothing more, since all that is wrong is always told.

- **`-nameopt LIST`**\
  How names are shown.

### crl

`openssl crl [OPTION]...`

Show or check a list of revoked certificates. The name of a digest, such as `-sha256`, chooses that of `-fingerprint`.

It also takes the options under Trust below.

- **`-in FILE`**\
  Read the list from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER; any of them without this.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-noout`**\
  Do not write the list.

- **`-text`**\
  Show the list as text.

- **`-issuer`**\
  Show who made it.

- **`-lastupdate`**\
  Show when it was made.

- **`-nextupdate`**\
  Show when the next one is due.

- **`-crlnumber`**\
  Show its number.

- **`-hash`**\
  Show the hash of the issuer, by which a folder names its files.

- **`-hash_old`**\
  Show the hash that version 0.9.8 had.

- **`-fingerprint`**\
  Show its digest, which is SHA-1 unless an option names another one.

- **`-nameopt WORDS`**\
  How names are shown, such as RFC2253 or oneline.

- **`-dateopt FORM`**\
  How dates are shown: `rfc_822` or `iso_8601`.

- **`-verify`**\
  Check who signed it, as an option for authorities does too.

### pkcs12

`openssl pkcs12 [OPTION]...`

Put a key and its certificates into one file with a password, or take them out. The name of a cipher, such as `-aes128`, chooses that of the keys that are taken out.

It also takes the options under Trust below.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-export`**\
  Make a package; without this one is taken apart.

- **`-passin SOURCE`**\
  Where the password of the input comes from.

- **`-passout SOURCE`**\
  Where the password of the output comes from.

- **`-password SOURCE`**\
  Where the password of the package comes from.

- **`-nokeys`**\
  Leave out the private keys.

- **`-nocerts`**\
  Leave out the certificates.

- **`-legacy`**\
  Take, or make, what programs of the 1990s know: SHA-1 and RC2.

- **`-info`**\
  Tell how the package is made.

- **`-noout`**\
  Write nothing, and only check the password.

- **`-nodes`**\
  Write private keys without a password.

- **`-noenc`**\
  The same as the option before it.

- **`-clcerts`**\
  Only the certificates that belong to a key.

- **`-cacerts`**\
  Only the others.

- **`-nomacver`**\
  Go on where the code of the package does not fit.

- **`-inkey FILE`**\
  The private key, if the input does not have it.

- **`-certfile FILE`**\
  More certificates for the package.

- **`-passcerts SOURCE`**\
  Where the password of those comes from.

- **`-chain`**\
  Add the certificates up to an authority that is trusted.

- **`-untrusted FILE`**\
  Certificates that can stand in between.

- **`-name TEXT`**\
  The name of the key and its certificate.

- **`-caname TEXT`**\
  The name of the next one of the others.

- **`-keypbe CIPHER`**\
  How the key is encrypted: a cipher, PBE-SHA1-3DES, or NONE.

- **`-certpbe CIPHER`**\
  How the certificates are encrypted.

- **`-descert`**\
  Encrypt the certificates with PBE-SHA1-3DES.

- **`-macalg DIGEST`**\
  The digest of the code that protects the package.

- **`-macsaltlen NUMBER`**\
  The bytes of its salt.

- **`-nomac`**\
  Make no such code.

- **`-iter NUMBER`**\
  The rounds of hashing for the password.

- **`-noiter`**\
  One round for the ciphers.

- **`-nomaciter`**\
  One round for the code.

- **`-maciter`**\
  Nothing, since there are always more.

- **`-keyex`**\
  Mark the key as one to exchange keys with.

- **`-keysig`**\
  Mark the key as one to sign with.

### dgst

`openssl dgst [OPTION]... [FILE]...`

Show the digests of files, make their HMACs, or sign one. The name of a digest, such as `-sha512`, chooses it.

- **`-list`**\
  List the digests.

- **`-c`**\
  A colon between any two bytes.

- **`-r`**\
  The form of coreutils: the digest, and the name behind it.

- **`-hex`**\
  Hexadecimal digits, which a signature has only with this.

- **`-binary`**\
  The bytes as they are.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-xoflen NUMBER`**\
  The bytes of the digest of SHAKE.

- **`-sign FILE`**\
  Sign with this private key.

- **`-verify FILE`**\
  Check the signature with this public key.

- **`-prverify FILE`**\
  Check it with this private key.

- **`-signature FILE`**\
  The signature to check.

- **`-sigopt NAME:VALUE`**\
  `Rsa_padding_mode` or `rsa_pss_saltlen`.

- **`-keyform FORMAT`**\
  The format of the key: PEM, DER, or P12; any of them without this.

- **`-passin SOURCE`**\
  Where the password of the key comes from.

- **`-hmac KEY`**\
  Make an HMAC with this key, for everyone on the machine to see.

- **`-mac NAME`**\
  Make an HMAC, whose key `-macopt` has.

- **`-macopt NAME:VALUE`**\
  Key:TEXT or hexkey:DIGITS.

### enc

`openssl enc [OPTION]...`

Encrypt or decrypt a file. The name of a cipher, such as `-aes-256-cbc`, chooses it.

The file begins with the word `Salted__` and the salt, unless `-S`, `-nosalt`, or `-K` is there. A file from a version before 1.1.0 needs `-md md5`. Without `-pbkdf2` the key comes from one round of hashing, which a guess at the password costs little, and a warning says so. Nothing in the file tells whether someone changed it.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-e`**\
  Encrypt, as it is done without this.

- **`-d`**\
  Decrypt.

- **`-a`**\
  The encrypted side is Base64.

- **`-base64`**\
  The same as the option before it.

- **`-A`**\
  Base64 in a single line.

- **`-pass SOURCE`**\
  Where the password comes from.

- **`-k PASSWORD`**\
  The password, for everyone on the machine to see.

- **`-kfile FILE`**\
  The password is the first line of this file.

- **`-pbkdf2`**\
  Make the key with PBKDF2, in 10000 rounds without `-iter`.

- **`-iter NUMBER`**\
  So many rounds of PBKDF2.

- **`-md DIGEST`**\
  The digest that makes the key, which is SHA-256 without this.

- **`-salt`**\
  Mix a random salt into the key, as it is done without this.

- **`-nosalt`**\
  Use no salt.

- **`-S HEX`**\
  The salt, which the output then does not have.

- **`-saltlen NUMBER`**\
  The bytes of the salt for PBKDF2, up to 16.

- **`-K HEX`**\
  The key.

- **`-iv HEX`**\
  The initial vector.

- **`-nopad`**\
  Do not fill up the last block.

- **`-p`**\
  Show the salt, the key, and the vector.

- **`-P`**\
  Show them, and do nothing else.

- **`-bufsize NUMBER[k]`**\
  How many bytes to read at once.

- **`-v`**\
  Tell how many bytes were read and written.

- **`-list`**\
  List the ciphers.

- **`-ciphers`**\
  The same as the option before it.

- **`-none`**\
  Copy the input as it is.

### rand

`openssl rand [OPTION]... NUMBER`

Write random bytes from the system. The number can end with K, M, G, or T, or be max.

The bytes come from the system's own source and from nowhere else.

- **`-hex`**\
  Hexadecimal digits.

- **`-base64`**\
  Base64.

- **`-out FILE`**\
  Write to this file, and not to standard output.

### passwd

`openssl passwd [OPTION]... [PASSWORD]...`

Show the hash of each password, or of one that you type.

- **`-6`**\
  SHA-512, as Linux has it.

- **`-5`**\
  SHA-256.

- **`-1`**\
  MD5, as it is done without any of these.

- **`-apr1`**\
  The MD5 of web servers.

- **`-aixmd5`**\
  The MD5 of AIX.

- **`-salt TEXT`**\
  Take this salt, and not a random one.

- **`-in FILE`**\
  Each line of this file is a password.

- **`-stdin`**\
  Each line of standard input is one.

- **`-noverify`**\
  Ask for a password only once.

- **`-quiet`**\
  Do not tell of a password that is too long.

- **`-table`**\
  Show the password beside its hash.

- **`-reverse`**\
  Show it behind the hash.

### prime

`openssl prime [OPTION]... [NUMBER]...`

Tell whether numbers of up to 4096 bits are primes, or make a prime.

The answer is sure up to 64 bits. Above that, no number is known that gets the wrong one.

- **`-generate`**\
  Make a prime.

- **`-bits NUMBER`**\
  The bits of that.

- **`-safe`**\
  Make one whose half, rounded down, is a prime too.

- **`-hex`**\
  The numbers are hexadecimal.

- **`-checks NUMBER`**\
  Taken, and without effect: the number of tests is fixed.

### asn1parse

`openssl asn1parse [OPTION]...`

Show what is in ASN.1.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-inform FORMAT`**\
  The format of the input: PEM, DER, or B64.

- **`-out FILE`**\
  Write the DER bytes to this file.

- **`-noout`**\
  Do not show the elements.

- **`-offset NUMBER`**\
  Begin at this byte.

- **`-length NUMBER`**\
  Take so many bytes.

- **`-strparse NUMBER`**\
  Go into the string at this byte, once more for each time.

- **`-i`**\
  Indent the names by their depth.

- **`-dump`**\
  Show bytes that are no text.

- **`-dlimit NUMBER`**\
  Show so many of them for each element.

- **`-genstr TEXT`**\
  Make the data from type:value.

- **`-genconf FILE`**\
  Make it from the setting asn1 of a file.

- **`-strictpem`**\
  Take nothing but a block of PEM.

### s\_client

`openssl s_client [OPTION]... [HOST:PORT]`

Connect to a server with TLS, show its certificates and what was agreed on, and pass data on. A line that begins with Q ends the connection.

It also takes the options under Trust below. Those under Checks of a certificate count too. Those under TLS count too.

What standard input has goes to the server, and what the server sends to standard output. The connection ends with the input, or after a line that begins with Q. The certificate is checked, and the result is shown; the connection goes on all the same without `-verify_return_error`. On a terminal, control characters from the server are shown as codes, such as \\1B, except for the ends of lines and tabs. A pipe or a file gets every byte as it is.

- **`-connect HOST:PORT`**\
  The server, which is localhost:4433 without this.

- **`-host HOST`**\
  The server.

- **`-port NUMBER`**\
  Its port.

- **`-4`**\
  Only IPv4.

- **`-6`**\
  Only IPv6.

- **`-servername NAME`**\
  The name that the server is asked for.

- **`-noservername`**\
  Do not tell the server a name.

- **`-starttls PROTOCOL`**\
  Ask for TLS first: smtp, lmtp, pop3, imap, or ftp.

- **`-name HOST`**\
  This host's name for `-starttls` with smtp and lmtp.

- **`-showcerts`**\
  Show all certificates of the server, and not only the first.

- **`-brief`**\
  Sum the connection up in a few lines.

- **`-quiet`**\
  Show only what the server sends, and stay until it ends.

- **`-verify NUMBER`**\
  How many authorities may stand between the two ends.

- **`-verify_return_error`**\
  End when something is wrong with the certificate.

- **`-verify_quiet`**\
  Tell only what is wrong.

- **`-nameopt LIST`**\
  How names are shown.

- **`-cert FILE`**\
  The certificate of this side.

- **`-certform FORMAT`**\
  Its format.

- **`-cert_chain FILE`**\
  The certificates that lead to its issuer.

- **`-key FILE`**\
  Its private key, which can be in the file of `-cert`.

- **`-keyform FORMAT`**\
  The format of the key.

- **`-pass SOURCE`**\
  Where the password of the key is.

- **`-CRL FILE`**\
  A list of revoked certificates.

- **`-alpn LIST`**\
  The protocols to offer, such as h2,http/1.1.

- **`-crlf`**\
  Send each line with CR and LF at its end.

- **`-ign_eof`**\
  Go on when the input ends.

- **`-no_ign_eof`**\
  End with the input, also with `-quiet`.

- **`-nocommands`**\
  Send lines that begin with Q or another command too.

- **`-ignore_unexpected_eof`**\
  Take a connection that ends without a word as closed.

### s\_server

`openssl s_server [OPTION]...`

Wait for clients with TLS, show what they send, and send what is typed. A line that begins with q ends a connection, and Q ends the server too.

It also takes the options under Trust below. Those under TLS count too.

It is there for trying a certificate or a client, and not for serving anyone else. It has one client at a time. One that does not finish the handshake, or the request for a page, within 30 seconds is let go. The files of `-WWW` and `-HTTP` are those inside of the directory: a link that leads out of it is refused. On a terminal, control characters from the client are shown as codes.

- **`-accept [HOST:]PORT`**\
  Where to wait for clients, which is port 4433 without this.

- **`-port NUMBER`**\
  The port.

- **`-4`**\
  Only IPv4.

- **`-6`**\
  Only IPv6.

- **`-naccept NUMBER`**\
  End after so many connections.

- **`-cert FILE`**\
  The certificate, or server.pem without this.

- **`-certform FORMAT`**\
  Its format.

- **`-cert_chain FILE`**\
  The certificates that lead to its issuer.

- **`-key FILE`**\
  Its private key, which can be in the file of `-cert`.

- **`-keyform FORMAT`**\
  The format of the key.

- **`-pass SOURCE`**\
  Where the password of the key is.

- **`-servername NAME`**\
  Clients that ask for this name get the second certificate.

- **`-cert2 FILE`**\
  The second certificate, or server2.pem without this.

- **`-key2 FILE`**\
  Its private key.

- **`-verify NUMBER`**\
  Ask for a certificate with so many authorities above it.

- **`-Verify NUMBER`**\
  The same, and turn away a client that shows none.

- **`-verify_return_error`**\
  Turn away a client whose certificate does not count.

- **`-nameopt LIST`**\
  How names are shown.

- **`-alpn LIST`**\
  The protocols to agree on, the preferred one first.

- **`-serverpref`**\
  The order of this side's suites counts.

- **`-www`**\
  Answer each request with a page about the connection.

- **`-WWW`**\
  Answer requests with the files of this directory.

- **`-HTTP`**\
  The same for files that begin with the header of the answer.

- **`-rev`**\
  Send each line back with its letters the other way round.

- **`-brief`**\
  Sum each connection up in a few lines.

- **`-quiet`**\
  Show only what clients send.

- **`-crlf`**\
  Send each line with CR and LF at its end.

### ciphers

`openssl ciphers [OPTION]... [LIST]`

List the cipher suites of TLS that a list such as HIGH:!SHA1 names, in their order.

- **`-v`**\
  Show what each suite is made of.

- **`-V`**\
  The same, with the number of each.

- **`-stdname`**\
  The same, with the name that its RFC gives it.

- **`-s`**\
  Only those that a client offers.

- **`-tls1_3`**\
  With `-s`, those of TLS 1.3.

- **`-tls1_2`**\
  With `-s`, those of TLS 1.2.

- **`-tls1_1`**\
  With `-s`, those of TLS 1.1.

- **`-tls1`**\
  With `-s`, those of TLS 1.0.

- **`-srp`**\
  With `-s`, those for a login with a password too.

- **`-psk`**\
  Taken, and without effect: there are none with such a key.

- **`-ciphersuites LIST`**\
  The suites of TLS 1.3.

- **`-convert NAME`**\
  Show the short name of the one with this name.

### list

`openssl list [OPTION]...`

List what there is.

- **`-1`**\
  One name on each line.

- **`-commands`**\
  The commands.

- **`-digest-commands`**\
  The digests that are commands.

- **`-cipher-commands`**\
  The ciphers that are commands.

- **`-objects`**\
  The object identifiers that have a name.

- **`-standard-commands`**\
  The commands.

### version

`openssl version [OPTION]...`

Show the version of the command that this one stands in for, and its own.

- **`-a`**\
  All of these.

- **`-v`**\
  The version, as it is shown without an option.

- **`-p`**\
  The platform.

- **`-d`**\
  The folder of the settings and the certificates.

- **`-r`**\
  Where random numbers come from.

### Trust

The authorities that count, for crl, pkcs12, `s_client`, `s_server`, and verify. Without any of these, they are those of the system. Each of the three options with `-no` closes its own source, and leaves the others open. When several authorities have the same name, the one whose key made the signature counts.

- **`-CAfile FILE`**\
  Trust the certificates of this file.

- **`-no-CAfile`**\
  Do not trust the certificates of the system's file.

- **`-CApath DIR`**\
  Trust those of this directory, whose names are hashes.

- **`-no-CApath`**\
  Do not trust the certificates of the system's directory.

- **`-CAstore FILE`**\
  Trust the certificates of this file or directory.

- **`-no-CAstore`**\
  Do not trust the certificates of the system's store.

### Checks of a certificate

For `s_client` and verify.

- **`-attime NUMBER`**\
  Judge the dates at this time, in seconds since 1970.

- **`-no_check_time`**\
  Do not look at the dates. With `-attime`, they are looked at all the same.

- **`-purpose WORD`**\
  What the certificate has to be for, such as sslserver.

- **`-verify_hostname HOST`**\
  The host that the certificate has to name.

- **`-verify_ip ADDRESS`**\
  The address that the certificate has to name.

- **`-verify_email ADDRESS`**\
  The address for mail that it has to name.

- **`-verify_depth NUMBER`**\
  How many authorities may stand between the two ends.

- **`-auth_level NUMBER`**\
  How strong keys and signatures have to be, from 0 to 5.

- **`-partial_chain`**\
  Any trusted certificate ends the chain.

- **`-trusted_first`**\
  Look for issuers among the trusted ones first, as always.

- **`-no_alt_chains`**\
  Nothing, since no other chain is tried.

- **`-ignore_critical`**\
  Pass over critical extensions that are not known.

- **`-crl_check`**\
  Look for the certificate in a list of revoked ones.

- **`-crl_check_all`**\
  Do so for each certificate of the chain.

- **`-issuer_checks`**\
  Nothing, since issuers are always checked.

### TLS

For `s_client` and `s_server`.

- **`-tls1`**\
  TLS 1.0 alone, which needs `@SECLEVEL=0` in the list of `-cipher`.

- **`-tls1_1`**\
  TLS 1.1 alone, which needs it too.

- **`-tls1_2`**\
  TLS 1.2 alone.

- **`-tls1_3`**\
  TLS 1.3 alone.

- **`-no_tls1`**\
  Without TLS 1.0.

- **`-no_tls1_1`**\
  Without TLS 1.1.

- **`-no_tls1_2`**\
  Without TLS 1.2.

- **`-no_tls1_3`**\
  Without TLS 1.3.

- **`-no_ssl3`**\
  Nothing, since there is no SSL 3.0.

- **`-min_protocol VERSION`**\
  The oldest version, such as TLSv1.2.

- **`-max_protocol VERSION`**\
  The newest version.

- **`-cipher LIST`**\
  The suites up to TLS 1.2, as in ciphers(1ssl).

- **`-ciphersuites LIST`**\
  The suites of TLS 1.3.

- **`-groups LIST`**\
  The groups of the key exchange, such as X25519:P-256.

- **`-curves LIST`**\
  The same as the option before it.

- **`-sigalgs LIST`**\
  The signatures, such as ECDSA+SHA256:RSA-PSS+SHA256.

- **`-no_comp`**\
  Nothing, since data is never compressed.

- **`-no_renegotiation`**\
  Nothing, since no session is renegotiated.

## Configuration

`req` and `x509 -extfile` read settings from a file: `name = value` in sections that begin with `[ name ]`, with `$name`, `${section::name}`, and `$ENV::name` for the values of others, and a number sign before a comment. `.include` reads another file or a directory.

The section `req` names the sections for the names that are asked for (`distinguished_name`), for the extensions of a request (`req_extensions`), and for those of a certificate (`x509_extensions`), and has `default_bits`, `default_md`, `default_keyfile`, `encrypt_key`, `prompt`, `string_mask`, and `utf8`.

Extensions are written as in x509v3\_config(5ssl), such as:

```
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature, keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:www.example.com, IP:192.0.2.7
```

## Exit status

0 when all went well, 1 otherwise, and 2 when `verify` finds something wrong with a certificate.

## Environment

- **`OPENSSL_CONF`**\
  The file with the settings, in place of the one of the system.

- **`SSL_CERT_FILE`**, **`SSL_CERT_DIR`**\
  The authorities to trust, in place of those of the system.

## Files

- **`/etc/ssl/openssl.cnf`**\
  The settings of the system. Nothing is wrong when it is not there.

- **`/etc/ssl/certs/ca-certificates.crt`**, **`/etc/ssl/cert.pem`**\
  The authorities that the system trusts.

## Limits

What is not here is refused with a line that says so, and never passed over.

- These commands are missing: ca, cmp, cms, crl2pkcs7, dhparam, dsa, dsaparam, engine, errstr, fipsinstall, gendsa, info, kdf, mac, nseq, ocsp, pkcs7, pkeyparam, rehash, rsautl, `s_time`, `sess_id`, skeyutl, smime, speed, spkac, srp, storeutl, and ts.
- There are no DH, DSA, SM2, and X448 keys, no keys for RSA-PSS alone, no other curves, such as secp256k1, and no keys and signatures against quantum computers.
- `pkeyutl` signs and checks. It does not encrypt, decrypt, or derive a shared secret.
- Of the digests, MD4, MD5-SHA1, RIPEMD-160, BLAKE2s, SHA-512/224, and SM3 are missing, and of the ciphers single DES, RC2, RC4, Blowfish, CAST5, SEED, ARIA, and SM4. `dgst` makes no code but HMAC.
- `-engine`, `-provider`, `-propquery`, and `-rand` are refused by every command.
- `s_client` keeps no sessions (`-sess_out`), asks for no OCSP answer (`-status`), goes through no proxy, and has no DTLS, QUIC, or keys that both sides know. Of the commands that a line can begin with, it has Q alone. It does not show the secrets of the session.
- `s_server` speaks TLS 1.2 and 1.3 alone.
- Nothing follows policies through a chain. An authority whose critical extension asks for a policy (policyConstraints or inhibitAnyPolicy) is refused.
- No more than 48 signatures are tried to find the authorities of a chain.
- A package or a key whose passwords would need more than 40 million rounds of hashing in all is refused.
- Messages are our own where the original shows its queue of errors.
- `base64 -d` and `enc -d -a` fail when the text is broken. The original stops there, and exits with 0.
- Signing with RSA, ECDSA, Ed25519, and Ed448 takes the same time for every key of a size. Making an RSA key, checking one, and reading a password do not.

## Related

[base64(1)](base64.md), [curl(1)](curl.md), [sha256sum(1)](sha256sum.md), [ssh-keygen(1)](ssh-keygen.md), [teapot(8)](teapot.md), [waxseal(1)](waxseal.md)

[Manual page](../../userland/man/pages/man1/openssl.1) · [All commands](README.md)
