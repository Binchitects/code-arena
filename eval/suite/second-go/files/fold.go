// Package sample holds small parts of larger programs.
package sample

import "strings"

// fold makes a text comparable: lower case, no space around it.
func fold(text string) string {
	return strings.ToLower(strings.TrimSpace(text))
}
