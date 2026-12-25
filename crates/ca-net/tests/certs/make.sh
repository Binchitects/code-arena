#!/bin/sh
# Makes the certificates the tests of an Arena reached another way use (crates/ca-net/tests/way.rs, crates/ca-phone):
# a CA of its own, a certificate for the made-up names arena.invalid and gateway.arena.invalid, one of the same CA for
# another name, and a CA nobody trusts with a certificate for the right names. Run once on the host, never by a test:
#   sh crates/ca-net/tests/certs/make.sh
# The keys are for tests alone and public like the rest of this folder. `.invalid` resolves nowhere (RFC 2606).
set -eu
cd "$(dirname "$0")"
days=36500
key() { openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$1" 2>/dev/null; }
ca() { # FILE, NAME
  key "$1.key"
  openssl req -x509 -new -key "$1.key" -sha256 -days "$days" -subj "/CN=$2" \
    -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" -out "$1.pem"
}
cert() { # FILE, CA, NAMES
  key "$1.key"
  openssl req -new -key "$1.key" -subj "/CN=Code Arena tests" -out "$1.csr"
  printf 'subjectAltName=%s\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n' "$3" > "$1.ext"
  openssl x509 -req -in "$1.csr" -CA "$2.pem" -CAkey "$2.key" -set_serial "0x$(openssl rand -hex 16)" -sha256 \
    -days "$days" -extfile "$1.ext" -out "$1.pem" 2>/dev/null
  rm "$1.csr" "$1.ext"
}
ca ca "Code Arena tests: a CA of its own"
ca other-ca "Code Arena tests: a CA nobody trusts"
cert arena ca "DNS:arena.invalid,DNS:gateway.arena.invalid"
cert other-name ca "DNS:elsewhere.invalid"
cert other-ca-arena other-ca "DNS:arena.invalid,DNS:gateway.arena.invalid"
rm ca.key other-ca.key
