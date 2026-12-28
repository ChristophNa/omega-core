package meshcheck

import (
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
)

func TestIsolatedFolds_CleanBoxHasNone(t *testing.T) {
	// Unit cube [0,1]^3 with outward-facing triangles (all creases are 90°).
	v := [8][3]float32{
		{0, 0, 0}, {1, 0, 0}, {1, 1, 0}, {0, 1, 0},
		{0, 0, 1}, {1, 0, 1}, {1, 1, 1}, {0, 1, 1},
	}
	quads := [][4]int{
		{0, 3, 2, 1}, // -Z
		{4, 5, 6, 7}, // +Z
		{0, 1, 5, 4}, // -Y
		{2, 3, 7, 6}, // +Y
		{0, 4, 7, 3}, // -X
		{1, 2, 6, 5}, // +X
	}
	var tris [][3][3]float32
	for _, q := range quads {
		tris = append(tris,
			[3][3]float32{v[q[0]], v[q[1]], v[q[2]]},
			[3][3]float32{v[q[0]], v[q[2]], v[q[3]]},
		)
	}
	assert.Empty(t, IsolatedFolds(tris, DefaultFoldAngleDeg))
}

func TestIsolatedFolds_DetectsNonConvexFoldedTriangle(t *testing.T) {
	// A flat strip with one center triangle flipped 180° relative to all 3 of
	// its edge neighbors.
	a := [3]float32{0, 0, 0}
	b := [3]float32{2, 0, 0}
	c := [3]float32{1, 2, 0}
	d := [3]float32{1, -1, 0}
	e := [3]float32{3, 1, 0}
	f := [3]float32{-1, 1, 0}

	tris := [][3][3]float32{
		{a, c, b}, // index 0: flipped (-Z) surrounded by 3 (+Z) neighbors
		{a, d, b}, // +Z
		{b, e, c}, // +Z
		{c, f, a}, // +Z
	}
	assert.Equal(t, []int{0}, IsolatedFolds(tris, DefaultFoldAngleDeg))
}
