#!/bin/sh
# A stand-in for the code-arena binary, for the adapter's dry run (see dry_run.py). It makes no request of any kind: it
# prints the lines `-p ... --output stream-json` prints, writes the file the task asks for, and writes an export of the
# "session" for `export --trajectory`. It is not an agent and its output says nothing about Code Arena.
case "$1" in
export)
  out=; spill=
  while [ $# -gt 0 ]; do
    case "$1" in --out) out=$2; shift;; --spill) spill=$2; shift;; esac
    shift
  done
  [ -n "$spill" ] && mkdir -p "$spill" && printf 'the whole output of the call\nline two\n' > "$spill/fake-r1.txt"
  {
    printf '%s\n' '{"type":"session","schema":1,"session":"fake","model":"fake-model","mode":"yolo","created":0,"turns":1,"messages":4}'
    printf '%s\n' '{"type":"step","seq":1,"turn":1,"role":"user","content":"make hello.txt"}'
    printf '%s\n' '{"type":"step","seq":2,"turn":1,"role":"assistant","content":"","tool_calls":[{"id":"c1","name":"write_file","arguments":"{\"path\":\"hello.txt\"}"}],"usage":{"prompt":12,"completion":3}}'
    printf '%s\n' '{"type":"step","seq":3,"turn":1,"role":"tool","tool_call_id":"c1","content":"(cut view)","output_full":{"id":"r1","kept":true,"bytes":36,"file":"fake-r1.txt"}}'
    printf '%s\n' '{"type":"step","seq":4,"turn":1,"role":"assistant","content":"done","usage":{"prompt":20,"completion":2}}'
  } > "${out:-/dev/stdout}"
  ;;
*)
  echo hello > hello.txt
  echo '{"type":"start","session":"fake","model":"fake-model"}'
  echo '{"type":"result","result":"done","is_error":false,"exit_reason":"completed","steps":2,"tool_calls":1,"usage":{"input_tokens":32,"cached_tokens":0,"output_tokens":5},"duration_ms":1,"benchmark":{"mode":"benchmark"}}'
  ;;
esac
