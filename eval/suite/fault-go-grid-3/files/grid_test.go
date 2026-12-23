package sample

import "testing"

func grid(t *testing.T, rows ...string) *Grid {
	t.Helper()
	g, ok := ParseGrid(rows)
	if !ok {
		t.Fatal("not a grid")
	}
	return g
}

func TestParseGrid(t *testing.T) {
	if _, ok := ParseGrid(nil); ok {
		t.Error("no rows are no grid")
	}
	if _, ok := ParseGrid([]string{"..", "."}); ok {
		t.Error("a short row")
	}
	g := grid(t, ".#.", "...")
	if g.Wide != 3 || g.High != 2 || !g.Open(0, 0) || g.Open(1, 0) || !g.Open(2, 1) {
		t.Error("the squares are not as written")
	}
	for _, p := range [][2]int{{-1, 0}, {0, -1}, {3, 0}, {0, 2}} {
		if g.Open(p[0], p[1]) {
			t.Errorf("%v is not on the map", p)
		}
	}
}

func TestSteps(t *testing.T) {
	g := grid(t,
		"..#.",
		".##.",
		"....",
		"###.",
		"....")
	for _, c := range []struct{ fromX, fromY, toX, toY, want int }{
		{0, 0, 0, 0, 0}, {0, 0, 1, 0, 1}, {0, 0, 3, 0, 7}, {3, 0, 0, 0, 7}, {0, 0, 0, 4, 10}, {0, 4, 3, 0, 7},
		{0, 0, 2, 0, -1}, {2, 0, 0, 0, -1}, {0, 0, 9, 9, -1},
	} {
		if got := g.Steps(c.fromX, c.fromY, c.toX, c.toY); got != c.want {
			t.Errorf("from %d,%d to %d,%d: %d steps, want %d", c.fromX, c.fromY, c.toX, c.toY, got, c.want)
		}
	}
	if got := grid(t, ".#.").Steps(0, 0, 2, 0); got != -1 {
		t.Errorf("behind a wall: %d", got)
	}
}
