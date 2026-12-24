package sample

import (
	"slices"
	"testing"
)

func TestSearchPassesOverAccents(t *testing.T) {
	pages := []string{"Café Noir", "Tea", "Decaf"}
	for word, want := range map[string][]string{
		"cafe": {"Café Noir"}, "CAFÉ": {"Café Noir"}, "caf": {"Café Noir", "Decaf"}, "milk": nil,
	} {
		if got := Search(pages, word); !slices.Equal(got, want) {
			t.Errorf("%s: %v, want %v", word, got, want)
		}
	}
}

func TestSlugKeepsAccents(t *testing.T) {
	if got := Slug(" Café  Noir "); got != "café-noir" {
		t.Errorf("%q", got)
	}
}
