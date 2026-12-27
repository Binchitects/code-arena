#!/bin/sh
# Makes the certificates the tests of an Arena reached another way use (crates/ca-net/tests/way.rs, crates/ca-phone):
# a CA of its own, a certificate for the made-up names arena.invalid and gateway.arena.invalid, one of the same CA for
# another name, and a CA nobody trusts with a certificate for the right names; then self-signed ones, as a person makes
# them for an Arena at home. Run once on the host, never by a test; what is there already is left as it is:
#   sh crates/ca-net/tests/certs/make.sh
# The keys are for tests alone and public like the rest of this folder. `.invalid` resolves nowhere (RFC 2606).
set -eu
cd "$(dirname "$0")"
days=36500
key() { openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$1" 2>/dev/null; }
there() { [ -f "$1.pem" ]; }
ca() { # FILE, NAME
  there "$1" && return
  key "$1.key"
  openssl req -x509 -new -key "$1.key" -sha256 -days "$days" -subj "/CN=$2" \
    -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" -out "$1.pem"
}
cert() { # FILE, CA, NAMES
  there "$1" && return
  key "$1.key"
  openssl req -new -key "$1.key" -subj "/CN=Code Arena tests" -out "$1.csr"
  printf 'subjectAltName=%s\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n' "$3" > "$1.ext"
  openssl x509 -req -in "$1.csr" -CA "$2.pem" -CAkey "$2.key" -set_serial "0x$(openssl rand -hex 16)" -sha256 \
    -days "$days" -extfile "$1.ext" -out "$1.pem" 2>/dev/null
  rm "$1.csr" "$1.ext"
}
own() { # FILE, CA:TRUE or CA:FALSE, NAMES, NOT BEFORE, NOT AFTER
  there "$1" && return
  key "$1.key"
  openssl req -x509 -new -key "$1.key" -sha256 -not_before "$4" -not_after "$5" -subj "/CN=arena.invalid" \
    -addext "basicConstraints=critical,$2" -addext "subjectAltName=$3" -out "$1.pem"
}
ca ca "Code Arena tests: a CA of its own"
ca other-ca "Code Arena tests: a CA nobody trusts"
cert arena ca "DNS:arena.invalid,DNS:gateway.arena.invalid"
cert other-name ca "DNS:elsewhere.invalid"
cert other-ca-arena other-ca "DNS:arena.invalid,DNS:gateway.arena.invalid"
rm -f ca.key other-ca.key
both=DNS:arena.invalid,DNS:gateway.arena.invalid
long="20260101000000Z 21250101000000Z"
# shellcheck disable=SC2086
{
  own own CA:FALSE "$both" $long
  # As openssl makes one when nobody says what it is for: marked as a CA too.
  own own-default CA:TRUE "$both" $long
  own own-other CA:FALSE "$both" $long
  own own-one-name CA:FALSE DNS:arena.invalid $long
  own own-expired CA:FALSE "$both" 20200101000000Z 20210101000000Z
  own own-early CA:FALSE "$both" 21200101000000Z 21250101000000Z
}
# As openssl makes one when nobody says anything: marked as a CA, and with no name of a server in it, so that no
# program takes it as a server's own.
if ! there own-bare; then
  key own-bare.key
  # shellcheck disable=SC2086
  set -- $long
  openssl req -x509 -new -key own-bare.key -sha256 -not_before "$1" -not_after "$2" -subj "/CN=arena.invalid" \
    -out own-bare.pem
fi
# A CA that carries a server's name too, as some company's does, and a certificate of its making.
if ! there named-ca-arena; then
  key named-ca.key
  openssl req -x509 -new -key named-ca.key -sha256 -days "$days" -subj "/CN=Code Arena tests: a CA with a name" \
    -addext "basicConstraints=critical,CA:TRUE" -addext "subjectAltName=DNS:ca.invalid" -out named-ca.pem
  cert named-ca-arena named-ca "$both"
  rm named-ca.key
fi
# A CA under a CA, for the reading of a whole chain alone.
if ! there deep-middle; then
  ca deep-ca "Code Arena tests: the CA on top"
  key deep-middle.key
  openssl req -new -key deep-middle.key -subj "/CN=Code Arena tests: the CA in the middle" -out deep-middle.csr
  printf 'basicConstraints=critical,CA:TRUE\n' >deep-middle.ext
  openssl x509 -req -in deep-middle.csr -CA deep-ca.pem -CAkey deep-ca.key -set_serial 2 -sha256 -days "$days" \
    -extfile deep-middle.ext -out deep-middle.pem 2>/dev/null
  rm deep-middle.csr deep-middle.ext deep-middle.key deep-ca.key
fi
# What a server's own certificate may be made out to in other ways: a number alone, every name under one, and a name
# that stands only where nobody reads it any more.
# shellcheck disable=SC2086
{
  own own-ip CA:FALSE IP:127.0.0.1 $long
  own own-wild CA:FALSE "DNS:*.arena.invalid" $long
}
if ! there own-common; then
  key own-common.key
  # shellcheck disable=SC2086
  set -- $long
  openssl req -x509 -new -key own-common.key -sha256 -not_before "$1" -not_after "$2" -subj "/CN=arena.invalid" \
    -addext "basicConstraints=critical,CA:FALSE" -out own-common.pem
fi
rm -f own-ip.key own-wild.key own-common.key
# A certificate made with the key of Arena's own, which is no CA: whoever took that key off the server would make it.
if ! there by-arena; then
  key by-arena.key
  openssl req -new -key by-arena.key -subj "/CN=Code Arena tests: made with a server's key" -out by-arena.csr
  printf 'subjectAltName=%s\nbasicConstraints=critical,CA:FALSE\n' "$both" >by-arena.ext
  openssl x509 -req -in by-arena.csr -CA arena.pem -CAkey arena.key -set_serial 3 -sha256 -days "$days" \
    -extfile by-arena.ext -out by-arena.pem 2>/dev/null
  rm by-arena.csr by-arena.ext
fi
# A CA whose time is over, and a certificate of its making that is good by its own dates.
if ! there old-ca-arena; then
  key old-ca.key
  openssl req -x509 -new -key old-ca.key -sha256 -not_before 20200101000000Z -not_after 20210101000000Z \
    -subj "/CN=Code Arena tests: a CA whose time is over" -addext "basicConstraints=critical,CA:TRUE" \
    -addext "keyUsage=critical,keyCertSign,cRLSign" -out old-ca.pem
  cert old-ca-arena old-ca "$both"
  rm old-ca.key
fi
