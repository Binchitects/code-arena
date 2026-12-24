package sample

import "testing"

func TestTakeAllOrNone(t *testing.T) {
	b := NewBucket(3, 10, 0)
	if b.Take(4, 0) || b.Take(0, 0) || b.Take(-1, 0) {
		t.Fatal("let through what it should not")
	}
	if !b.Take(2, 0) || b.Take(2, 0) || !b.Take(1, 0) || b.Take(1, 0) {
		t.Fatal("three calls, in two parts, and no more")
	}
}

func TestItFillsAgain(t *testing.T) {
	b := NewBucket(3, 10, 0)
	b.Take(3, 0)
	if b.Take(1, 9) {
		t.Fatal("too early")
	}
	if !b.Take(1, 10) || b.Take(1, 15) || !b.Take(1, 20) {
		t.Fatal("one every ten seconds")
	}
	if !b.Take(3, 1000) || b.Take(1, 1000) {
		t.Fatal("never more than its size")
	}
}

func TestWait(t *testing.T) {
	b := NewBucket(3, 10, 100)
	if got := b.Wait(3, 100); got != 0 {
		t.Fatalf("full: %d", got)
	}
	b.Take(3, 100)
	for _, c := range []struct {
		n         int
		now, want int64
	}{{1, 100, 10}, {1, 104, 6}, {3, 100, 30}, {4, 100, -1}, {2, 113, 7}} {
		b := *b
		if got := b.Wait(c.n, c.now); got != c.want {
			t.Errorf("Wait(%d, %d) = %d, want %d", c.n, c.now, got, c.want)
		}
	}
}
