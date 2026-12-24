package sample

import "strings"

// Search gives the titles that have a word in them.
func Search(titles []string, word string) []string {
	var out []string
	for _, t := range titles {
		if strings.Contains(fold(t), fold(word)) {
			out = append(out, t)
		}
	}
	return out
}
