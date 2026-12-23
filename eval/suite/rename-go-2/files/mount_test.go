package sample

import "testing"

func TestAMountKeepsItsOwnNames(t *testing.T) {
	m := Mount{"/api"}
	if at, rest := m.SplitPath("/api/x"); at != "/api" || rest != "/x" {
		t.Errorf("%q %q", at, rest)
	}
	if !m.MatchRoute("/api") || m.MatchRoute("/web") {
		t.Error("match")
	}
}
