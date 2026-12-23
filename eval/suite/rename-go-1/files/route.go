// Package sample holds small parts of larger programs.
package sample

import "strings"

// Route is a pattern and the name of what answers it.
type Route struct {
	Pattern, Name string
}

// SplitPath cuts a path into its parts, with no empty ones.
func SplitPath(path string) []string {
	return strings.FieldsFunc(path, func(c rune) bool { return c == '/' })
}

// MatchRoute says whether a path fits a pattern, where ":x" fits any part.
func MatchRoute(pattern, path string) bool {
	want, have := SplitPath(pattern), SplitPath(path)
	if len(want) != len(have) {
		return false
	}
	for i := range want {
		if want[i] != have[i] && !strings.HasPrefix(want[i], ":") {
			return false
		}
	}
	return true
}
