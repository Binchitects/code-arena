package sample

// Mount is a place of its own, with names of its own.
type Mount struct{ At string }

// SplitPath gives the mount and what follows it.
func (m Mount) SplitPath(path string) (string, string) {
	if len(path) < len(m.At) || path[:len(m.At)] != m.At {
		return "", path
	}
	return m.At, path[len(m.At):]
}

// MatchRoute says whether a path is below the mount.
func (m Mount) MatchRoute(path string) bool {
	at, _ := m.SplitPath(path)
	return at != ""
}
