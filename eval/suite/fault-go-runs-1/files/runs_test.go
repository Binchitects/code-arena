package sample

import (
	"strings"
	"testing"
)

func TestRuns(t *testing.T) {
	got := Runs("aab")
	if len(got) != 2 || got[0] != (Run{'a', 2}) || got[1] != (Run{'b', 1}) {
		t.Fatalf("%v", got)
	}
	if len(Runs("")) != 0 {
		t.Fatal("no text has no runs")
	}
}

func TestPack(t *testing.T) {
	for text, want := range map[string]string{"": "", "abc": "abc", "aaab": "3ab", "xx": "2x", "éé/:": "2é/:"} {
		if got, ok := Pack(text); !ok || got != want {
			t.Errorf("Pack(%q) = %q, %v", text, got, ok)
		}
	}
	for _, digits := range []string{"a0", "9b"} {
		if _, ok := Pack(digits); ok {
			t.Errorf("%q was packed", digits)
		}
	}
}

func TestUnpack(t *testing.T) {
	for _, text := range []string{"", "abc", "aaab", strings.Repeat("z", 120) + "y", strings.Repeat("q", 19), "//::"} {
		packed, _ := Pack(text)
		if got, ok := Unpack(packed); !ok || got != text {
			t.Errorf("%q came back as %q, %v", text, got, ok)
		}
	}
	for _, wrong := range []string{"3", "1a", "a2"} {
		if _, ok := Unpack(wrong); ok {
			t.Errorf("%q was unpacked", wrong)
		}
	}
}
