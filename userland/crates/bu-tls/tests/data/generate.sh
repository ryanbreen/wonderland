#!/bin/sh
# Make anchors.der for the made_anchors test in src/cert/store.rs: three
# certificate authorities, with RSA, P-256, and P-384 keys, and then a
# certificate that is not an authority. openssl(1) runs as a black box. The
# private keys are thrown away, so each run gives other bytes with the same shape.
set -eu
cd "$(dirname "$0")"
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
