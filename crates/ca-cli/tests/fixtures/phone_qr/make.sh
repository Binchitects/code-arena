#!/bin/sh
# Makes the example codes beside this file with another program, qrencode (4.1.1 made those kept here): the text in the
# first line, then a line for each row of squares, `#` for a dark one. The tests of crates/ca-cli/src/phone/qr.rs hold
# our own squares against them, and a reader can be held against them too. Run by hand, never by a test.
set -eu
cd "$(dirname "$0")"
make() {
  {
    printf '%s\n' "$2"
    # Each square is two signs wide there.
    printf '%s' "$2" | qrencode -8 -l L -m 0 -t ASCII -o - | sed 's/##/#/g; s/  /./g'
  } > "$1.txt"
}
long() { head -c "$1" /dev/zero | tr '\0' 'x'; }
make one_letter a
make version_2 'CODEARENA1:this is short'
make home "$(sed -n 's/.*"text": "\([^"]*\)".*/\1/p' ../phone/phone_code.jsonl | head -1)"
make addresses_alone "$(sed -n 's/.*"text": "\([^"]*\)".*/\1/p' ../phone/phone_code.jsonl | tail -1)"
make letters_of_all_kinds 'Grüße, سلام, 你好 — 1234567890'
make version_9_full "$(long 230)"
make version_10 "$(long 231)"
make version_14 "$(long 440)"
make version_20_full "$(long 858)"
