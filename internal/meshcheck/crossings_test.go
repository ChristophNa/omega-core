package meshcheck

import (
	"math"
	"math/big"
	"math/rand/v2"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
)

type tri = [3][3]float32

// Two triangles at right angles, one's edge through the other's middle.
func TestCrossings_EdgeThroughMiddleCrosses(t *testing.T) {
	flat := tri{{-1, -1, 0}, {1, -1, 0}, {0, 1, 0}}
	upright := tri{{0, 0, -1}, {0, 0, 1}, {0, 2, 0}}
	assert.Equal(t, []Pair{{0, 1}}, Crossings([]tri{flat, upright}))
}

// A closed tetrahedron: every pair of faces shares an edge, and none passes through another.
func TestCrossings_ClosedTetrahedronHasNone(t *testing.T) {
	a, b, c, d := [3]float32{0, 0, 0}, [3]float32{1, 0, 0}, [3]float32{0, 1, 0}, [3]float32{0, 0, 1}
	assert.Empty(t, Crossings([]tri{{a, c, b}, {a, b, d}, {b, c, d}, {c, a, d}}))
}

// A corner resting on the other triangle's face touches it without passing through.
func TestCrossings_CornerOnFaceOnlyTouches(t *testing.T) {
	flat := tri{{-1, -1, 0}, {1, -1, 0}, {0, 1, 0}}
	resting := tri{{0, 0, 0}, {0, 0, 1}, {0, 1, 1}}
	assert.Empty(t, Crossings([]tri{flat, resting}))
}

// Two triangles of a fan, sharing a corner, folded so that one's far edge passes through the other: a crossing that a
// check skipping every pair of neighbours would miss.
func TestCrossings_FoldedFanNeighbourCrosses(t *testing.T) {
	v := [3]float32{0, 0, 0}
	first := tri{v, {2, -1, 0}, {2, 1, 0}}
	folded := tri{v, {1, 0.2, -1}, {1, -0.2, 1}}
	assert.Equal(t, []Pair{{0, 1}}, Crossings([]tri{first, folded}))
}

// An edge whose end lies one float32 step past the other triangle's plane crosses it; one ending in the plane does
// not. The plane is tilted, so its points are not exact in float32 and float64 arithmetic alone could not tell.
func TestCrossings_OneFloatStepDeepCrosses(t *testing.T) {
	a, b, c := [3]float32{0.1, 0.2, 0.3}, [3]float32{3.7, -0.9, 1.3}, [3]float32{-1.1, 2.9, -0.7}
	// The centroid rounded to float32 lies within a few steps of the plane. Step it up in z until it lies strictly
	// on one side: p. Then step back down one float32 step at a time until the side changes: q is the first point
	// in the plane or past it.
	p := [3]float32{(a[0] + b[0] + c[0]) / 3, (a[1] + b[1] + c[1]) / 3, (a[2] + b[2] + c[2]) / 3}
	for orient(a, b, c, p) == 0 {
		p[2] = math.Nextafter32(p[2], 10)
	}
	side := orient(a, b, c, p)
	q := p
	for orient(a, b, c, q) == side {
		q[2] = math.Nextafter32(q[2], -10)
	}
	// A thin upright triangle hanging from high above p down to q.
	upright := tri{{p[0], p[1], p[2] + 5}, q, {p[0] + 0.01, p[1], p[2] + 5}}

	inPlane := tri{a, b, c}
	got := Crossings([]tri{inPlane, upright})
	if orient(a, b, c, q) == 0 {
		assert.Empty(t, got)
	} else {
		assert.Equal(t, []Pair{{0, 1}}, got)
	}

	// One more step down puts q past the plane for certain.
	q[2] = math.Nextafter32(q[2], -10)
	upright[1] = q
	assert.Equal(t, []Pair{{0, 1}}, Crossings([]tri{inPlane, upright}))
}

// ratOrient is orient in rational arithmetic, slow and plainly exact: the reference the fast paths are checked against.
func ratOrient(a, b, c, d [3]float32) int {
	diff := func(p, q [3]float32) [3]*big.Rat {
		var r [3]*big.Rat
		for k := range 3 {
			r[k] = new(big.Rat).Sub(new(big.Rat).SetFloat64(float64(p[k])), new(big.Rat).SetFloat64(float64(q[k])))
		}
		return r
	}
	u, v, w := diff(a, d), diff(b, d), diff(c, d)
	mul := func(x, y *big.Rat) *big.Rat { return new(big.Rat).Mul(x, y) }
	minor := func(x, y, z, t *big.Rat) *big.Rat { return new(big.Rat).Sub(mul(x, y), mul(z, t)) }
	det := mul(u[2], minor(v[0], w[1], w[0], v[1]))
	det.Add(det, mul(v[2], minor(w[0], u[1], u[0], w[1])))
	det.Add(det, mul(w[2], minor(u[0], v[1], v[0], u[1])))
	return det.Sign()
}

// nearPlane returns three random points and a fourth within a few float32 steps of their plane, where the float64
// determinant's rounding error is largest relative to its value. scale picks each coordinate's magnitude.
func nearPlane(r *rand.Rand, scale func() float64) (a, b, c, d [3]float32) {
	point := func() [3]float32 {
		return [3]float32{float32(r.NormFloat64() * scale()), float32(r.NormFloat64() * scale()), float32(r.NormFloat64() * scale())}
	}
	a, b, c = point(), point(), point()
	s, u := r.Float64(), r.Float64()
	for k := range 3 {
		d[k] = float32(float64(a[k]) + s*(float64(b[k])-float64(a[k])) + u*(float64(c[k])-float64(a[k])))
	}
	for range r.IntN(3) {
		k := r.IntN(3)
		d[k] = math.Nextafter32(d[k], float32(r.NormFloat64()*1e9))
	}
	return a, b, c, d
}

// orient, with its float64 filter, and exactOrient alone both agree with rational arithmetic near the plane.
func TestOrient_AgreesWithRationalArithmeticNearThePlane(t *testing.T) {
	r := rand.New(rand.NewPCG(1, 2))
	for range 20000 {
		a, b, c, d := nearPlane(r, func() float64 { return 10 })
		want := ratOrient(a, b, c, d)
		if got := orient(a, b, c, d); got != want {
			t.Fatalf("orient(%v, %v, %v, %v) = %d, rational %d", a, b, c, d, got, want)
		}
		if got := exactOrient(a, b, c, d); got != want {
			t.Fatalf("exactOrient(%v, %v, %v, %v) = %d, rational %d", a, b, c, d, got, want)
		}
	}
}

// exactOrient stays exact when coordinates' magnitudes differ by many orders, where differences of float32 values
// are no longer exact in float64.
func TestExactOrient_AgreesWithRationalArithmeticAcrossMagnitudes(t *testing.T) {
	r := rand.New(rand.NewPCG(3, 4))
	for range 20000 {
		a, b, c, d := nearPlane(r, func() float64 { return math.Pow(10, float64(r.IntN(60)-30)) })
		want := ratOrient(a, b, c, d)
		if got := exactOrient(a, b, c, d); got != want {
			t.Fatalf("exactOrient(%v, %v, %v, %v) = %d, rational %d", a, b, c, d, got, want)
		}
	}
}

// Points exactly in one plane give 0, here the plane x = y, which float32 holds exactly at any magnitude.
func TestOrient_PointsInOnePlaneGiveZero(t *testing.T) {
	r := rand.New(rand.NewPCG(5, 6))
	point := func() [3]float32 {
		x := float32(r.NormFloat64() * math.Pow(10, float64(r.IntN(12)-6)))
		return [3]float32{x, x, float32(r.NormFloat64() * 100)}
	}
	for range 1000 {
		a, b, c, d := point(), point(), point(), point()
		assert.Equal(t, 0, orient(a, b, c, d))
	}
}
