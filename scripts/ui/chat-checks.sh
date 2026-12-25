#!/bin/sh
# Four checks of the chat thread by hand's way (pictures, read by a person), each in a fresh window (scripts/ui-test.sh)
# with the fake model (scripts/ui/fake-model.py):
#
#   sh scripts/ui/chat-checks.sh held|show|keys|quiet [FOLDER]
#
#   held   a yolo turn of 300 steps, held before step 51 ("longturn", /tmp/longturn.hold): scrolled up by the wheel,
#          100 steps let pass while it is (held again before 151), then the wheel down 3 notches at a time, a picture
#          each, to the end: whether the view stays put, and how it comes back to the latest; at the held end
#          'N newer steps · Show' pressed twice (at NEWER='X Y', its place in the 1280 x 800 window), the wheel down after
#   show   a long answer still streaming ("wslow 200 120"): scrolled to its top, 'N earlier blocks · Show' pressed
#          twice, a picture a second after, and when it ended
#   keys   one answer, the pointer away from it: from the chat box Tab (TABS times, 11) and shift+Tab, a picture after
#          each press; then a click on the answer's text and Tab: whether the answer's footer (copy, rate, info) is
#          reached and drawn
#   quiet  a first step of no words and one command to approve ("quiet ask"): asked, running, ended
#
# Run from the checkout's root; UI_BIN names the build (inside this checkout; target/release/code-arena by default);
# FOLDER is inside this checkout, target/ui/chat-checks unless given. The coordinates are those of the 1280 x 800 window
# with the one-row toolbar (after 1.5; the chat at the right). Another layout gives its places as "X Y": UI_AT_BOX_MID
# (the box of an empty chat), UI_AT_BOX (once it has a message), UI_AT_ANSWER_END (the answer's last line), NEWER and
# ALLOW; 1.4's and 1.5's are UI_AT_BOX='1090 693' NEWER='960 611' (and 14 Tabs over the toolbar, TABS=14).
# shellcheck disable=SC2086
set -eu
part=${1:-}
out=${2:-target/ui/chat-checks}
case $part in held | show | keys | quiet) ;; *) sed -n '2,22p' "$0"; exit 2 ;; esac
case $out in /* | *..*) echo "the folder is a path inside this checkout: $out" >&2; exit 2 ;; esac
u=scripts/ui-test.sh
export UI_BIN="${UI_BIN:-target/release/code-arena}" UI_MEMORY="${UI_MEMORY:-6g}"
mkdir -p "$out"
box=${UI_AT_BOX:-1090 717}
s() { sleep 0.6; $u shot "$out/$1.png" >/dev/null; }
away() { $u move 200 400; }
send() { $u click ${UI_AT_BOX_MID:-1090 290}; sleep 0.3; $u type "$1"; $u key Return; }
held_at() { i=0; until [ "$($u sh 'cat /tmp/longturn.held 2>/dev/null')" = "$1" ]; do i=$((i + 1)); [ $i -lt 600 ] || return 1; sleep 1; done; }
$u start
case $part in
  held)
    $u sh "echo '{\"arena.syncChats\": false, \"mcp.arenaTools\": false, \"mcp.coreIntelTools\": false, \"codeArena.scenes.show\": \"off\", \"agent.mode\": \"yolo\"}' >/tmp/home/config/settings.json"
    $u restart
    $u sh 'rm -f /tmp/longturn.jsonl /tmp/longturn.held; echo 51 >/tmp/longturn.hold'
    send 'longturn 300'; held_at 51; sleep 2; s held-01-at51-following
    $u wheel 1080 300 up 12; sleep 1; away; s held-02-scrolled-up
    $u sh 'echo 151 >/tmp/longturn.hold'; held_at 151; sleep 2; s held-03-at151-still-scrolled
    i=1
    while [ $i -le 40 ]; do
      $u wheel 1080 300 down 3; s "$(printf 'held-04-down-%02d' $i)"
      [ $i -gt 1 ] && cmp -s "$out/$(printf 'held-04-down-%02d' $i).png" "$out/$(printf 'held-04-down-%02d' $((i - 1))).png" && break
      i=$((i + 1))
    done
    # At the held end: 'N newer steps · Show' (and 'Jump to the latest' under it), pressed twice, the wheel down after
    # each to the new held end (some 32 steps, 20 times 3 notches): whether the next steps come under those read, the
    # view put, the pill still there.
    s held-05-at-held-end
    k=1
    while [ $k -le 2 ]; do
      $u click ${NEWER:-960 632}; sleep 1; away; s "held-06-show-$k"
      j=1; while [ $j -le 20 ]; do $u wheel 1080 300 down 3; s "$(printf 'held-07-show-%d-down-%02d' $k $j)"; j=$((j + 1)); done
      k=$((k + 1))
    done
    $u sh 'rm -f /tmp/longturn.hold'
    ;;
  show)
    send 'wslow 200 120'; sleep 25; s show-01-streaming
    k=1; while [ $k -le 12 ]; do $u wheel 1080 300 up 30; sleep 0.3; k=$((k + 1)); done; away; s show-02-top
    $u click 1040 152; k=1; while [ $k -le 6 ]; do sleep 0.4; away; s "show-03-after-show-$k"; k=$((k + 1)); done
    $u click 1040 152; sleep 1; away; s show-04-show-again
    sleep 90; s show-05-ended
    ;;
  keys)
    send 'hello there'; sleep 4; away; s keys-00-answer
    $u click $box; sleep 0.3; away; s keys-01-box
    # The toolbar's stops (Attach, Tools, Providers, mode, model, ring, Send), then out of the chat as far as 1.5's 14 went past its
    # eight.
    i=1; while [ $i -le "${TABS:-11}" ]; do $u key Tab; s "$(printf 'keys-tab-%02d' $i)"; i=$((i + 1)); done
    $u key Escape; $u click $box; sleep 0.3; away
    $u key shift+Tab; $u type Z; s keys-stab-then-Z
    $u key ctrl+a; s keys-stab-Z-selected; $u key Delete
    # The answer's last line, plain words (not the notes.txt link above it).
    $u click ${UI_AT_ANSWER_END:-1000 382}; sleep 0.3; away; s keys-thread-click
    i=1; while [ $i -le 8 ]; do $u key Tab; s "$(printf 'keys-thread-tab-%02d' $i)"; i=$((i + 1)); done
    # The whole cycle from the chat box: does Tab ever come round into the thread (to the footer under the answer)?
    $u key Escape; $u click $box; sleep 0.3; away
    i=1; while [ $i -le "${CYCLE:-100}" ]; do $u key Tab; sleep 0.3; $u shot "$out/$(printf 'keys-cycle-%03d' $i).png" >/dev/null; i=$((i + 1)); done
    ;;
  quiet)
    send 'quiet ask'; sleep 3; away; s quiet-01-asked
    echo "press Allow (its place differs between builds; see quiet-01-asked.png):" >&2
    echo "  scripts/ui-test.sh click X Y; then shots by hand; or rerun with ALLOW='X Y'" >&2
    if [ -n "${ALLOW:-}" ]; then
      $u click $ALLOW; sleep 1.5; away; s quiet-02-running; sleep 8; s quiet-03-ended
    fi
    ;;
esac
$u log | grep -i panicked || echo no-panic
$u stop
