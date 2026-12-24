package sample

import "testing"

func TestRoutes(t *testing.T) {
	all := Table{{"/", "home"}, {"/users/:id", "user"}, {"/users/:id/posts", "posts"}}
	for path, want := range map[string]string{"/": "home", "/users/7": "user", "/users/7/posts": "posts", "/x": ""} {
		if got := all.Find(path); got != want {
			t.Errorf("%s: %q, want %q", path, got, want)
		}
	}
	if all.Depth() != 3 {
		t.Error("depth")
	}
}

func TestParts(t *testing.T) {
	if got := SplitPath("//a/b/"); len(got) != 2 || got[0] != "a" || got[1] != "b" {
		t.Errorf("%v", got)
	}
	if MatchRoute("/a/b", "/a") || !MatchRoute("/a/:b", "/a/c") {
		t.Error("match")
	}
}
