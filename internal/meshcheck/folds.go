package meshcheck

import (
	"math"
	"slices"
)

// DefaultFoldAngleDeg is the dihedral threshold in degrees above which an edge
// between two triangles is considered sharply folded back on itself. A triangle
// that exceeds this angle against at least two of its three edge-adjacent
// neighbors is reported by IsolatedFolds.
const DefaultFoldAngleDeg = 95.0

// IsolatedFolds returns, in sorted order, the indices of triangles whose outward
// unit normal disagrees by more than angleDeg degrees with at least two of
// their three welded 2-manifold edge-adjacent neighbors.
//
// Legitimate sharp CAD creases (including 90° box edges and acute knife-edge
// wedges) have at most one >95° edge per triangle, whereas an isolated flipped
// or folded triangle embedded in a smooth surface disagrees with 2 or 3 of its
// neighbors.
func IsolatedFolds(tris [][3][3]float32, angleDeg float64) []int {
	n := len(tris)
	if n < 2 {
		return nil
	}
	cosThresh := math.Cos(angleDeg * math.Pi / 180.0)

	type vKey = [3]uint32
	type eKey struct{ a, b vKey }
	type eInc struct {
		count int
		t0    int
		t1    int
	}

	normKey := func(v [3]float32) vKey {
		norm := func(x float32) uint32 {
			if x == 0 {
				return math.Float32bits(0)
			}
			return math.Float32bits(x)
		}
		return vKey{norm(v[0]), norm(v[1]), norm(v[2])}
	}
	less := func(a, b vKey) bool {
		if a[0] != b[0] {
			return a[0] < b[0]
		}
		if a[1] != b[1] {
			return a[1] < b[1]
		}
		return a[2] < b[2]
	}

	normals := make([][3]float64, n)
	validN := make([]bool, n)
	edges := make(map[eKey]eInc, n*3/2)

	for i, tri := range tris {
		a := [3]float64{float64(tri[0][0]), float64(tri[0][1]), float64(tri[0][2])}
		b := [3]float64{float64(tri[1][0]), float64(tri[1][1]), float64(tri[1][2])}
		c := [3]float64{float64(tri[2][0]), float64(tri[2][1]), float64(tri[2][2])}
		ab := [3]float64{b[0] - a[0], b[1] - a[1], b[2] - a[2]}
		ac := [3]float64{c[0] - a[0], c[1] - a[1], c[2] - a[2]}
		nx := ab[1]*ac[2] - ab[2]*ac[1]
		ny := ab[2]*ac[0] - ab[0]*ac[2]
		nz := ab[0]*ac[1] - ab[1]*ac[0]
		l := math.Sqrt(nx*nx + ny*ny + nz*nz)
		if l > 0 && !math.IsInf(l, 0) && !math.IsNaN(l) {
			normals[i] = [3]float64{nx / l, ny / l, nz / l}
			validN[i] = true
		}

		ks := [3]vKey{normKey(tri[0]), normKey(tri[1]), normKey(tri[2])}
		for e := range 3 {
			u, w := ks[e], ks[(e+1)%3]
			if u == w {
				continue
			}
			if less(w, u) {
				u, w = w, u
			}
			k := eKey{u, w}
			inc := edges[k]
			switch inc.count {
			case 0:
				inc.t0 = i
			case 1:
				inc.t1 = i
			}
			inc.count++
			edges[k] = inc
		}
	}

	badNb := make([]uint8, n)
	for _, inc := range edges {
		if inc.count != 2 || !validN[inc.t0] || !validN[inc.t1] {
			continue
		}
		n0, n1 := normals[inc.t0], normals[inc.t1]
		dot := n0[0]*n1[0] + n0[1]*n1[1] + n0[2]*n1[2]
		if dot < cosThresh {
			badNb[inc.t0]++
			badNb[inc.t1]++
		}
	}

	var out []int
	for i, c := range badNb {
		if c >= 2 {
			out = append(out, i)
		}
	}
	slices.Sort(out)
	return out
}
