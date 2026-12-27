// Package meshcheck finds where a triangle mesh passes through itself, with exact arithmetic.
package meshcheck

import (
	"math"
	"slices"
)

// Pair names two triangles of a mesh by index, A < B.
type Pair struct{ A, B int }

// Crossings returns, in order, every pair of triangles in which an edge of one passes through the inside of the
// other: the edge's ends lie strictly on opposite sides of the other triangle's plane, and the edge meets that plane
// strictly inside the triangle.
//
// Triangles that only touch are not reported: a corner lying on the other triangle, an edge meeting its edge, or two
// triangles overlapping in one plane. Neighbours in a closed mesh touch that way by design, sharing corners and
// edges. Every sign is decided exactly for the float32 coordinates, so the test has no tolerance: a crossing 1e-9 deep
// counts the same as one 1 deep.
func Crossings(tris [][3][3]float32) []Pair {
	n := len(tris)
	if n < 2 {
		return nil
	}
	type box struct{ lo, hi [3]float64 }
	boxes := make([]box, n)
	extent := 0.0
	for i, t := range tris {
		b := box{lo: [3]float64{math.Inf(1), math.Inf(1), math.Inf(1)}, hi: [3]float64{math.Inf(-1), math.Inf(-1), math.Inf(-1)}}
		for _, v := range t {
			for k := range 3 {
				b.lo[k] = min(b.lo[k], float64(v[k]))
				b.hi[k] = max(b.hi[k], float64(v[k]))
			}
		}
		boxes[i] = b
		extent += max(b.hi[0]-b.lo[0], b.hi[1]-b.lo[1], b.hi[2]-b.lo[2])
	}

	// Bin the triangles' bounding boxes in a grid of cells about twice a typical triangle's size, and test only
	// triangles that share a cell. A pair whose boxes overlap shares several cells; it is tested in just one, the cell
	// holding the low corner of the boxes' overlap.
	size := 2 * extent / float64(n)
	if !(size > 0) || math.IsInf(size, 0) {
		size = 1
	}
	cellOf := func(p [3]float64) [3]int64 {
		return [3]int64{int64(math.Floor(p[0] / size)), int64(math.Floor(p[1] / size)), int64(math.Floor(p[2] / size))}
	}
	grid := map[[3]int64][]int32{}
	for i, b := range boxes {
		lo, hi := cellOf(b.lo), cellOf(b.hi)
		for x := lo[0]; x <= hi[0]; x++ {
			for y := lo[1]; y <= hi[1]; y++ {
				for z := lo[2]; z <= hi[2]; z++ {
					key := [3]int64{x, y, z}
					grid[key] = append(grid[key], int32(i))
				}
			}
		}
	}

	var out []Pair
	for key, members := range grid {
		for ii, i := range members {
			for _, j := range members[ii+1:] {
				a, b := boxes[i], boxes[j]
				var corner [3]float64
				overlap := true
				for k := range 3 {
					if a.hi[k] < b.lo[k] || b.hi[k] < a.lo[k] {
						overlap = false
						break
					}
					corner[k] = max(a.lo[k], b.lo[k])
				}
				if !overlap || cellOf(corner) != key {
					continue
				}
				if crosses(tris[i], tris[j]) || crosses(tris[j], tris[i]) {
					out = append(out, Pair{A: int(min(i, j)), B: int(max(i, j))})
				}
			}
		}
	}
	slices.SortFunc(out, func(p, q Pair) int {
		if p.A != q.A {
			return p.A - q.A
		}
		return p.B - q.B
	})
	return out
}

// crosses reports whether an edge of s passes through the inside of t: its ends lie strictly on opposite sides of t's
// plane, and the line through them passes strictly inside each of t's three edges.
func crosses(s, t [3][3]float32) bool {
	var side [3]int
	for i, p := range s {
		side[i] = orient(t[0], t[1], t[2], p)
	}
	for i := range 3 {
		p, q := s[i], s[(i+1)%3]
		sp, sq := side[i], side[(i+1)%3]
		if sp == 0 || sq == 0 || sp == sq {
			continue
		}
		if w := orient(p, q, t[0], t[1]); w != 0 && orient(p, q, t[1], t[2]) == w && orient(p, q, t[2], t[0]) == w {
			return true
		}
	}
	return false
}

// orient returns the sign of the determinant of the rows a-d, b-d and c-d: +1 when d lies below the plane through a,
// b and c (seen from the side where a, b, c turn counterclockwise), -1 above it, and 0 exactly in it. It is decided in
// float64 when the result's rounding error, bounded as in Shewchuk's orient3d, cannot change the sign, and exactly
// otherwise.
func orient(a, b, c, d [3]float32) int {
	adx, ady, adz := float64(a[0])-float64(d[0]), float64(a[1])-float64(d[1]), float64(a[2])-float64(d[2])
	bdx, bdy, bdz := float64(b[0])-float64(d[0]), float64(b[1])-float64(d[1]), float64(b[2])-float64(d[2])
	cdx, cdy, cdz := float64(c[0])-float64(d[0]), float64(c[1])-float64(d[1]), float64(c[2])-float64(d[2])

	// The explicit conversions round every product on its own, so the compiler cannot fuse it into a multiply-add,
	// whose different rounding the error bound does not cover.
	bdxcdy, cdxbdy := float64(bdx*cdy), float64(cdx*bdy)
	cdxady, adxcdy := float64(cdx*ady), float64(adx*cdy)
	adxbdy, bdxady := float64(adx*bdy), float64(bdx*ady)
	det := float64(adz*float64(bdxcdy-cdxbdy)) + float64(bdz*float64(cdxady-adxcdy)) + float64(cdz*float64(adxbdy-bdxady))
	permanent := (math.Abs(bdxcdy)+math.Abs(cdxbdy))*math.Abs(adz) +
		(math.Abs(cdxady)+math.Abs(adxcdy))*math.Abs(bdz) +
		(math.Abs(adxbdy)+math.Abs(bdxady))*math.Abs(cdz)
	const eps = 1.0 / (1 << 53)
	bound := (7 + 56*eps) * eps * permanent
	switch {
	case det > bound:
		return 1
	case -det > bound:
		return -1
	}
	return exactOrient(a, b, c, d)
}

// exactOrient is orient computed exactly. The determinant of a-d, b-d, c-d equals the 4x4 determinant of the rows
// (a, 1), (b, 1), (c, 1), (d, 1), a signed sum of 24 products of three coordinates. A product of two float32 values
// is exact in float64, and multiplying it by the third splits exactly into a rounded product and its error, which
// a fused multiply-add computes. The 48 parts are summed without rounding as a Shewchuk expansion: a list of
// float64 values, none overlapping another's bits, ordered by magnitude, whose largest decides the sign.
// A point with an infinite or NaN coordinate lies on no side: it reports 0.
func exactOrient(a, b, c, d [3]float32) int {
	for _, p := range [...][3]float32{a, b, c, d} {
		for _, x := range p {
			if math.IsInf(float64(x), 0) || math.IsNaN(float64(x)) {
				return 0
			}
		}
	}
	var e expansion
	triple := func(x, y, z float32, sign float64) {
		xy := float64(x) * float64(y)
		hi := float64(xy * float64(z))
		lo := math.FMA(xy, float64(z), -hi)
		e.add(sign * hi)
		e.add(sign * lo)
	}
	// det3 adds sign times the 3x3 determinant of the rows p, q, r.
	det3 := func(p, q, r [3]float32, sign float64) {
		triple(p[0], q[1], r[2], sign)
		triple(p[0], q[2], r[1], -sign)
		triple(p[1], q[2], r[0], sign)
		triple(p[1], q[0], r[2], -sign)
		triple(p[2], q[0], r[1], sign)
		triple(p[2], q[1], r[0], -sign)
	}
	// Expanding the 4x4 determinant along its column of ones.
	det3(b, c, d, -1)
	det3(a, c, d, 1)
	det3(a, b, d, -1)
	det3(a, b, c, 1)
	return e.sign()
}

// expansion is an exact sum of float64 values: nonzero parts in increasing magnitude, none overlapping another's
// bits (Shewchuk, "Adaptive Precision Floating-Point Arithmetic and Fast Robust Geometric Predicates", 1997).
type expansion struct {
	parts [48]float64
	n     int
}

// add adds x exactly (Shewchuk's GROW-EXPANSION, dropping zero parts).
func (e *expansion) add(x float64) {
	q, m := x, 0
	for _, p := range e.parts[:e.n] {
		sum, err := twoSum(q, p)
		if err != 0 {
			e.parts[m] = err
			m++
		}
		q = sum
	}
	if q != 0 {
		e.parts[m] = q
		m++
	}
	e.n = m
}

// sign is the sign of the sum: the sign of its largest part.
func (e *expansion) sign() int {
	switch {
	case e.n == 0:
		return 0
	case e.parts[e.n-1] > 0:
		return 1
	}
	return -1
}

// twoSum returns a+b rounded, and the rounding error, so that sum+err equals a+b exactly (Knuth).
func twoSum(a, b float64) (sum, err float64) {
	sum = a + b
	bv := sum - a
	av := sum - bv
	return sum, (a - av) + (b - bv)
}
