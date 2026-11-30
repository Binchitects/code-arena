#!/bin/sh
# The coding journey on a real project, a picture at each step: heck (a crate with no dependencies, copied from the
# cargo registry's sources, so it builds and tests offline) opened, its tests run, a change asked of the agent (the
# fake model's "kebab test": one more test), allowed, its diff in the compare editor, the tests again, a change that
# breaks the build ("misspell"), the build task, its errors in Problems, a problem opened, the Output panel, then a
# command of some seconds asked for and the workbench switched to Workflow mode while it runs, and back.
#
#   UI_PROJECT=heck scripts/ui-test.sh start && sh scripts/ui/journey.sh NAME
#
# The pictures go to target/ui/NAME/NN-step.png, and each step's check of the project (what git and cargo left in
# it) is said as it passes. Run it from the checkout's root, on a fresh start: the clicks are where the fake model's
# answers put the buttons. It stops at the first check that does not pass, and when the window panicked.
set -eu
p=$1
u=scripts/ui-test.sh
d=target/ui/$p
mkdir -p "$d"
n=0
s() { n=$((n + 1)); sleep 0.7; $u shot "$d/$(printf %02d $n)-$1.png" >/dev/null; }
# A condition in the project, waited for (60 s at most): the step's check.
until_() {
  i=0
  until $u sh "cd /tmp/work && $2" >/dev/null 2>&1; do
    i=$((i + 1))
    if [ $i -gt 120 ]; then
      echo "not passed: $1" >&2
      exit 1
    fi
    sleep 0.5
  done
  echo "passed: $1"
}
palette() { $u key ctrl+shift+p; $u type "$1"; $u key Return; }
alive() { $u sh 'kill -0 $(cat /tmp/app.pid)' || { echo "the window is gone:" >&2; $u log | grep -A3 panicked >&2; exit 1; }; }

until_ "the project is heck, committed" 'git log --oneline | grep -q start && test -f src/kebab.rs'
s open
# The tests as they are: the test task (a terminal of its own) builds and runs them.
$u click 600 300
palette 'Run Test Task'
until_ "the test task built the tests" 'find target -type f -perm -u+x -name "heck-*" | grep -q .'
sleep 3
s tests-before
# The change, asked of the agent: Ask mode holds the edit until it is allowed.
$u click 1090 300
$u type 'Add a kebab test for PascalCase'
$u key Return
sleep 3
s change-asked
$u click 960 595
until_ "the edit is in the file" 'git diff | grep -q "^+.*test14"'
sleep 1
s change-made
# Its diff, from the turn's list of the files changed: the compare opens at the change.
$u click 993 419
sleep 1.5
s compare
# The tests again, with the new one: built again after the edit.
$u click 600 300
palette 'Run Test Task'
until_ "the test task built the tests again" 'find target -type f -perm -u+x -name "heck-*" -newer src/kebab.rs | grep -q .'
sleep 3
s tests-after
# A change that breaks the build, then the build task: its errors go to Problems.
$u click 1050 720
$u type 'Now misspell the call'
$u key Return
sleep 3
s broken-asked
$u click 960 612
until_ "the broken edit is in the file" 'git diff | grep -q to_strin'
sleep 1
# The compare has two changes now: Next Change goes to the second, Previous Change back to the first.
$u click 600 300
$u key alt+F5
sleep 0.7
s compare-next-change
$u key shift+alt+F5
sleep 0.7
s compare-previous-change
$u key ctrl+shift+b
sleep 8
s build-failed
$u key ctrl+shift+m
sleep 1
s problems
$u click 200 208
sleep 1.5
s problem-opened
$u click 528 560
sleep 1
s output
alive
# The build's failure is said in a toast that stays (as VS Code's errors do), over the chat's box: cleared.
palette 'Clear All Notifications'
# A command of some seconds, and the mode switched while it runs, and back: the run goes on and ends.
$u click 1050 720
$u type 'build it'
$u key Return
sleep 3
s run-asked
$u click 960 635
sleep 2
$u click 90 789
sleep 1
s workflow-mid-run
alive
$u click 90 789
sleep 1
s coding-again
alive
sleep 8
s run-ended
alive
if $u log | grep -q panicked; then
  echo "the window panicked:" >&2
  $u log | grep -A3 panicked >&2
  exit 1
fi
echo "$n pictures in $d"
