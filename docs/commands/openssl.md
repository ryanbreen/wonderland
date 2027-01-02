<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/openssl.1. Do not edit it by hand. -->

# openssl

Make, show, and check keys and certificates, and try servers with TLS.

Compared with **OpenSSL 3.5.10**, the version in Debian 13, in all of its [863 test cases](../../userland/openssl/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Commands](#commands) · [Configuration](#configuration) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files-1) · [Limits](#limits) · [Related](#related)

## Examples

Make a key and a certificate that signs itself, for trying a web server on this machine.

```sh
openssl req -x509 -newkey rsa:2048 -noenc -days 365 -keyout key.pem \
    -out cert.pem -subj /CN=localhost \
    -addext subjectAltName=DNS:localhost,IP:127.0.0.1
curl --cacert cert.pem https://localhost/
```

Ask an authority for a certificate.

```sh
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 \
    -out key.pem
openssl req -new -key key.pem -out request.pem -subj /CN=www.example.com
```

Ask one that speaks CMP, with the password that it gave you, and later renew that certificate.

```sh
openssl cmp -cmd ir -server http://ca.example.com:8080/pkix -ref 1234 \
    -secret file:secret.txt -newkey key.pem \
    -subject /CN=www.example.com -certout cert.pem
openssl cmp -cmd kur -server http://ca.example.com:8080/pkix \
    -trusted ca.pem -cert cert.pem -key key.pem \
    -newkey new-key.pem -certout new-cert.pem
```

See what a certificate says, and whether it ends within 30 days.

```sh
openssl x509 -in cert.pem -noout -text
openssl x509 -in cert.pem -noout -checkend 2592000
```

See when the certificate of a server ends, and whether anyone trusts it.

```sh
openssl s_client -connect www.example.com:443 </dev/null |
    openssl x509 -noout -dates
openssl s_client -brief -verify_return_error \
    -connect www.example.com:443 </dev/null
```

Be an authority of your own, and sign the request of a server.

```sh
openssl req -x509 -newkey rsa:3072 -days 3650 -keyout ca.key \
    -out ca.pem -subj "/CN=My authority" \
    -addext basicConstraints=critical,CA:TRUE
openssl x509 -req -in request.pem -CA ca.pem -CAkey ca.key -days 365 \
    -out cert.pem -copy_extensions copy
openssl verify -CAfile ca.pem cert.pem
```

Take a key and its certificates to a machine that wants them in one file, and back.

```sh
openssl pkcs12 -export -inkey key.pem -in cert.pem -out site.p12
openssl pkcs12 -in site.p12 -noenc -out site.pem
```

Be an authority with a list of what it has signed, and answer questions about it. ca.cnf has the settings.

```sh
openssl ca -config ca.cnf -batch -in request.pem -out cert.pem
openssl ca -config ca.cnf -revoke cert.pem -crl_reason keyCompromise
openssl ca -config ca.cnf -gencrl -out list.pem
openssl ocsp -port 8888 -index index.txt -CA ca.pem -rsigner ca.pem \
    -rkey ca.key &
openssl ocsp -issuer ca.pem -cert cert.pem -url http://localhost:8888 \
    -CAfile ca.pem
```

Sign a file and encrypt it for someone, and the way back.

```sh
openssl cms -sign -in notes.txt -signer me.pem -inkey me.key |
    openssl cms -encrypt -aes256 -out notes.eml you.pem
openssl cms -decrypt -in notes.eml -recip you.pem -inkey you.key |
    openssl cms -verify -CAfile ca.pem
```

Ask a time stamping authority for the time of a file, and check its answer.

```sh
openssl ts -query -data notes.txt -sha256 -cert -out query.tsq
curl -H "Content-Type: application/timestamp-query" \
    --data-binary @query.tsq -o answer.tsr http://timestamp.example.com
openssl ts -verify -queryfile query.tsq -in answer.tsr -CAfile ca.pem
```

Make a key and a signature that hold against quantum computers, and a secret for someone else.

```sh
openssl genpkey -algorithm ML-DSA-65 -out sign.pem -outpubkey sign.pub
openssl pkeyutl -sign -rawin -inkey sign.pem -in notes.txt -out notes.sig
openssl genpkey -algorithm ML-KEM-768 -out kem.pem -outpubkey kem.pub
openssl pkeyutl -encap -pubin -inkey kem.pub -out sealed.bin \
    -secret secret.bin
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

Each task has a command of its own, such as `openssl req` for a certificate. The name of a digest or of a cipher is a command too: `openssl sha256` is `openssl dgst -sha256`, and `openssl aes-256-cbc` is `openssl enc -aes-256-cbc`. `openssl help` lists all of them, and `-help` after the name of a command its options, both on standard error.

Keys are RSA of 1024 to 8192 bits, for every use or for RSASSA-PSS alone, on the curves P-256, P-384, P-521, brainpool (256, 384, and 512 bits, r1), and that of SM2, Ed25519, Ed448, X25519, and X448, for DSA and Diffie-Hellman, and against quantum computers ML-KEM (FIPS 203), ML-DSA (FIPS 204), and SLH-DSA (FIPS 205).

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
  Make a key of this kind: RSA, RSA-PSS, EC, ED25519, ED448, X25519, X448, SM2, DSA, DH, or DHX. Against quantum computers there are ML-KEM-512, 768, and 1024, ML-DSA-44, 65, and 87, and SLH-DSA-SHA2 or SLH-DSA-SHAKE with 128s, 128f, 192s, 192f, 256s, or 256f behind them.

- **`-pkeyopt NAME:VALUE`**\
  Set one of these. For RSA: `rsa_keygen_bits`, `rsa_keygen_pubexp`. For RSA-PSS those too, and `rsa_pss_keygen_md`, `rsa_pss_keygen_mgf1_md`, and `rsa_pss_keygen_saltlen`. Each of the last three limits what the key signs: to one digest, to one digest for the mask, and to salts of so many bytes or more. What is not told is then SHA-1, SHA-1, and 20. For EC: `ec_paramgen_curve` or group. For DH and DHX: group (such as ffdhe2048, `modp_2048`, or `dh_2048_256`), `dh_paramgen_prime_len`, `dh_paramgen_subprime_len`, `dh_paramgen_generator`, `dh_paramgen_type`, `dh_rfc5114`, `priv_len`. For DSA: `dsa_paramgen_bits`, `dsa_paramgen_q_bits`, `dsa_paramgen_md`. For ML-KEM, ML-DSA, and SLH-DSA: hexseed, which everyone on the machine can see.

- **`-paramfile FILE`**\
  Make a key with the parameters in this file. They are tested first: the prime and the order have to be primes that belong together, the order of 160 bits or more, and the generator has to make a group of that order. Parameters for DH without an order need a prime, and a generator that makes more than a few numbers: its order is refused when all of its prime factors are below 8192. dhparam `-check` asks for a safe prime too.

- **`-genparam`**\
  Write parameters, and make no key.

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
  Tell nothing while parameters are made.

- **`-verbose`**\
  Tell of each number that is tried.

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

### dhparam

`openssl dhparam [OPTION]... [BITS]`

Make parameters for Diffie-Hellman with a prime of so many bits, or read some from a file, and show or check them.

Without a number and without `-in` it reads standard input. A prime of 2048 bits whose half is a prime too takes a few seconds. The groups that a standard names need no such search: genpkey `-algorithm` DH `-pkeyopt` group:ffdhe2048 makes a key for one.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-noout`**\
  Do not write the parameters.

- **`-text`**\
  Show the numbers.

- **`-verbose`**\
  Tell what is made.

- **`-quiet`**\
  Tell nothing.

- **`-check`**\
  Check that the numbers belong together.

- **`-2`**\
  Take 2 as the generator, which is the default.

- **`-3`**\
  Take 3 as the generator.

- **`-5`**\
  Take 5 as the generator.

- **`-dsaparam`**\
  Read or make parameters of DSA, and turn them into some of Diffie-Hellman.

### dsaparam

`openssl dsaparam [OPTION]... [BITS [BITS]]`

Make parameters for DSA with a prime of so many bits, and an order of 160, 224, or 256 bits, which has 224 without a number. Or read some from a file, and show them.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-noout`**\
  Do not write the parameters.

- **`-text`**\
  Show the numbers.

- **`-verbose`**\
  Tell what is made.

- **`-quiet`**\
  Tell nothing.

- **`-genkey`**\
  Make a private key with them too.

### gendsa

`openssl gendsa [OPTION]... FILE`

Make a key for DSA with the parameters in a file, which are tested as genpkey does. The name of a cipher, such as `-aes256`, locks the key with a password.

- **`-out FILE`**\
  Write the key to this file, and not to standard output.

- **`-passout SOURCE`**\
  Where the password of the file comes from.

- **`-verbose`**\
  Tell what is made.

- **`-quiet`**\
  Tell nothing.

### dsa

`openssl dsa [OPTION]...`

Show a key for DSA, or write it in another form. The name of a cipher, such as `-aes256`, locks the output with a password.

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

- **`-modulus`**\
  Show the public number in hexadecimal digits.

### pkeyparam

`openssl pkeyparam [OPTION]...`

Show or check the parameters of keys, in PEM.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-text`**\
  Show the numbers.

- **`-noout`**\
  Do not write the parameters.

- **`-check`**\
  Check that the numbers belong together.

### pkeyutl

`openssl pkeyutl [OPTION]...`

Make or check the signature of a digest, or of a file with `-rawin`, encrypt a small file, or find what two keys have in common.

`-pkeyopt` takes these names, by the kind of the key:

- **`RSA`**\
  digest, `rsa_padding_mode` (pkcs1, pss, oaep, or none), `rsa_pss_saltlen`, `rsa_mgf1_md`, `rsa_oaep_md`, `rsa_oaep_label` in hexadecimal digits, and `rsa_pkcs1_implicit_rejection`. A text that does not open gives other bytes and no error with pkcs1, unless the last one is 0.

- **`RSA-PSS`**\
  digest, `rsa_pss_saltlen`, and `rsa_mgf1_md`, within the limits of the key.

- **`EC`**, **`DSA`**\
  digest.

- **`SM2`**\
  digest, and with `-rawin` distid or hexdistid, the identifier of whoever signs, of at most 8190 bytes. Without one it is empty. The digest is SM3 for a signature. Encryption takes others too, and whoever decrypts has to name the same one.

- **`ML-DSA`**, **`SLH-DSA`**\
  context-string or hexcontext-string, deterministic (0 or 1), message-encoding (0 or 1), test-entropy or hextest-entropy, and for ML-DSA mu (0 or 1).

- **`-kdf`**\
  The options of the function, as kdf has them, but md for the digest.

`-encap`, `-decap`, and `-secret` work with ML-KEM and RSA keys, and with those of the curves P-256, P-384, P-521, X25519, and X448 (RFC 9180).

The options are these.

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
  The digest to make of it, which is SHA-256 without this, and SM3 for SM2.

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
  One of the names above.

- **`-rev`**\
  Turn the input around.

- **`-hexdump`**\
  Write the result as hexadecimal digits.

- **`-asn1parse`**\
  Show the ASN.1 of the result.

- **`-encrypt`**\
  Encrypt the input with the public part of a key for RSA or SM2.

- **`-decrypt`**\
  Decrypt it with the private key.

- **`-derive`**\
  Write what the key and that of `-peerkey` have in common.

- **`-peerkey FILE`**\
  The public key of the other one.

- **`-peerform FORMAT`**\
  The format of that.

- **`-encap`**\
  Make a secret for the owner of the key, and write what only that key opens.

- **`-decap`**\
  Find that secret with the private key.

- **`-secret FILE`**\
  Write the secret to this file.

- **`-kemop NAME`**\
  RSASVE for an RSA key and DHKEM for one of a curve, as without this.

- **`-kdf NAME`**\
  Make a key without `-inkey`: HKDF, TLS1-PRF, or scrypt.

- **`-kdflen NUMBER`**\
  How many bytes that has.

### rsautl

`openssl rsautl [OPTION]...`

Sign, check, encrypt, or decrypt a small file with an RSA key. pkeyutl does the same, and more.

A text can have 11 bytes less than the key with `-pkcs`, and 42 less with `-oaep`. A wrong key or a damaged text gives other bytes with `-pkcs`, and no error.

- **`-sign`**\
  Sign the input with a private key.

- **`-verify`**\
  Take out what a signature signs, as it is done without any of these.

- **`-encrypt`**\
  Encrypt the input with a public key.

- **`-decrypt`**\
  Decrypt it with a private key.

- **`-in FILE`**\
  Read this file, and not standard input.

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

- **`-pkcs`**\
  Pad as PKCS #1 v1.5 does, as without this.

- **`-oaep`**\
  Pad as PKCS #1 OAEP does, to encrypt.

- **`-raw`**\
  Do not pad: the input is as long as the key.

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
  Make a key: rsa, rsa:BITS, rsa-pss, ec:FILE with the curve, or ed25519.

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
  How to sign: `rsa_padding_mode`, `rsa_pss_saltlen`, or `rsa_mgf1_md`, or for SM2 distid or hexdistid, the identifier of whoever signs.

- **`-vfyopt NAME:VALUE`**\
  How to check: distid or hexdistid, the identifier of a signer with SM2.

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

### spkac

`openssl spkac [OPTION]...`

Make, show, and check a signed public key with a challenge (SPKAC).

That is what a browser sends for the element keygen of HTML, and what ca signs with `-spkac`.

- **`-in FILE`**\
  Read from this file, and not from standard input.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-key FILE`**\
  Make one with the private key in this file.

- **`-keyform FORMAT`**\
  The format of that: PEM, DER, or P12.

- **`-passin SOURCE`**\
  Where the password of the key comes from.

- **`-challenge TEXT`**\
  The word that it answers.

- **`-digest DIGEST`**\
  Sign with this digest, and not with MD5.

- **`-spkac NAME`**\
  Its name in the file, which is SPKAC.

- **`-spksect SECTION`**\
  The section with that name.

- **`-noout`**\
  Do not show it.

- **`-pubkey`**\
  Write its public key.

- **`-verify`**\
  Check that the private key of that has signed it.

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
  How to sign: `rsa_padding_mode`, `rsa_pss_saltlen`, or `rsa_mgf1_md`, or for SM2 distid or hexdistid, the identifier of whoever signs.

- **`-vfyopt NAME:VALUE`**\
  How to check a request: distid or hexdistid, the identifier of a signer with SM2.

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

- **`-vfyopt NAME:VALUE`**\
  This takes distid or hexdistid, which changes nothing: certificates name no such identifier.

### ca

`openssl ca [OPTION]... [REQUEST]...`

Sign requests for certificates as a small authority, and list what it has revoked.

The section of the settings that the option `-name` or the setting `default_ca` names has the files of the authority: database (the list of all certificates), `new_certs_dir`, certificate, `private_key`, serial or `rand_serial`, and crlnumber. `default_days`, `default_md`, `x509_extensions`, `crl_extensions`, `default_crl_days`, `copy_extensions`, `unique_subject`, preserve, `email_in_dn`, `name_opt`, and `cert_opt` have the values that count without an option. The section that policy names tells for each part of a name whether it is match, supplied, or optional.

It shows each request, and asks before it signs. All files are written beside the old ones, and take their place at the end, each once the one before it is on the disk: the next serial number, the list, and then the certificates. So no number is given out twice, whatever ends the command. The list can then name a certificate that nobody has got.

The list, the numbers, and the copies of their old content are always new files, never old ones that are written over. So another name (a hard link) that one of them has keeps the old file. Where no new file can be made beside the old one, the command fails.

One run at a time uses an authority. Others wait until it has ended, with its questions too, and say so after two seconds. The locks are on the directories of the list and of the two files with the next numbers, so several authorities can take their numbers from one file.

- **`-in FILE`**\
  Sign the request in this file.

- **`-inform FORMAT`**\
  The format of that: PEM or DER.

- **`-infiles`**\
  What follows are files with requests.

- **`-ss_cert FILE`**\
  Sign the key of this certificate, which signs itself.

- **`-spkac FILE`**\
  Sign the key and the names in this file.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outdir DIR`**\
  Also write each certificate into this directory.

- **`-notext`**\
  Write certificates without their text.

- **`-config FILE`**\
  Read the settings from this file.

- **`-name SECTION`**\
  The section with those of the authority.

- **`-section SECTION`**\
  The same as the option before it.

- **`-cert FILE`**\
  The certificate of the authority.

- **`-certform FORMAT`**\
  The format of that: PEM, DER, or P12.

- **`-keyfile FILE`**\
  Its private key.

- **`-keyform FORMAT`**\
  The format of that: PEM, DER, or P12.

- **`-passin SOURCE`**\
  Where the password of the key comes from.

- **`-key PASSWORD`**\
  The password, for everyone on the machine to see.

- **`-selfsign`**\
  Each request is signed with the key that it has.

- **`-policy SECTION`**\
  The section that says which names a request needs.

- **`-preserveDN`**\
  Keep all names of the request in their order.

- **`-noemailDN`**\
  Leave the address for mail out of the subject.

- **`-subj NAME`**\
  Take this subject, and not that of the request.

- **`-utf8`**\
  Names are in UTF-8, and not in Latin-1.

- **`-multivalue-rdn`**\
  Nothing: a plus sign always joins two parts of a name.

- **`-extensions SECTION`**\
  Add the extensions of this section.

- **`-extfile FILE`**\
  Read them from this file.

- **`-md DIGEST`**\
  Sign with this digest.

- **`-sigopt NAME:VALUE`**\
  How to sign: `rsa_padding_mode`, `rsa_pss_saltlen`, or `rsa_mgf1_md`, or for SM2 distid or hexdistid, the identifier of whoever signs.

- **`-days NUMBER`**\
  How long a certificate counts.

- **`-startdate TIME`**\
  When it begins to count: \[CC]YYMMDDHHMMSSZ or today.

- **`-not_before TIME`**\
  The same as the option before it.

- **`-enddate TIME`**\
  When it ends, in the same form.

- **`-not_after TIME`**\
  The same as the option before it.

- **`-dateopt FORM`**\
  How dates are shown: `rfc_822` or `iso_8601`.

- **`-create_serial`**\
  Begin with a random serial number if there is none yet.

- **`-rand_serial`**\
  Give each certificate a random serial number.

- **`-batch`**\
  Ask nothing.

- **`-verbose`**\
  Tell more.

- **`-quiet`**\
  Tell less, which changes nothing here.

- **`-gencrl`**\
  Write a list of what is revoked.

- **`-crldays NUMBER`**\
  The days until the next list.

- **`-crlhours NUMBER`**\
  The hours until then.

- **`-crlsec NUMBER`**\
  The seconds until then.

- **`-crl_lastupdate TIME`**\
  When the list was made.

- **`-crl_nextupdate TIME`**\
  When the next one is due.

- **`-crlexts SECTION`**\
  Add the extensions of this section to the list.

- **`-revoke FILE`**\
  Revoke the certificate in this file.

- **`-crl_reason REASON`**\
  Why, such as keyCompromise or superseded.

- **`-crl_hold OID`**\
  It is on hold, and what to do with it.

- **`-crl_compromise TIME`**\
  Its key is known to others since then.

- **`-crl_CA_compromise TIME`**\
  That of its authority is.

- **`-valid FILE`**\
  Add the certificate in this file to what was signed.

- **`-status SERIAL`**\
  Tell whether the certificate with this number is revoked. The exit status is 1 whatever the answer is, so only the text counts.

- **`-updatedb`**\
  Mark what has ended.

- **`-vfyopt NAME:VALUE`**\
  How to check requests: distid or hexdistid, the identifier of a signer with SM2.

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

### rehash

`openssl rehash [OPTION]... [FOLDER]...`

Name each certificate and each list of revoked ones in a folder by the hash of its subject or issuer, with a link. The files are those that end with `.pem`, `.crt`, `.cer`, or `.crl`.

Programs that use OpenSSL find an authority in such a folder by the name of its link, as `-CApath` does. Without a folder it takes those of `SSL_CERT_DIR`, with colons between them, or else `/etc/ssl/certs`. A link that is right stays, new ones are moved into place, and those that nothing needs go last, so a program that looks meanwhile finds each certificate. The exit status is the number of errors.

Every link whose name has the form of a hash, such as 1b6946b1.0, belongs to this command, whoever made it. A file that is no link stays, whatever its name is.

- **`-h`**\
  Show this help.

- **`-old`**\
  Make the names that versions before 1.0.0 look for.

- **`-compat`**\
  Make both kinds of names.

- **`-n`**\
  Leave the links that are there.

- **`-v`**\
  Show each link that is made or removed.

### storeutl

`openssl storeutl [OPTION]... FILE`

Show the certificates, keys, lists, and parameters of a file, or the names in a folder.

FILE can also be a URI such as `file:/etc/ssl/cert.pem`. The exit status is the number of the keys, packages, and files that did not open.

- **`-certs`**\
  Only the certificates.

- **`-keys`**\
  Only the private keys.

- **`-crls`**\
  Only the lists of revoked certificates.

- **`-subject NAME`**\
  In a folder that rehash made: what has this name, such as /O=Example/CN=a.

- **`-r`**\
  Read what a folder names too.

- **`-passin SOURCE`**\
  Where the password of the keys comes from.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-text`**\
  Show each thing as text.

- **`-noout`**\
  Do not write the things themselves.

### cmp

`openssl cmp [OPTION]...`

Ask an authority for certificates over the Certificate Management Protocol.

Those under Checks of a certificate count too.

The names of commands are those of RFC 9810 and RFC 9483. A request goes out signed with `-cert` and `-key`, or with a code that a password makes, which `-ref` names and `-secret` has. The answer has to be protected too, by the same password or by a server that `-trusted` or `-srvcert` vouches for. A new certificate counts when its key is the one that was asked for, and with `-out_trusted` when those authorities vouch for it. If not, the server learns so, no file has it, and the exit status is 1.

All options but `-config` and `-section` can stand in the settings, without the hyphen and in the section cmp or in those that `-section` names. An empty value there or here takes the option back. Several files have commas between them.

The word pass, env, or file stands ahead of a password, as under Passwords above. A key that the server makes comes signed and locked, and goes into the file of `-newkeyout`, which nobody else can read.

With `-use_mock_srv` the program is its own server, and with `-port` it is one for others over HTTP. Such a server is for trying a client: it gives everybody the certificate of `-rsp_cert` and the key of `-rsp_key`, and makes neither.

What `-reqout` and `-rspout` write can be sent again with `-reqin`, or read again with `-rspin`.

- **`-config FILE`**\
  Read settings from this file, or from none with an empty word.

- **`-section NAMES`**\
  The sections of the settings that count, the last one most.

- **`-verbosity NUMBER`**\
  How much to say, from 0 to 8, where 3 is errors and 6 is usual.

- **`-cmd WORD`**\
  What to do: ir asks for a first certificate, cr for one more, p10cr for one with the request of `-csr`, kur for a new one in the place of an old one, rr for a revocation, and genm for information.

- **`-infotype NAME`**\
  The information for genm: caCerts, rootCaCert, certReqTemplate, crlStatusList, or another.

- **`-profile NAME`**\
  The profile of the certificate.

- **`-geninfo LIST`**\
  More in the head of requests, such as 1.2.3:int:5,1.2.4:str:text.

- **`-template FILE`**\
  Write the template for requests that comes to this file.

- **`-keyspec FILE`**\
  Write what that says about keys to this file.

- **`-newkey FILE`**\
  The key of the new certificate, which is private or, without a proof, public.

- **`-newkeypass SOURCE`**\
  Where the password of `-newkey` comes from.

- **`-centralkeygen`**\
  Let the server make the key.

- **`-newkeyout FILE`**\
  Write the key that the server made to this file.

- **`-subject NAME`**\
  The subject of the new certificate, such as "/O=Example/CN=www.example.com".

- **`-days NUMBER`**\
  How many days the new certificate should be valid from now.

- **`-reqexts SECTION`**\
  Ask for the extensions of this section of the settings.

- **`-sans LIST`**\
  Ask for these other names of the subject: hosts, addresses, mail, and URIs.

- **`-san_nodefault`**\
  Do not take other names from the old certificate.

- **`-policies SECTION`**\
  Ask for the policies of this section of the settings.

- **`-policy_oids LIST`**\
  Ask for these policies.

- **`-policy_oids_critical`**\
  Make the policies of `-policy_oids` critical.

- **`-popo NUMBER`**\
  How to prove to have the key: `-1` not at all, as the server makes it, 0 by the word of a registration authority, 1 by a signature, 2 by reading what comes back.

- **`-csr FILE`**\
  Take what a request (PKCS #10) says.

- **`-out_trusted FILES`**\
  Check the new certificate against these authorities.

- **`-implicit_confirm`**\
  Ask the server to go without a confirmation.

- **`-disable_confirm`**\
  Send no confirmation in any case.

- **`-certout FILE`**\
  Write the new certificate to this file.

- **`-chainout FILE`**\
  Write the certificates that lead from the new one to its root to this file.

- **`-oldcert FILE`**\
  The certificate to renew or to revoke.

- **`-issuer NAME`**\
  The issuer of the certificate to revoke, or the one to ask for a new one.

- **`-serial NUMBER`**\
  The number of the certificate to revoke.

- **`-revreason NUMBER`**\
  Why the certificate is revoked, from 0 to 10.

- **`-server URL`**\
  Where the server is, such as `http://ca.example.com:8080/pkix`.

- **`-proxy URL`**\
  A proxy on the way to the server.

- **`-no_proxy LIST`**\
  Hosts that need no proxy.

- **`-recipient NAME`**\
  The name of the server.

- **`-path PATH`**\
  The path on the server.

- **`-keep_alive NUMBER`**\
  Keep the connection open: 0 is no, 1 is if the server does, 2 is always.

- **`-msg_timeout NUMBER`**\
  How many seconds one answer can take.

- **`-total_timeout NUMBER`**\
  How many seconds all answers can take. A server can ask to be asked again later, and at least a second goes by between two such questions.

- **`-trusted FILES`**\
  Authorities for the signatures of the server.

- **`-untrusted FILES`**\
  Certificates that may stand between a signer and an authority.

- **`-srvcert FILE`**\
  The certificate of the server, which counts in any case.

- **`-expect_sender NAME`**\
  The name that the server has to have.

- **`-ignore_keyusage`**\
  Do not ask whether a certificate is for signatures.

- **`-unprotected_errors`**\
  Believe refusals that nothing protects.

- **`-no_cache_extracerts`**\
  Do not keep the certificates of a message for the next one. Those of a message whose protection is wrong are never kept, and no more than 1 MiB of them in all.

- **`-srvcertout FILE`**\
  Write the certificate of the server to this file.

- **`-extracertsout FILE`**\
  Write the certificates that came along to this file.

- **`-cacertsout FILE`**\
  Write the certificates of authorities that came to this file.

- **`-oldwithold FILE`**\
  The root to renew with `-infotype` rootCaCert.

- **`-newwithnew FILE`**\
  Write the new root to this file.

- **`-newwithold FILE`**\
  Write the new root, signed by the old one, to this file.

- **`-oldwithnew FILE`**\
  Write the old root, signed by the new one, to this file.

- **`-crlcert FILE`**\
  A certificate whose list of revoked ones is wanted.

- **`-oldcrl FILE`**\
  The list of revoked certificates that is there already.

- **`-crlout FILE`**\
  Write the list of revoked certificates that came to this file.

- **`-ref TEXT`**\
  The name of the password of `-secret`.

- **`-secret SOURCE`**\
  Where the password that both sides have comes from.

- **`-cert FILE`**\
  The certificate to sign with, with others that lead to its root.

- **`-own_trusted FILES`**\
  Check that certificate against these authorities.

- **`-key FILE`**\
  The private key of `-cert`.

- **`-keypass SOURCE`**\
  Where the password of `-key` comes from.

- **`-digest DIGEST`**\
  Sign with this digest, and not with sha256.

- **`-mac NAME`**\
  The code with a password: hmac-sha1, or such as hmacWithSHA256.

- **`-extracerts FILES`**\
  Send these certificates along with each message.

- **`-unprotected_requests`**\
  Protect no request.

- **`-certform FORMAT`**\
  Write certificates in PEM or DER.

- **`-crlform FORMAT`**\
  Write lists of revoked ones in PEM or DER.

- **`-keyform FORMAT`**\
  The format of private keys.

- **`-otherpass SOURCE`**\
  Where the password of files with certificates comes from.

- **`-tls_used`**\
  Speak TLS with the server.

- **`-tls_cert FILE`**\
  The certificate to show over TLS, with others that lead to its root.

- **`-tls_key FILE`**\
  The private key of `-tls_cert`.

- **`-tls_keypass SOURCE`**\
  Where the password of `-tls_key` comes from.

- **`-tls_extra FILES`**\
  Show the certificates of these files over TLS too.

- **`-tls_trusted FILES`**\
  Authorities for the certificate of the server over TLS.

- **`-tls_host NAME`**\
  The name in that certificate, if not that of `-server`.

- **`-batch`**\
  Do not ask for passwords.

- **`-repeat NUMBER`**\
  Do all of it this many times.

- **`-reqin FILES`**\
  Send the requests in these files.

- **`-reqin_new_tid`**\
  Give the requests of `-reqin` a new identifier of the transaction.

- **`-reqout FILES`**\
  Write the requests to these files.

- **`-reqout_only FILE`**\
  Write the first request to this file, and send nothing.

- **`-rspin FILES`**\
  Take the answers from these files, and not from a server.

- **`-rspout FILES`**\
  Write the answers to these files.

- **`-use_mock_srv`**\
  Ask the server in this program, without a network.

- **`-port PORT`**\
  Be a server that answers at this port.

- **`-max_msgs NUMBER`**\
  End after this many requests.

- **`-srv_ref TEXT`**\
  The name of the password of this server.

- **`-srv_secret SOURCE`**\
  Where the password that this server and its clients have comes from.

- **`-srv_cert FILE`**\
  The certificate of this server.

- **`-srv_key FILE`**\
  The private key of `-srv_cert`.

- **`-srv_keypass SOURCE`**\
  Where the password of `-srv_key` comes from.

- **`-srv_trusted FILES`**\
  Authorities for the clients of this server.

- **`-srv_untrusted FILES`**\
  Certificates that may stand between a client and an authority.

- **`-ref_cert FILE`**\
  The certificate that this server gives, ahead of `-rsp_cert`.

- **`-rsp_cert FILE`**\
  The certificate that this server gives.

- **`-rsp_key FILE`**\
  The private key that this server gives.

- **`-rsp_keypass SOURCE`**\
  Where the password of `-rsp_key` comes from.

- **`-rsp_crl FILE`**\
  The list of revoked certificates that this server gives.

- **`-rsp_extracerts FILES`**\
  Certificates to send along with that of `-rsp_cert`.

- **`-rsp_capubs FILES`**\
  Certificates of authorities that this server gives.

- **`-rsp_newwithnew FILE`**\
  The new root that this server gives.

- **`-rsp_newwithold FILE`**\
  The new root, signed by the old one.

- **`-rsp_oldwithnew FILE`**\
  The old root, signed by the new one.

- **`-poll_count NUMBER`**\
  How many times a client has to ask again.

- **`-check_after NUMBER`**\
  How many seconds a client should wait before it asks again.

- **`-grant_implicitconf`**\
  Go without a confirmation if the client asks for that.

- **`-pkistatus NUMBER`**\
  The status that this server gives, from 0 to 6.

- **`-failure NUMBER`**\
  Why this server refuses: the number of one reason, from 0 to 26.

- **`-failurebits NUMBER`**\
  The reasons of a refusal as a sum of bits.

- **`-statusstring TEXT`**\
  The reason of a refusal in words.

- **`-send_error`**\
  Answer all requests with an error.

- **`-send_unprotected`**\
  Protect no answer.

- **`-send_unprot_err`**\
  Protect no refusal.

- **`-accept_unprotected`**\
  Take requests that nothing protects.

- **`-accept_unprot_err`**\
  Take errors that nothing protects.

- **`-accept_raverified`**\
  Take the word of a registration authority for a proof.

### ocsp

`openssl ocsp [OPTION]...`

Ask whether certificates are revoked, and answer such questions. A digest such as `-sha256` names the certificates behind it.

With `-port` it is a server for such questions, over HTTP, and answers from the list of ca. That is read again when it changes. With `-index` and `-reqin` it answers one question from a file. A certificate whose time is over is unknown to it.

The exit status does not say whether a certificate is good, since it is 0 for a revoked one too: what counts is the text of the answer, with the warnings about a nonce that is missing and times that are not valid.

A server is given 30 seconds to answer, or as many as `-timeout` says.

It also takes the options under Trust below. Those under Checks of a certificate count too.

- **`-issuer FILE`**\
  The certificate of the issuer of those that follow.

- **`-cert FILE`**\
  Ask about the certificate in this file.

- **`-serial NUMBER`**\
  Ask about the one with this number.

- **`-reqin FILE`**\
  Take the request in this file.

- **`-nonce`**\
  Add a number that the response has to repeat.

- **`-no_nonce`**\
  Add none.

- **`-signer FILE`**\
  Sign the request with this certificate.

- **`-signkey FILE`**\
  Its private key, which can be in the file of `-signer`.

- **`-no_certs`**\
  Leave out the certificate of the signer.

- **`-sign_other FILE`**\
  Add the certificates of this file too.

- **`-url URL`**\
  The responder: `http://HOST:PORT/PATH`, or with https.

- **`-host HOST:PORT`**\
  Its host and its port.

- **`-path PATH`**\
  Its path.

- **`-proxy URL`**\
  Ask by way of this proxy.

- **`-no_proxy LIST`**\
  The hosts that are asked without a proxy.

- **`-header NAME=VALUE`**\
  Add this field to the request of HTTP.

- **`-timeout NUMBER`**\
  Wait for no more than these seconds.

- **`-respin FILE`**\
  Take the response in this file.

- **`-req_text`**\
  Show the request.

- **`-resp_text`**\
  Show the response.

- **`-text`**\
  Show both.

- **`-reqout FILE`**\
  Write the request to this file.

- **`-respout FILE`**\
  Write the response to this file.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-noverify`**\
  Look at no signature and at no nonce.

- **`-verify_other FILE`**\
  Look for the signer in this file too.

- **`-trust_other`**\
  Trust the certificates of that file.

- **`-VAfile FILE`**\
  Trust the signers in this file.

- **`-no_intern`**\
  Do not look for the signer in the response.

- **`-no_signature_verify`**\
  Do not check the signature.

- **`-no_cert_verify`**\
  Do not check the certificate of the signer.

- **`-no_chain`**\
  Do not take what leads to an authority from the response.

- **`-no_cert_checks`**\
  Do not ask whether the signer may speak for the issuer.

- **`-no_explicit`**\
  Do not let a trusted root for OCSP speak for others.

- **`-validity_period NUMBER`**\
  How many seconds the clocks may be apart.

- **`-status_age NUMBER`**\
  How old a status may be, in seconds.

- **`-index FILE`**\
  Answer from this database of openssl ca.

- **`-CA FILE`**\
  The authority whose database it is.

- **`-rsigner FILE`**\
  The certificate of the responder.

- **`-rkey FILE`**\
  Its private key, which can be in the file of `-rsigner`.

- **`-passin SOURCE`**\
  Where the password of that key comes from.

- **`-rmd DIGEST`**\
  Sign with this digest.

- **`-rsigopt NAME:VALUE`**\
  How to sign: `rsa_padding_mode`, `rsa_pss_saltlen`, or `rsa_mgf1_md`, or for SM2 distid or hexdistid, the identifier of whoever signs.

- **`-rcid DIGEST`**\
  Name certificates with this digest, and not as the request does.

- **`-rother FILE`**\
  Add the certificates of this file to responses.

- **`-resp_no_certs`**\
  Add no certificate.

- **`-resp_key_id`**\
  Name the responder by the digest of its key.

- **`-nmin NUMBER`**\
  The minutes until there is more to know.

- **`-ndays NUMBER`**\
  The days until then.

- **`-badsig`**\
  Damage the signature, for a test.

- **`-port NUMBER`**\
  Wait for requests at this port.

- **`-nrequest NUMBER`**\
  End after so many requests.

- **`-multi NUMBER`**\
  How many clients can be served at once.

- **`-ignore_err`**\
  Go on after a damaged request.

### ts

`openssl ts -query|-reply|-verify [OPTION]...`

Get a time for a file from a time stamping authority, answer as one, and check what one has answered. A digest such as `-sha512` is the one of the request or of the signature.

The settings are those of the section that `-section` or the setting `default_tsa` in the section tsa names: serial, `signer_cert`, `signer_key`, certs, `signer_digest`, `default_policy`, `other_policies`, digests, accuracy (secs:1, millisecs:500, microsecs:100), ordering, `tsa_name`, `ess_cert_id_chain`, `ess_cert_id_alg`, and `clock_precision_digits`. The certificate of the signer needs the extended use timeStamping alone, and critical.

A request or an answer whose digest is not as long as its name says is refused.

Several runs can take their numbers from one file at the same time: the directory of that file is locked while one of them gets its number. The file is always a new one, as those of `ca` are.

It also takes the options under Trust below. Those under Checks of a certificate count too.

- **`-query`**\
  Ask for a time.

- **`-reply`**\
  Answer as an authority, or show an answer.

- **`-verify`**\
  Check an answer.

- **`-in FILE`**\
  Take the request or the answer of this file.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-text`**\
  Write it as text.

- **`-data FILE`**\
  The file that gets a time.

- **`-digest DIGITS`**\
  The digest of that, in place of the file.

- **`-queryfile FILE`**\
  The request that the answer is for.

- **`-token_in`**\
  The file of `-in` holds a token alone.

- **`-token_out`**\
  Write the token of the answer alone.

- **`-tspolicy OID`**\
  The policy that the authority has to go by, or its usual one.

- **`-no_nonce`**\
  Leave out the random number.

- **`-cert`**\
  The answer should have the certificate of its signer.

- **`-config FILE`**\
  Read the settings from this file.

- **`-section SECTION`**\
  The section with those of the authority.

- **`-signer FILE`**\
  The certificate of the authority.

- **`-inkey FILE`**\
  The private key of the authority.

- **`-chain FILE`**\
  Certificates to send with that of the authority.

- **`-passin SOURCE`**\
  Where the password of the private key comes from.

- **`-untrusted FILES`**\
  Files with certificates that may stand between, with commas between them.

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

### pkcs7

`openssl pkcs7 [OPTION]...`

Show a PKCS #7 structure, write it in another format, or take the certificates and lists out of it.

- **`-in FILE`**\
  Read the structure from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

- **`-noout`**\
  Do not write the structure.

- **`-print_certs`**\
  Write the certificates and lists in it, and not the structure.

- **`-text`**\
  With `-print_certs`: show each certificate as text.

- **`-quiet`**\
  With `-print_certs`: write the certificates without their names.

- **`-print`**\
  Show each field of the structure.

### crl2pkcs7

`openssl crl2pkcs7 [OPTION]...`

Put certificates and a list of revoked ones into a PKCS #7 structure that has no signer.

- **`-in FILE`**\
  Read the list from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER.

- **`-nocrl`**\
  Read no list, and put none in.

- **`-certfile FILE`**\
  Put the certificates of this file in; more than one file can be named.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  The format to write: PEM or DER.

### nseq

`openssl nseq [OPTION]...`

Take apart a sequence of certificates of the kind that Netscape had, or make one.

- **`-in FILE`**\
  Read from this file, and not from standard input.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-toseq`**\
  Make a sequence of certificates, and do not take one apart.

### cms

`openssl cms [OPTION]... [CERTIFICATE]...`

Sign, check, encrypt, decrypt, and show messages.

The certificates behind the options are those of the people who get an encrypted message. `-signer` and `-inkey` can stand several times, for several signers. A message is read and written as S/MIME, with the headers of mail, unless `-inform` and `-outform` say otherwise.

The exit status is 1 for a wrong option, 2 for a file that does not open or a bad certificate, 3 when a message cannot be made, and 4 when one does not open or its signature is wrong. A line tells why. Without `-recip` each certificate in the message is tried, and a wrong key writes nothing.

It also takes the options under Trust below. Those under Checks of a certificate count too.

- **`-encrypt`**\
  Encrypt a message for recipients.

- **`-decrypt`**\
  Decrypt a message.

- **`-sign`**\
  Sign a message.

- **`-resign`**\
  Add signers to a message that is signed.

- **`-verify`**\
  Check the signatures of a message.

- **`-sign_receipt`**\
  Sign a receipt for a message that asks for one.

- **`-verify_receipt FILE`**\
  Check the receipt in this file against the message.

- **`-digest_create`**\
  Put a message with its digest.

- **`-digest_verify`**\
  Check such a digest.

- **`-compress`**\
  Compress a message.

- **`-uncompress`**\
  Give a compressed message back.

- **`-EncryptedData_encrypt`**\
  Encrypt a message with the key of `-secretkey` itself.

- **`-EncryptedData_decrypt`**\
  Decrypt such a message.

- **`-data_create`**\
  Put a message as mere data.

- **`-data_out`**\
  Give such data back.

- **`-cmsout`**\
  Read a structure and write it again.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-inform FORMAT`**\
  The format of the input: SMIME, PEM, or DER.

- **`-outform FORMAT`**\
  The format of the output, the same way.

- **`-content FILE`**\
  The content that a structure signs without having it.

- **`-binary`**\
  Leave the ends of lines as they are.

- **`-crlfeol`**\
  End the lines of mail with CR LF.

- **`-text`**\
  Add headers for plain text, or take them away.

- **`-stream`**\
  Write lengths that an end mark tells.

- **`-indef`**\
  The same as `-stream`.

- **`-noindef`**\
  Nothing, since that is the default.

- **`-to TEXT`**\
  The header To of the mail.

- **`-from TEXT`**\
  The header From of the mail.

- **`-subject TEXT`**\
  The header Subject of the mail.

- **`-config FILE`**\
  Read the names of objects from this file.

- **`-inkey FILE`**\
  The private key.

- **`-keyform FORMAT`**\
  The format of the key: PEM, DER, or P12.

- **`-passin SOURCE`**\
  Where the password of the key comes from.

- **`-recip FILE`**\
  The certificate of a recipient.

- **`-certfile FILE`**\
  More certificates, to send or to look for signers in.

- **`-signer FILE`**\
  The certificate of a signer, or where to write those.

- **`-md DIGEST`**\
  The digest, which is SHA-256 else.

- **`-nodetach`**\
  Put the content in the structure.

- **`-nocerts`**\
  Do not send the certificates of signers.

- **`-noattr`**\
  Sign the content and nothing besides.

- **`-nosmimecap`**\
  Do not say which ciphers the signer can read.

- **`-nosigs`**\
  Do not check signatures.

- **`-noverify`**\
  Do not check the certificates of signers.

- **`-nointern`**\
  Do not look for signers in the message itself.

- **`-rctform FORMAT`**\
  The format of the receipt.

- **`-asciicrlf`**\
  Trim spaces and empty lines at the ends, and say so.

- **`-econtent_type NAME`**\
  The type of the content, which is data else.

- **`-keyid`**\
  Name certificates by the identifiers of their keys.

- **`-keyopt NAME:VALUE`**\
  How the key before this signs or gets its message.

- **`-pwri_password TEXT`**\
  A password for the message.

- **`-secretkey HEX`**\
  A key that both sides have.

- **`-secretkeyid HEX`**\
  The identifier of that key.

- **`-originator FILE`**\
  The certificate of who encrypted it.

- **`-wrap CIPHER`**\
  How a key on a curve wraps the key.

- **`-aes128-wrap`**\
  The same with AES and 128 bits.

- **`-aes192-wrap`**\
  The same with 192 bits.

- **`-aes256-wrap`**\
  The same with 256 bits.

- **`-des3-wrap`**\
  The same with Triple DES.

- **`-debug_decrypt`**\
  Nothing more, since a wrong key is always told.

- **`-digest HEX`**\
  Sign this digest of a content that is elsewhere.

- **`-cades`**\
  Sign or check the name of the certificate.

- **`-no_signing_time`**\
  Do not sign the time.

- **`-receipt_request_all`**\
  Ask all recipients for a receipt.

- **`-receipt_request_first`**\
  Ask those who get the message first.

- **`-receipt_request_print`**\
  Show what a message asks for.

- **`-no_content_verify`**\
  Do not check the digest of the content.

- **`-no_attr_verify`**\
  Do not check signatures of attributes.

- **`-verify_retcode`**\
  End with 32 and the reason if a check fails.

- **`-certsout FILE`**\
  Write the certificates of the message to this file.

- **`-noout`**\
  Do not write the structure.

- **`-print`**\
  Show the structure as text.

- **`-nameopt LIST`**\
  How names are shown.

### smime

`openssl smime [OPTION]... [CERTIFICATE]...`

Sign, check, encrypt, and decrypt messages in the older format.

It makes the messages of PKCS #7 where cms makes those of CMS, and each reads the other's. The exit status is that of cms.

It also takes the options under Trust below. Those under Checks of a certificate count too.

- **`-encrypt`**\
  Encrypt a message for recipients.

- **`-decrypt`**\
  Decrypt a message.

- **`-sign`**\
  Sign a message.

- **`-resign`**\
  Add signers to a message that is signed.

- **`-verify`**\
  Check the signatures of a message.

- **`-pk7out`**\
  Write the PKCS #7 structure as PEM.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-inform FORMAT`**\
  The format of the input: SMIME, PEM, or DER.

- **`-outform FORMAT`**\
  The format of the output, the same way.

- **`-content FILE`**\
  The content that a structure signs without having it.

- **`-binary`**\
  Leave the ends of lines as they are.

- **`-crlfeol`**\
  End the lines of mail with CR LF.

- **`-text`**\
  Add headers for plain text, or take them away.

- **`-stream`**\
  Write lengths that an end mark tells.

- **`-indef`**\
  The same as `-stream`.

- **`-noindef`**\
  Nothing, since that is the default.

- **`-to TEXT`**\
  The header To of the mail.

- **`-from TEXT`**\
  The header From of the mail.

- **`-subject TEXT`**\
  The header Subject of the mail.

- **`-config FILE`**\
  Read the names of objects from this file.

- **`-inkey FILE`**\
  The private key.

- **`-keyform FORMAT`**\
  The format of the key: PEM, DER, or P12.

- **`-passin SOURCE`**\
  Where the password of the key comes from.

- **`-recip FILE`**\
  The certificate of a recipient.

- **`-certfile FILE`**\
  More certificates, to send or to look for signers in.

- **`-signer FILE`**\
  The certificate of a signer, or where to write those.

- **`-md DIGEST`**\
  The digest, which is SHA-256 else.

- **`-nodetach`**\
  Put the content in the structure.

- **`-nocerts`**\
  Do not send the certificates of signers.

- **`-noattr`**\
  Sign the content and nothing besides.

- **`-nosmimecap`**\
  Do not say which ciphers the signer can read.

- **`-nosigs`**\
  Do not check signatures.

- **`-noverify`**\
  Do not check the certificates of signers.

- **`-nointern`**\
  Do not look for signers in the message itself.

- **`-nochain`**\
  Do not use the certificates of the message as links.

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
  `rsa_padding_mode`, `rsa_pss_saltlen`, distid for SM2, or one of ML-DSA and SLH-DSA that pkeyutl has.

- **`-keyform FORMAT`**\
  The format of the key: PEM, DER, or P12; any of them without this.

- **`-passin SOURCE`**\
  Where the password of the key comes from.

- **`-hmac KEY`**\
  Make an HMAC with this key, for everyone on the machine to see.

- **`-mac NAME`**\
  Make an HMAC, or CMAC, Poly1305, or SipHash. `-macopt` has the key.

- **`-macopt NAME:VALUE`**\
  key:TEXT, hexkey:DIGITS, or cipher:NAME.

### mac

`openssl mac [OPTION]... NAME`

Make the code of a file with a key: HMAC, CMAC, GMAC, KMAC128, KMAC256, Poly1305, or SipHash. Everyone on the machine can see the key among the arguments.

`-macopt` takes key:TEXT or hexkey:DIGITS, which every code needs, and digest for HMAC, cipher for CMAC and GMAC, iv or hexiv for GMAC, custom or hexcustom, size, and xof for KMAC, and size, c-rounds, and d-rounds for SipHash.

It writes the code in hexadecimal digits.

- **`-in FILE`**\
  Read this file, and not standard input.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-binary`**\
  Write the bytes as they are, and no digits.

- **`-cipher CIPHER`**\
  The cipher: one in CBC mode for CMAC, and one in GCM for GMAC.

- **`-digest DIGEST`**\
  The digest for HMAC.

- **`-macopt NAME:VALUE`**\
  Key, hexkey, iv, hexiv, size, custom, xof, c-rounds, d-rounds, digest, or cipher.

### kdf

`openssl kdf [OPTION]... NAME`

Make a key: HKDF, TLS1-PRF, TLS13-KDF, PBKDF2, SCRYPT, ARGON2ID, ARGON2I, ARGON2D, SSKDF, X963KDF, X942KDF-ASN1, X942KDF-CONCAT, SSHKDF, KBKDF, KRB5KDF, or PKCS12KDF. Everyone on the machine can see a secret among the arguments.

`-kdfopt` takes these names. One with a star can begin with hex, and has hexadecimal digits then:

```
HKDF           key* salt* info* mode (EXTRACT_ONLY, EXPAND_ONLY)
TLS1-PRF       secret* seed*
TLS13-KDF      key* salt* mode prefix* label* data*
PBKDF2         pass* salt* iter pkcs5
SCRYPT         pass* salt* n r p maxmem_bytes
ARGON2ID       pass* salt* secret* ad* iter memcost lanes
SSKDF          key* salt* info* mac maclen
X963KDF        key* info*
X942KDF-CONCAT key* info*
X942KDF-ASN1   key* cekalg partyu-info* use-keybits
SSHKDF         key* xcghash* session_id* type (A to F)
KBKDF          key* salt* info* seed* mode (counter, feedback) use-l
               use-separator r
KRB5KDF        key* constant*
PKCS12KDF      pass* salt* iter id
```

The digest, the cipher, and the MAC can stand there as digest, cipher, and mac too.

- **`-keylen NUMBER`**\
  How many bytes to make.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-binary`**\
  Write the bytes as they are, and no digits.

- **`-digest DIGEST`**\
  The digest to make them with.

- **`-cipher CIPHER`**\
  The cipher, for CMAC and KRB5KDF.

- **`-mac NAME`**\
  HMAC, CMAC, KMAC128, or KMAC256.

- **`-kdfopt NAME:VALUE`**\
  What goes in: openssl(1) has the names for each.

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

- **`-sess_out FILE`**\
  Write the session, with its secret, to this file.

- **`-sess_in FILE`**\
  Go on with the session of this file, if the server does.

- **`-reconnect`**\
  Connect five more times, and go on with the session.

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

- **`-num_tickets NUMBER`**\
  How many tickets a new client of TLS 1.3 gets, which is 2 without this.

- **`-no_cache`**\
  Keep no session here, which counts with `-no_ticket`.

### s\_time

`openssl s_time [OPTION]...`

Time how many connections with TLS a server takes. Each one shows as a star, or as r if it went on with a session.

It also takes the options under Trust below. Those under TLS count too.

Without `-new` and `-reuse`, both kinds are timed. The rate is that of the time that the processor of this side took.

A server with TLS 1.3 says only behind the handshake how to go on with a session, so `-reuse` needs `-www` to read that. No connection fails because of the certificate.

- **`-connect HOST:PORT`**\
  The server, which is localhost:4433 without this.

- **`-new`**\
  Time new connections alone.

- **`-reuse`**\
  Time alone those that go on with a session.

- **`-time NUMBER`**\
  For how many seconds each kind is timed, which is 30 without this.

- **`-www PAGE`**\
  Ask for this page on each connection, and read it.

- **`-verify NUMBER`**\
  Look at the certificate, with so many authorities between the ends, and go on.

- **`-cert FILE`**\
  The certificate of this side.

- **`-key FILE`**\
  Its private key, which can be in the file of `-cert`.

- **`-certform FORMAT`**\
  The format of the certificate.

- **`-keyform FORMAT`**\
  The format of the key.

- **`-pass SOURCE`**\
  Where the password of the key is.

- **`-cafile FILE`**\
  The same as `-CAfile`.

- **`-nameopt LIST`**\
  How names are shown.

### sess\_id

`openssl sess_id [OPTION]...`

Show a session of TLS that `s_client` `-sess_out` wrote. Who has its secret can read what its connections sent.

A file with a session has the secret of its connections. Who can read it can read what they sent, and can go on with the session, so a new one gets the mode 0600.

- **`-in FILE`**\
  Read the session from this file, and not from standard input.

- **`-inform FORMAT`**\
  The format of that: PEM or DER; any of them without this.

- **`-out FILE`**\
  Write to this file, and not to standard output.

- **`-outform FORMAT`**\
  PEM, DER, or NSS, which is a line for a log of keys.

- **`-text`**\
  Show the session as text, with its secret.

- **`-cert`**\
  Write the certificate of the server.

- **`-noout`**\
  Do not write the session.

- **`-context TEXT`**\
  Write the session with this for its context.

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

The lists of algorithms have those that are here, in the layout and under the names of the original. In braces stand all the names of one, with its number first. Several lists come in an order of their own, with an empty line between them.

- **`-1`**\
  One name on each line.

- **`-select NAME`**\
  Only the algorithms of this name.

- **`-commands`**\
  The commands.

- **`-standard-commands`**\
  The commands.

- **`-digest-commands`**\
  The digests that are commands.

- **`-cipher-commands`**\
  The ciphers that are commands.

- **`-objects`**\
  The object identifiers that have a name.

- **`-all-algorithms`**\
  Each list of algorithms.

- **`-digest-algorithms`**\
  The digests.

- **`-cipher-algorithms`**\
  The ciphers.

- **`-kdf-algorithms`**\
  What makes keys of a secret or a password.

- **`-mac-algorithms`**\
  The codes with a key.

- **`-signature-algorithms`**\
  The signatures.

- **`-key-exchange-algorithms`**\
  How two keys agree on a secret.

- **`-kem-algorithms`**\
  How a key takes a secret in.

- **`-asymcipher-algorithms`**\
  What encrypts for a key.

- **`-public-key-algorithms`**\
  The kinds of keys.

- **`-public-key-methods`**\
  What they are for.

- **`-key-managers`**\
  The kinds of keys, and those for TLS alone.

- **`-skey-managers`**\
  The kinds of secret keys.

- **`-random-generators`**\
  Where random numbers come from.

- **`-random-instances`**\
  The same for each use.

- **`-tls-groups`**\
  The groups that TLS has.

- **`-all-tls-groups`**\
  The same, with each name.

- **`-tls1_2`**\
  Those of TLS 1.2.

- **`-tls1_3`**\
  Those of TLS 1.3, as without this.

- **`-tls-signature-algorithms`**\
  The signatures that TLS has.

- **`-store-loaders`**\
  From where keys are read.

- **`-providers`**\
  Who made these algorithms: one alone.

- **`-engines`**\
  The same for the older kind of modules.

- **`-disabled`**\
  What is not here.

### engine

`openssl engine [NAME]... [OPTION]... [NAME]...`

Show the engines, which are modules of an older kind. None can be loaded here, so there is only "dynamic", which stands for those.

Any other name fails, since there is nothing to load.

- **`-v`**\
  The names of its commands.

- **`-vv`**\
  What each does too.

- **`-vvv`**\
  What each takes too.

- **`-vvvv`**\
  The same.

- **`-c`**\
  What it can do: nothing.

- **`-t`**\
  Whether it can be used: no.

- **`-tt`**\
  The same.

- **`-pre NAME:VALUE`**\
  Give it this command.

- **`-post NAME:VALUE`**\
  Nothing, since nothing is loaded.

### errstr

`openssl errstr NUMBER...`

Say what the numbers of errors mean, which are the digits behind "error:".

The numbers are those of the original, version 3.5. No message here has one, so this is for those in the messages of other programs.

### fipsinstall

`openssl fipsinstall -module FILE [OPTION]...`

Check the settings of a module that was examined for FIPS 140. No such module can be loaded here, so none can be tested or set up either.

With `-verify` it computes the code of the file, and compares it with the one in the settings. The key of that code has to be in `-macopt`, as in hexkey:DIGITS. Anything else fails with a message.

- **`-module FILE`**\
  The file of the module.

- **`-verify`**\
  Check that the settings are those of this file.

- **`-in FILE`**\
  The settings, for `-verify`.

- **`-out FILE`**\
  Where the settings of a module would go.

- **`-section_name NAME`**\
  Their section, which is `fips_sect` else.

- **`-provider_name NAME`**\
  What they call the module.

- **`-mac_name NAME`**\
  The code over the file, which is HMAC else.

- **`-macopt NAME:VALUE`**\
  What mac(1) takes, such as hexkey.

- **`-config FILE`**\
  Test whether a module comes with these settings.

- **`-noout`**\
  Write no settings.

- **`-quiet`**\
  Write no verdict either.

- **`-pedantic`**\
  The settings that are the strictest.

- **`-corrupt_desc NAME`**\
  A test that shall fail.

- **`-corrupt_type NAME`**\
  The tests that shall fail.

### skeyutl

`openssl skeyutl [OPTION]...`

Make a secret key that a module keeps and never shows. There is no such module here, so no key can be made: rand makes one that you keep.

It looks at its options, and then fails with a message.

- **`-genkey`**\
  Make a key.

- **`-skeymgmt NAME`**\
  Who is to keep it.

- **`-cipher CIPHER`**\
  The cipher that the key is for.

- **`-skeyopt NAME:VALUE`**\
  What the keeper has to know.

### srp

`openssl srp [OPTION]... [NAME]...`

Keep the file of the names that may log in by a password over TLS (RFC 5054). It has a number for each password, and no password.

The file has a line for each name, with a verifier in the place of the password (RFC 5054). Who has the file can try passwords against it, so what it replaces and its copy are never readable by everybody. It has to be there, and an empty one will do. A name that is deleted stays in it with the mark R, and counts again after `-add`. A name with the end of a line or with a backslash at its end is refused, and so is a note with the end of a line, as the file could not be read again.

The new file goes in with a new name, and the old one stays beside it with `.old` at its end. One run at a time changes it. Without `-srpvfile`, the settings name the file, as srpvfile in the section that `default_srp` in the section srp names. A password has 4 to 1023 characters.

- **`-add`**\
  Add names, or let those count again.

- **`-modify`**\
  Give names another password.

- **`-delete`**\
  Let names count no more.

- **`-list`**\
  Show the names, each with its whole line of the file. The second and the third field are the verifier and its salt, with which anyone can try passwords for that name as fast as a computer can. Keep what this shows as you keep the file.

- **`-srpvfile FILE`**\
  The file of the names.

- **`-config FILE`**\
  Settings that say which file it is.

- **`-name SECTION`**\
  Their section.

- **`-gn BITS`**\
  The group of a new name: 1024, 1536, 2048, 3072, 4096, 6144, or 8192, which it is else.

- **`-userinfo TEXT`**\
  A note about the name.

- **`-passin SOURCE`**\
  The password up to now.

- **`-passout SOURCE`**\
  The new password.

- **`-verbose`**\
  Say what is done.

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

### info

`openssl info OPTION`

Show one thing that is built in, and nothing beside it.

- **`-configdir`**\
  The folder of the settings and the certificates.

- **`-dirnamesep`**\
  What stands between a folder and a name.

- **`-listsep`**\
  What stands between the folders of a list.

- **`-seeds`**\
  Where random numbers come from.

- **`-dsoext`**\
  How the name of a shared library ends.

- **`-windowscontext`**\
  A setting of Windows, which nothing has here.

### speed

`openssl speed [OPTION]... [NAME]...`

Time the algorithms: all of them, or those with these names, such as sha256, aes, rsa2048, ecdsap256, sm2, or ML-KEM-768.

Each line has the thousands of bytes or the operations that one second takes. The time is that of the processor, or with `-elapsed` that of the clock.

- **`-evp NAME`**\
  This cipher or digest, whether or not it has a name below.

- **`-hmac DIGEST`**\
  HMAC with this digest.

- **`-cmac CIPHER`**\
  CMAC with this cipher.

- **`-decrypt`**\
  Decrypt with the cipher of `-evp`.

- **`-aead`**\
  Short sizes, and 13 bytes beside the text, for the cipher of `-evp`.

- **`-kem-algorithms`**\
  All that hand a secret to the owner of a key.

- **`-signature-algorithms`**\
  All signatures.

- **`-elapsed`**\
  Count all of the time, and not that of the processor alone.

- **`-seconds NUMBER`**\
  How long each of them runs.

- **`-bytes NUMBER`**\
  One size of the text, and not six.

- **`-misalign NUMBER`**\
  Begin the text so many bytes behind a round address.

- **`-multi NUMBER`**\
  Run so many processes at once.

- **`-testmode`**\
  Run each of them once, and tell of no time.

- **`-mlock`**\
  Keep the memory out of the swap space.

- **`-mr`**\
  Write lines for programs.

- **`-async_jobs NUMBER`**\
  Taken, and without effect: nothing here runs beside the processor.

### Trust

The authorities that count, for cms, crl, ocsp, pkcs12, `s_client`, `s_server`, smime, ts, and verify. Without any of these, they are those of the system. Each of the three options with `-no` closes its own source, and leaves the others open. When several authorities have the same name, the one whose key made the signature counts.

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

For cms, ocsp, `s_client`, smime, ts, and verify.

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

- **`-check_ss_sig`**\
  Look at the signature of a certificate that vouches for itself too. It proves nothing about who made it.

### TLS

For `s_client`, `s_server`, and `s_time`.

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

- **`-no_ticket`**\
  No tickets, so that a server keeps the sessions itself.

- **`-no_renegotiation`**\
  Nothing, since no session is renegotiated.

## Configuration

`ca`, `req`, `ts`, and `x509 -extfile` read settings from a file: `name = value` in sections that begin with `[ name ]`, with `$name`, `${section::name}`, and `$ENV::name` for the values of others, and a number sign before a comment. `.include` reads another file or a directory.

The section `req` names the sections for the names that are asked for (`distinguished_name`), for the extensions of a request (`req_extensions`), and for those of a certificate (`x509_extensions`), and has `default_bits`, `default_md`, `default_keyfile`, `encrypt_key`, `prompt`, `string_mask`, and `utf8`.

Extensions are written as in x509v3\_config(5ssl), such as:

```
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature, keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:www.example.com, IP:192.0.2.7
```

## Exit status

0 when all went well, 1 otherwise, and 2 when `verify` finds something wrong with a certificate. `cms` and `smime` have more of them, and `rehash` and `storeutl` count their errors.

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

- `list` has no `-encoders`, `-decoders`, `-options`, and `-verbose`.
- `cmp` shows no certificate in full, whatever `-verbosity` says, and a setting that has no meaning here is refused.
- Nothing can be loaded, so `engine` shows nothing but its own name, `fipsinstall` only checks the code of a file, and `skeyutl` makes no key.
- TLS takes a key for RSA-PSS alone only if its limits allow the same digest for the text and for the mask, and a salt as long as that digest (RFC 8446, section 4.2.3). Whoever tells `genpkey` `rsa_pss_keygen_md` without `rsa_pss_keygen_mgf1_md` gets SHA-1 for the mask, and so no key for TLS. The original uses such a key in TLS, outside of the standard.
- There are no other curves, such as secp256k1. TLS signs nothing with a key for SM2, and no authority with one counts for it. A certificate and a list of revoked ones are signed without an identifier, unless `-sigopt` names one, and a check of such a signature finds it wrong.
- Of the digests, MD4, MDC2, and Whirlpool are missing, and of the ciphers single DES, RC2, RC4, Blowfish, CAST5, SEED, ARIA, and SM4. RSA, DSA, and EC keys sign with none of SHA-3, SM3 (which is for SM2 alone), BLAKE2, and the short forms of SHA-512.
- `cms` and `smime` encrypt for RSA and EC certificates, and no others. A key for SM2, Ed25519, Ed448, or ML-DSA signs with `cms` alone. All but that for SM2 need `-md` and attributes for it. They hold a message in memory, which can have 2 GiB.
- `ocsp` does not judge the certificate of a server that it asks over TLS. The signature of the answer counts.
- `kdf` has no HMAC-DRBG-KDF, PVKKDF, and PBKDF1, and `mac` none of the codes of BLAKE2.
- `speed` has no `-primes`, `-mb`, and `-config`, and times nothing that is missing here.
- A message about an option whose value can be a secret leaves the value out.
- `-engine`, `-provider`, `-propquery`, and `-rand` are refused by every command.
- `s_client` asks for no OCSP answer (`-status`), goes through no proxy, and has no DTLS, QUIC, logins by SRP, or keys that both sides know. Of the commands that a line can begin with, it has Q alone. It does not show the secrets of the session, which `sess_id` does for a file of `-sess_out`.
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
