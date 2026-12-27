package main_test

import (
	"archive/zip"
	"bytes"
	"io"
	"math"
	"os"
	"path/filepath"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/cmd/compile/internal/cli"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/meshcheck"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/require"
)

// stlTopology summarizes stored float32 STL topology and signed volume.
type stlTopology struct {
	openEdges        int
	nonManifoldEdges int
	flippedEdges     int
	collapsedTris    int
	signedVolume     float64
}

func normF32Key(v [3]float32) [3]uint32 {
	norm := func(x float32) uint32 {
		if x == 0 {
			return math.Float32bits(0)
		}
		return math.Float32bits(x)
	}
	return [3]uint32{norm(v[0]), norm(v[1]), norm(v[2])}
}

func lessKey(a, b [3]uint32) bool {
	if a[0] != b[0] {
		return a[0] < b[0]
	}
	if a[1] != b[1] {
		return a[1] < b[1]
	}
	return a[2] < b[2]
}

// inspectSTL checks every triangle's stored float32 coordinates for collapsed
// triangles, welds vertices by exact normalized IEEE-754 float32 bits, tallies
// open/non-manifold/flipped edges, and computes exact f64 signed volume.
func inspectSTL(tris [][3][3]float32) stlTopology {
	type edgeKey struct{ a, b [3]uint32 }
	type edgeStat struct{ uses, net int }
	edges := make(map[edgeKey]edgeStat, len(tris)*3/2)

	var out stlTopology
	for _, tri := range tris {
		a, b, c := tri[0], tri[1], tri[2]
		ka, kb, kc := normF32Key(a), normF32Key(b), normF32Key(c)

		ab := [3]float32{b[0] - a[0], b[1] - a[1], b[2] - a[2]}
		ac := [3]float32{c[0] - a[0], c[1] - a[1], c[2] - a[2]}
		cx := ab[1]*ac[2] - ab[2]*ac[1]
		cy := ab[2]*ac[0] - ab[0]*ac[2]
		cz := ab[0]*ac[1] - ab[1]*ac[0]
		crossNorm2 := cx*cx + cy*cy + cz*cz
		if ka == kb || kb == kc || ka == kc || !(crossNorm2 > 0) || math.IsInf(float64(crossNorm2), 0) {
			out.collapsedTris++
		}

		keys := [3][3]uint32{ka, kb, kc}
		for v := 0; v < 3; v++ {
			u, w := keys[v], keys[(v+1)%3]
			if u == w {
				continue
			}
			dir := 1
			if lessKey(w, u) {
				u, w = w, u
				dir = -1
			}
			k := edgeKey{u, w}
			st := edges[k]
			st.uses++
			st.net += dir
			edges[k] = st
		}

		out.signedVolume += (float64(a[0])*(float64(b[1])*float64(c[2])-float64(b[2])*float64(c[1])) -
			float64(a[1])*(float64(b[0])*float64(c[2])-float64(b[2])*float64(c[0])) +
			float64(a[2])*(float64(b[0])*float64(c[1])-float64(b[1])*float64(c[0]))) / 6.0
	}

	for _, st := range edges {
		switch {
		case st.uses == 1:
			out.openEdges++
		case st.uses != 2:
			out.nonManifoldEdges++
		case st.net != 0:
			out.flippedEdges++
		}
	}
	return out
}

// assertCleanSimplexSTL verifies all quality invariants on a stored float32 STL:
// non-empty, 0 open edges (holes), 0 non-manifold edges, 0 flipped edges,
// 0 collapsed float32 triangles, 0 exact meshcheck.Crossings pairs, and
// positive signed volume within relTol of wantVol.
func assertCleanSimplexSTL(t *testing.T, name string, tris [][3][3]float32, wantVol, relTol float64) {
	t.Helper()
	require.True(t, len(tris) > 0, "%s: expected non-empty mesh", name)
	topo := inspectSTL(tris)
	assert.Equal(t, 0, topo.openEdges, "%s: open edges (holes)", name)
	assert.Equal(t, 0, topo.nonManifoldEdges, "%s: non-manifold edges", name)
	assert.Equal(t, 0, topo.flippedEdges, "%s: flipped edges", name)
	assert.Equal(t, 0, topo.collapsedTris, "%s: collapsed float32 triangles", name)
	if topo.collapsedTris > 0 {
		shown := 0
		for i, tri := range tris {
			a, b, c := tri[0], tri[1], tri[2]
			ab := [3]float32{b[0] - a[0], b[1] - a[1], b[2] - a[2]}
			ac := [3]float32{c[0] - a[0], c[1] - a[1], c[2] - a[2]}
			cx := ab[1]*ac[2] - ab[2]*ac[1]
			cy := ab[2]*ac[0] - ab[0]*ac[2]
			cz := ab[0]*ac[1] - ab[1]*ac[0]
			if normF32Key(a) == normF32Key(b) || normF32Key(b) == normF32Key(c) || normF32Key(a) == normF32Key(c) || !(cx*cx+cy*cy+cz*cz > 0) {
				t.Logf("%s collapsed tri %d: %v", name, i, tri)
				shown++
				if shown >= 5 {
					break
				}
			}
		}
	}
	crossings := meshcheck.Crossings(tris)
	if len(crossings) > 0 {
		for _, p := range crossings[:min(5, len(crossings))] {
			t.Logf("%s crossing pair (%d, %d): A=%v B=%v", name, p.A, p.B, tris[p.A], tris[p.B])
		}
	}
	assert.Empty(t, crossings, "%s: exact self-intersection pairs", name)
	assert.True(t, topo.signedVolume > 0, "%s: expected positive outward volume, got %g", name, topo.signedVolume)
	if wantVol > 0 {
		relErr := math.Abs(topo.signedVolume-wantVol) / wantVol
		assert.True(t, relErr <= relTol,
			"%s: volume %.4f vs expected %.4f (relErr=%.4e > %.4e)",
			name, topo.signedVolume, wantVol, relErr, relTol)
	}
}

// meshedSimplexFile meshes a testdata/mesh file to STL with --algo simplex and
// returns its decoded triangles.
func meshedSimplexFile(t *testing.T, name string, args ...string) [][3][3]float32 {
	t.Helper()
	out := filepath.Join(t.TempDir(), "part.stl")
	var stdout, stderr bytes.Buffer
	cmdArgs := append([]string{"-t", "stl", "--algo", "simplex", "--no-meta", "-o", out}, args...)
	cmdArgs = append(cmdArgs, filepath.Join("testdata", "mesh", name))
	require.NoError(t, cli.Run(cmdArgs, nil, &stdout, &stderr), "%s: %s", name, stderr.String())
	data, err := os.ReadFile(out)
	require.NoError(t, err)
	return stlTriangles(t, data)
}

// Issue #2 / #7: plain cylinders (rim touch and rim pleat) must be watertight,
// manifold, non-collapsed, and strictly crossing-free under --algo simplex.
func TestRun_STL_CylinderRimDoesNotCrossItself(t *testing.T) {
	cases := []struct {
		name    string
		args    []string
		wantVol float64
		relTol  float64
	}{
		{
			name:    "cylinder_rim_touch.gsl",
			args:    []string{"--subdivision", "6", "--bbox=-8,-8,-8,8,8,8"},
			wantVol: math.Pi * 25.0 * 6.0,
			relTol:  0.01,
		},
		{
			name:    "cylinder_rim_pleat.gsl",
			args:    []string{"--subdivision", "6", "--bbox=-8,-8,-8,8,8,8"},
			wantVol: math.Pi * 5.3 * 5.3 * 6.2,
			relTol:  0.01,
		},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			tris := meshedSimplexFile(t, c.name, c.args...)
			assertCleanSimplexSTL(t, c.name, tris, c.wantVol, c.relTol)
		})
	}
}

// Issue #2 / #7: the conrod's bolt seat leaves a tail of the 3 mm round under
// the counterbore's floor that thins to nothing. Meshed on the conrod's
// anisotropic grid with --algo simplex, it stays watertight and crossing-free.
func TestRun_STL_BoltSeatDoesNotCrossItself(t *testing.T) {
	tris := meshedSimplexFile(t, "bolt_seat.gsl", "--subdivision", "6",
		"--bbox=-41.36328125,-45.778125,-14.0546875,145.36328125,45.778125,14.0546875")
	// Reference volume for the big end + boss + 3 mm round - counterbore
	// (certified interval [60121.5, 62318.3] mm^3, midpoint ~61220 mm^3).
	assertCleanSimplexSTL(t, "bolt_seat.gsl", tris, 61220.0, 0.02)
}

// Issue #7: examples/mechanical/conrod.gsl exports two bodies (rod and cap) in
// a zip archive; both must be watertight, non-collapsed, crossing-free, and
// match their analytical volumes.
func TestRun_STL_ConrodDoesNotCrossItself(t *testing.T) {
	out := filepath.Join(t.TempDir(), "conrod.zip")
	var stdout, stderr bytes.Buffer
	conrodPath := filepath.Join("..", "..", "examples", "mechanical", "conrod.gsl")
	require.NoError(t, cli.Run([]string{
		"-t", "stl", "--algo", "simplex", "--subdivision", "6",
		"--no-meta", "-o", out, conrodPath,
	}, nil, &stdout, &stderr), stderr.String())

	zr, err := zip.OpenReader(out)
	require.NoError(t, err)
	defer zr.Close()

	wantBodies := map[string]struct {
		vol    float64
		relTol float64
	}{
		"rod.stl": {vol: 41161.8, relTol: 0.02},
		"cap.stl": {vol: 14914.9, relTol: 0.02},
	}
	seen := map[string]bool{}
	for _, f := range zr.File {
		spec, ok := wantBodies[f.Name]
		require.True(t, ok, "unexpected zip entry %q", f.Name)
		seen[f.Name] = true
		rc, openErr := f.Open()
		require.NoError(t, openErr)
		data, readErr := io.ReadAll(rc)
		require.NoError(t, rc.Close())
		require.NoError(t, readErr)

		t.Run(f.Name, func(t *testing.T) {
			tris := stlTriangles(t, data)
			assertCleanSimplexSTL(t, f.Name, tris, spec.vol, spec.relTol)
		})
	}
	assert.Equal(t, len(wantBodies), len(seen), "expected both rod.stl and cap.stl in conrod.zip")
}

// Issue #7: full benchmark and adversarial torture suite covering the remaining
// 14 shapes (bringing the total across this file to all 19 shapes, including
// graze_plane at both depth 5 and depth 7).
func TestRun_STL_BenchmarkAndTortureShapesDoNotCrossItself(t *testing.T) {
	wedgeVol := func(angleDeg, cutX float64) float64 {
		halfRad := 0.5 * angleDeg * math.Pi / 180.0
		lFull := 12.0
		lCut := 0.0
		if cutX > -6.0 {
			lCut = 6.0 - cutX
		}
		return (lFull*lFull - lCut*lCut) * math.Tan(halfRad) * 10.0
	}

	cases := []struct {
		name    string
		file    string
		depth   string
		bbox    string
		wantVol float64
		relTol  float64
	}{
		{
			name:    "cube_tilted",
			file:    "cube_tilted.gsl",
			depth:   "5",
			bbox:    "-20,-20,-20,20,20,20",
			wantVol: 8000.0,
			relTol:  0.002,
		},
		{
			name:    "cube_untilted_205",
			file:    "cube_untilted_205.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: 20.5 * 20.5 * 20.5,
			relTol:  0.001,
		},
		{
			name:    "wedge60",
			file:    "wedge60.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: wedgeVol(60, -10),
			relTol:  0.005,
		},
		{
			name:    "wedge30",
			file:    "wedge30.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: wedgeVol(30, -10),
			relTol:  0.005,
		},
		{
			name:    "wedge10",
			file:    "wedge10.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: wedgeVol(10, -10),
			relTol:  0.02,
		},
		{
			name:    "wedge10cut",
			file:    "wedge10cut.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: wedgeVol(10, 3.0),
			relTol:  0.01,
		},
		{
			name:    "wedge05",
			file:    "wedge05.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: wedgeVol(5, -10),
			relTol:  0.035,
		},
		{
			name:    "plate05",
			file:    "plate05.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: 128.0,
			relTol:  0.05,
		},
		{
			name:    "slot05",
			file:    "slot05.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: 4016.0,
			relTol:  0.01,
		},
		{
			name:    "needle02",
			file:    "needle02.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: math.Pi * 0.10 * 0.10 * 16.0,
			relTol:  0.15,
		},
		{
			name:    "graze_plane_d5",
			file:    "graze_plane.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: 1152.0,
			relTol:  0.002,
		},
		{
			name:    "graze_plane_d7",
			file:    "graze_plane.gsl",
			depth:   "7",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: 1152.0,
			relTol:  0.002,
		},
		{
			name:    "octahedron",
			file:    "octahedron.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: 4.0 / 3.0 * 1000.0,
			relTol:  0.01,
		},
		{
			name:    "cross_ribs",
			file:    "cross_ribs.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: 189.0,
			relTol:  0.06,
		},
		{
			name:    "sphere_tangent",
			file:    "sphere_tangent.gsl",
			depth:   "5",
			bbox:    "-16,-16,-16,16,16,16",
			wantVol: 4.0/3.0*math.Pi*125.0 + 1024.0,
			relTol:  0.01,
		},
	}

	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			tris := meshedSimplexFile(t, c.file, "--subdivision", c.depth, "--bbox="+c.bbox)
			assertCleanSimplexSTL(t, c.name, tris, c.wantVol, c.relTol)
		})
	}
}

// Issue #4: default --algo (omitted) uses decimated simplex, and --simplify-tol 0
// disables decimation to return raw simplex output; both remain watertight,
// non-collapsed, and strictly crossing-free.
func TestRun_STL_SimplexDefaultAndRawOption(t *testing.T) {
	defaultOut := filepath.Join(t.TempDir(), "default.stl")
	var stdout, stderr bytes.Buffer
	require.NoError(t, cli.Run([]string{
		"-t", "stl", "--subdivision", "6", "--bbox=-8,-8,-8,8,8,8",
		"--no-meta", "-o", defaultOut, filepath.Join("testdata", "mesh", "cylinder_rim_touch.gsl"),
	}, nil, &stdout, &stderr), stderr.String())
	defaultData, err := os.ReadFile(defaultOut)
	require.NoError(t, err)
	defaultTris := stlTriangles(t, defaultData)
	assertCleanSimplexSTL(t, "cylinder_default", defaultTris, math.Pi*25.0*6.0, 0.01)

	rawTris := meshedSimplexFile(t, "cylinder_rim_touch.gsl",
		"--subdivision", "6", "--bbox=-8,-8,-8,8,8,8", "--simplify-tol", "0")
	assertCleanSimplexSTL(t, "cylinder_raw", rawTris, math.Pi*25.0*6.0, 0.01)

	assert.True(t, len(defaultTris)*10 < len(rawTris),
		"expected >10x triangle reduction from decimation: raw=%d decimated=%d", len(rawTris), len(defaultTris))
}
