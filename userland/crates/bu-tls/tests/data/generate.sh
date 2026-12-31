#!/bin/sh
# Make anchors.der for the made_anchors test in src/cert/store.rs: three
# certificate authorities, with RSA, P-256, and P-384 keys, and then a
# certificate that is not an authority. openssl(1) runs as a black box. The
# private keys are thrown away, so each run gives other bytes with the same shape.
set -eu
cd "$(dirname "$0")"
here=$PWD
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
make() {
    name=$1 ca=$2
    shift 2
    openssl req -x509 -nodes -sha256 -days 36500 -subj "/O=Wonderland test/CN=$name" \
        -addext "basicConstraints=critical,CA:$ca" -newkey "$@" \
        -keyout /dev/null -outform DER -out "$work/$name.der" 2>"$work/log" ||
        { cat "$work/log" >&2; exit 1; }
    cat "$work/$name.der" >>"$work/all"
}
make rsa TRUE rsa:2048
make p256 TRUE ec -pkeyopt ec_paramgen_curve:P-256
make p384 TRUE ec -pkeyopt ec_paramgen_curve:P-384
make site FALSE ec -pkeyopt ec_paramgen_curve:P-256
mv "$work/all" anchors.der

# Make revoked.pem for the lists_that_revoke test in src/cert/tests.rs: a chain of
# a server, an authority, and its own authority, and then lists of what the two
# revoked. In turn these are empty ones of the root and of the authority below it,
# one with the server, one with the authority, one from the past, and one that is
# only about authorities.
cd "$work"
sign() { # name, issuer, and extensions
    openssl req -new -nodes -newkey ec -pkeyopt ec_paramgen_curve:P-256 -subj "/CN=$1" \
        -keyout "$1.key" -out "$1.csr" 2>>log
    printf '%b' "$3" >"$1.ext"
    if [ "$2" = "$1" ]; then own="-signkey $1.key"; else own="-CA $2.pem -CAkey $2.key"; fi
    # shellcheck disable=SC2086
    openssl x509 -req -sha256 -days 36500 -in "$1.csr" $own -set_serial "$4" \
        -extfile "$1.ext" -out "$1.pem" 2>>log
}
sign root root 'basicConstraints=critical,CA:TRUE\n' 1
sign middle root 'basicConstraints=critical,CA:TRUE\n' 2
sign server middle 'subjectAltName=DNS:localhost\n' 3
list() { # issuer, revoked serial or nothing, last day, and extensions
    : >index
    [ -z "$2" ] || printf 'R\t491231235959Z\t260101000000Z,keyCompromise\t%s\tunknown\t/CN=x\n' "$2" >index
    printf '[ca]\ndefault_ca=d\n[d]\ndatabase=index\ndefault_md=sha256\ncrl_extensions=e\n[e]\n%b' "$4" >config
    openssl ca -config config -cert "$1.pem" -keyfile "$1.key" -gencrl \
        -crl_lastupdate 20200101000000Z -crl_nextupdate "$3" 2>>log
}
late=21200101000000Z
{
    cat server.pem middle.pem root.pem
    list root '' $late ''
    list middle '' $late ''
    list middle 03 $late ''
    list root 02 $late ''
    list middle '' 20210101000000Z ''
    list middle '' $late 'issuingDistributionPoint=critical,@f\n[f]\nonlyCA=TRUE\n'
} >revoked.pem
mv revoked.pem "$here"

# Make keys.pem for the keys_of_every_kind test in src/cert/tests.rs: certificates that
# sign themselves, each before its key. The two before the last one are RSA keys for PSS
# alone, one with any hash, and one with SHA-384 only.
own() {
    openssl req -x509 -nodes -days 36500 -subj /CN=own -keyout own.key -out own.pem "$@" 2>>log
    cat own.pem own.key
}
{
    own -newkey ed25519
    own -newkey ed448
    own -newkey ec -pkeyopt ec_paramgen_curve:P-521 -sha512
    own -newkey ec -pkeyopt ec_paramgen_curve:brainpoolP256r1 -sha256
    own -newkey rsa:2060 -sha224
    own -newkey rsa-pss -pkeyopt rsa_keygen_bits:2048 -sha256
    own -newkey rsa-pss -pkeyopt rsa_keygen_bits:2048 -pkeyopt rsa_pss_keygen_md:sha384 \
        -pkeyopt rsa_pss_keygen_mgf1_md:sha384 -pkeyopt rsa_pss_keygen_saltlen:48 -sha384
    own -newkey ML-DSA-44 -provparam ml-dsa.output_formats=seed-only
} >keys.pem
mv keys.pem "$here"

# Make site.pem for src/fixture.rs: a certificate for the loopback host with an RSA
# key, which signs itself.
own -newkey rsa:2048 -sha256 -subj /CN=T \
    -addext 'subjectAltName=DNS:localhost,IP:127.0.0.1' >site.pem
mv site.pem "$here"

# Make chain.pem for src/fixture.rs and for the fixture chain of curl's suite: a
# server, its authority, and the authority of that one, and then an empty list of
# each authority. The key of the server is the number one, as in `key`, and its
# certificate has it only for key agreement.
{
    printf '\060\061\002\001\001\004\040'
    head -c 31 /dev/zero
    printf '\001\240\012\006\010\052\206\110\316\075\003\001\007'
} | openssl ec -inform DER -out one.key 2>>log
sign chain-root chain-root 'basicConstraints=critical,CA:TRUE\n' 1
sign chain-middle chain-root 'basicConstraints=critical,CA:TRUE\n' 2
openssl req -new -key one.key -subj /CN=chain.test -out chain.csr
printf 'subjectAltName=DNS:chain.test\nkeyUsage=critical,keyAgreement\n' >chain.ext
openssl x509 -req -sha256 -days 36500 -in chain.csr -CA chain-middle.pem -CAkey chain-middle.key \
    -set_serial 3 -extfile chain.ext -out chain-server.pem 2>>log
{
    cat chain-server.pem chain-middle.pem chain-root.pem
    list chain-root '' $late ''
    list chain-middle '' $late ''
} >chain.pem
mv chain.pem "$here"

# Make crossed.pem for the crossed_authorities test in src/cert/tests.rs and the
# fixture crossed of curl's suite: another certificate of chain-middle, which a
# second authority signed, that authority, and its list, which is from the past.
sign chain-other chain-other 'basicConstraints=critical,CA:TRUE\n' 1
openssl x509 -req -sha256 -days 36500 -in chain-middle.csr -CA chain-other.pem -CAkey chain-other.key \
    -set_serial 2 -extfile chain-middle.ext -out chain-crossed.pem 2>>log
{
    cat chain-crossed.pem chain-other.pem
    list chain-other '' 20210101000000Z ''
} >crossed.pem
mv crossed.pem "$here"

# Make asked.pem for the questions_to_a_responder test in src/cert/tests.rs and for
# teapot: a certificate that names its responder, its authority, and its key, then
# the question about it, and the answers "good", which names its end, "good" without
# an end, and "revoked".
sign asked-root asked-root 'basicConstraints=critical,CA:TRUE\n' 1
sign asked asked-root 'subjectAltName=DNS:localhost\nauthorityInfoAccess=OCSP;URI:http://127.0.0.1/ask\n' 3
encoded() {
    echo "-----BEGIN OCSP $1-----"
    openssl base64 -in "$2"
    echo "-----END OCSP $1-----"
}
say() { # a line of the index, and options
    printf '%b\t3\tunknown\t/CN=asked\n' "$1" >index
    shift
    openssl ocsp -index index -CA asked-root.pem -rsigner asked-root.pem -rkey asked-root.key \
        -reqin request -respout answer "$@" 2>>log
    encoded RESPONSE answer
}
openssl ocsp -sha1 -no_nonce -issuer asked-root.pem -cert asked.pem -reqout request 2>>log
{
    cat asked.pem asked-root.pem asked.key
    encoded REQUEST request
    say 'V\t491231235959Z\t' -ndays 36500
    say 'V\t491231235959Z\t'
    say 'R\t491231235959Z\t260101000000Z' -ndays 36500
} >asked.pem.new
mv asked.pem.new "$here/asked.pem"

# Make names.pem for the one_name_for_two test in src/cert/tests.rs: a server, the
# authority that signed it, and another authority of the same name, and then a server
# below an authority whose critical policyConstraints asks for a policy.
sign twin twin 'basicConstraints=critical,CA:TRUE\nsubjectKeyIdentifier=none\n' 1
mv twin.pem other.pem
sign twin twin 'basicConstraints=critical,CA:TRUE\nsubjectKeyIdentifier=none\n' 1
sign below twin 'authorityKeyIdentifier=none\nsubjectAltName=DNS:localhost\n' 2
sign asks twin 'basicConstraints=critical,CA:TRUE\npolicyConstraints=critical,requireExplicitPolicy:0\n' 3
sign asked-for asks 'subjectAltName=DNS:localhost\n' 4
cat below.pem twin.pem other.pem asked-for.pem asks.pem >names.pem
mv names.pem "$here"
