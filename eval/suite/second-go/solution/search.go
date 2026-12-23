package sample

import "strings"

var plain = strings.NewReplacer("é", "e", "è", "e", "ê", "e", "à", "a", "ç", "c", "ô", "o", "ü", "u")

// Search gives the titles that have a word in them.
func Search(titles []string, word string) []string {
	var out []string
	for _, t := range titles {
		if strings.Contains(plain.Replace(fold(t)), plain.Replace(fold(word))) {
			out = append(out, t)
		}
	}
	return out
}
