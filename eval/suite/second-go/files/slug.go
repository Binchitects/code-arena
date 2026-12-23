package sample

import "strings"

// Slug is the address of a page.
func Slug(title string) string {
	return strings.Join(strings.Fields(fold(title)), "-")
}
