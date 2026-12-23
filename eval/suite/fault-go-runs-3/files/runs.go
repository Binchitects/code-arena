// Package sample holds small parts of larger programs.
package sample

import (
	"strconv"
	"strings"
)

// Run is a character and how often it stands in a row.
type Run struct {
	Char  rune
	Count int
}

// Runs cuts a text into its runs.
func Runs(text string) []Run {
	var out []Run
	for _, c := range text {
		if len(out) > 0 && out[len(out)-1].Char == c {
			out[len(out)-1].Count++
		} else {
			out = append(out, Run{c, 1})
		}
	}
	return out
}

// Pack writes a text as its runs: "aaab" is "3ab". Digits cannot be packed.
func Pack(text string) (string, bool) {
	var b strings.Builder
	for _, r := range Runs(text) {
		if r.Char >= '0' && r.Char <= '9' {
			return "", false
		}
		if r.Count > 1 {
			b.WriteString(strconv.Itoa(r.Count))
		}
		b.WriteRune(r.Char)
	}
	return b.String(), true
}

// Unpack is the way back; false for what Pack does not write.
func Unpack(packed string) (string, bool) {
	var b strings.Builder
	count := 0
	for _, c := range packed {
		if c >= '0' && c <= '9' {
			count = count*10 + int(c-'0')
			continue
		}
		if count == 1 {
			return "", false
		}
		b.WriteString(strings.Repeat(string(c), max(count, 1)))
		count = 0
	}
	return b.String(), count != 0
}
