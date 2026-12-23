// Package sample holds small parts of larger programs.
package sample

// Grid is a map of open (true) and closed squares.
type Grid struct {
	Wide, High int
	open       []bool
}

// ParseGrid reads rows of '.' (open) and '#' (closed), all as long as the first.
func ParseGrid(rows []string) (*Grid, bool) {
	if len(rows) == 0 {
		return nil, false
	}
	g := &Grid{Wide: len(rows[0]), High: len(rows)}
	for _, row := range rows {
		if len(row) != g.Wide {
			return nil, false
		}
		for _, c := range row {
			g.open = append(g.open, c == '.')
		}
	}
	return g, true
}

// Open says whether a square is on the map and open.
func (g *Grid) Open(x, y int) bool {
	if x < 0 || y < 0 || x >= g.Wide || y >= g.High {
		return false
	}
	return g.open[y*g.Wide+x]
}

// Steps is the fewest steps from one square to another, up, down, left and right; -1 when there is no way.
func (g *Grid) Steps(fromX, fromY, toX, toY int) int {
	if !g.Open(fromX, fromY) || !g.Open(toX, toY) {
		return -1
	}
	type square struct{ x, y int }
	steps := map[square]int{{fromX, fromY}: 1}
	next := []square{{fromX, fromY}}
	for len(next) > 0 {
		at := next[0]
		next = next[1:]
		if at.x == toX && at.y == toY {
			return steps[at]
		}
		for _, to := range []square{{at.x + 1, at.y}, {at.x - 1, at.y}, {at.x, at.y + 1}, {at.x, at.y - 1}} {
			if _, seen := steps[to]; !seen && g.Open(to.x, to.y) {
				steps[to] = steps[at] + 1
				next = append(next, to)
			}
		}
	}
	return -1
}
