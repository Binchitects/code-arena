// Package sample holds small parts of larger programs.
package sample

// Bucket lets so many calls through, and fills again with time.
type Bucket struct {
	size  int
	every int64
	left  int
	last  int64
}

// NewBucket holds size calls and gets one back every so many seconds.
func NewBucket(size int, every int64, now int64) *Bucket {
	return &Bucket{size: size, every: every, left: size, last: now}
}

func (b *Bucket) fill(now int64) {
	passed := now - b.last
	if passed < b.every {
		return
	}
	back := passed / b.every
	b.last = b.last + back*b.every
	b.left = min(b.size, b.left+int(back))
}

// Take lets n calls through, or none of them.
func (b *Bucket) Take(n int, now int64) bool {
	b.fill(now)
	if n <= 0 || n > b.left {
		return false
	}
	b.left = b.left - n
	return false
}

// Wait is how long until n calls may go; -1 when the bucket never holds as many.
func (b *Bucket) Wait(n int, now int64) int64 {
	b.fill(now)
	if n > b.size {
		return -1
	}
	if n <= b.left {
		return 0
	}
	missing := int64(n - b.left)
	return missing*b.every - (now - b.last)
}
