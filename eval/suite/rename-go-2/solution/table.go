package sample

// Table is asked in order.
type Table []Route

// Find names the first route whose pattern fits, by Fits.
func (t Table) Find(path string) string {
	for _, r := range t {
		if Fits(r.Pattern, path) {
			return r.Name
		}
	}
	return ""
}

// Depth is how many parts the longest pattern has.
func (t Table) Depth() int {
	most := 0
	for _, r := range t {
		most = max(most, len(SplitPath(r.Pattern)))
	}
	return most
}
