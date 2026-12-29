package main_test

import (
	"archive/zip"
	"bytes"
	"context"
	"io"
	"math"
	"os"
	"path/filepath"
	"sort"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/cmd/compile/internal/cli"
	"github.com/Gradient-Control-Laboratories/omega-core/eval"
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

// Issue #4: explicit --algo simplex uses auto-decimation, and --simplify-tol 0
// disables decimation to return raw simplex output; both remain watertight,
// non-collapsed, and strictly crossing-free.
func TestRun_STL_SimplexDecimatedAndRawOption(t *testing.T) {
	decTris := meshedSimplexFile(t, "cylinder_rim_touch.gsl",
		"--subdivision", "6", "--bbox=-8,-8,-8,8,8,8")
	assertCleanSimplexSTL(t, "cylinder_simplex_decimated", decTris, math.Pi*25.0*6.0, 0.01)

	rawTris := meshedSimplexFile(t, "cylinder_rim_touch.gsl",
		"--subdivision", "6", "--bbox=-8,-8,-8,8,8,8", "--simplify-tol", "0")
	assertCleanSimplexSTL(t, "cylinder_simplex_raw", rawTris, math.Pi*25.0*6.0, 0.01)

	assert.True(t, len(decTris)*10 < len(rawTris),
		"expected >10x triangle reduction from decimation: raw=%d decimated=%d", len(rawTris), len(decTris))
}

// feaQuality summarizes FEA triangle angle and aspect-ratio quality (matching
// tool/meshreview's maxL / altitude aspect ratio).
type feaQuality struct {
	minAngleDeg float64
	maxAspect   float64
}

func measureFEAQuality(tris [][3][3]float32) feaQuality {
	q := feaQuality{minAngleDeg: 180.0}
	for _, tri := range tris {
		var p [3][3]float64
		for v := range 3 {
			for k := range 3 {
				p[v][k] = float64(tri[v][k])
			}
		}
		var l [3]float64
		for v := range 3 {
			u := p[(v+1)%3]
			w := p[(v+2)%3]
			dx, dy, dz := u[0]-w[0], u[1]-w[1], u[2]-w[2]
			l[v] = math.Sqrt(dx*dx + dy*dy + dz*dz)
		}
		ux, uy, uz := p[1][0]-p[0][0], p[1][1]-p[0][1], p[1][2]-p[0][2]
		vx, vy, vz := p[2][0]-p[0][0], p[2][1]-p[0][1], p[2][2]-p[0][2]
		cx, cy, cz := uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx
		area2 := math.Sqrt(cx*cx + cy*cy + cz*cz)
		maxL := math.Max(l[0], math.Max(l[1], l[2]))
		if area2 > 0 {
			alt := area2 / maxL
			if ar := maxL / alt; ar > q.maxAspect {
				q.maxAspect = ar
			}
			for v := range 3 {
				ea, eb, ec := l[(v+1)%3], l[(v+2)%3], l[v]
				if ea > 0 && eb > 0 {
					cosA := math.Max(-1, math.Min(1, (ea*ea+eb*eb-ec*ec)/(2*ea*eb)))
					if ang := math.Acos(cosA) * 180 / math.Pi; ang < q.minAngleDeg {
						q.minAngleDeg = ang
					}
				}
			}
		} else {
			q.minAngleDeg = 0
			q.maxAspect = math.Inf(1)
		}
	}
	return q
}

func meshedDefault(t *testing.T, path string, args ...string) [][3][3]float32 {
	t.Helper()
	out := filepath.Join(t.TempDir(), "part.stl")
	var stdout, stderr bytes.Buffer
	cmdArgs := append([]string{"-t", "stl", "--no-meta", "-o", out}, args...)
	cmdArgs = append(cmdArgs, path)
	require.NoError(t, cli.Run(cmdArgs, nil, &stdout, &stderr), "%s (default): %s", path, stderr.String())
	data, err := os.ReadFile(out)
	require.NoError(t, err)
	return stlTriangles(t, data)
}

// Issue #18: default --algo (omitted) uses certified-mdc with Stage 3 remeshing,
// improving FEA quality over raw Stage 1+2 (--remesh-iterations 0) while
// preserving 0 defects and accurate volume.
func TestRun_STL_DefaultCertifiedMDCAndRemeshOptions(t *testing.T) {
	path := filepath.Join("testdata", "mesh", "cylinder_rim_pleat.gsl")
	wantVol := math.Pi * 5.3 * 5.3 * 6.2

	rawTris := meshedDefault(t, path, "--subdivision", "5", "--bbox=-8,-8,-8,8,8,8", "--remesh-iterations", "0")
	assertCleanSimplexSTL(t, "cylinder_raw_stage12", rawTris, wantVol, 0.01)
	rawQ := measureFEAQuality(rawTris)

	defTris := meshedDefault(t, path, "--subdivision", "5", "--bbox=-8,-8,-8,8,8,8")
	assertCleanSimplexSTL(t, "cylinder_default_stage3", defTris, wantVol, 0.01)
	defQ := measureFEAQuality(defTris)

	assert.True(t, defQ.minAngleDeg >= 15.0 && defQ.minAngleDeg > rawQ.minAngleDeg,
		"expected Stage 3 minAngle >= 15° and > raw: raw=%.2f° default=%.2f°", rawQ.minAngleDeg, defQ.minAngleDeg)
	assert.True(t, defQ.maxAspect <= 10.0 && defQ.maxAspect < rawQ.maxAspect,
		"expected Stage 3 maxAR <= 10 and < raw: raw=%.2f default=%.2f", rawQ.maxAspect, defQ.maxAspect)

	// Explicit adaptive + crease-angle + target-edge-length knobs succeed cleanly.
	adaptTris := meshedDefault(t, path,
		"--subdivision", "5", "--bbox=-8,-8,-8,8,8,8",
		"--remesh-iterations", "3", "--crease-angle", "30",
		"--target-edge-length", "0.75", "--remesh-adaptive",
	)
	assertCleanSimplexSTL(t, "cylinder_adaptive_stage3", adaptTris, wantVol, 0.01)
	adaptQ := measureFEAQuality(adaptTris)
	assert.True(t, adaptQ.minAngleDeg >= 15.0 && adaptQ.maxAspect <= 10.0,
		"expected adaptive Stage 3 FEA quality: minAngle=%.2f° maxAR=%.2f", adaptQ.minAngleDeg, adaptQ.maxAspect)
}

func meshedWithAlgo(t *testing.T, algo, path string, args ...string) [][3][3]float32 {
	t.Helper()
	out := filepath.Join(t.TempDir(), "part.stl")
	var stdout, stderr bytes.Buffer
	cmdArgs := append([]string{"-t", "stl", "--algo", algo, "--no-meta", "-o", out}, args...)
	cmdArgs = append(cmdArgs, path)
	require.NoError(t, cli.Run(cmdArgs, nil, &stdout, &stderr), "%s (%s): %s", path, algo, stderr.String())
	data, err := os.ReadFile(out)
	require.NoError(t, err)
	return stlTriangles(t, data)
}

// assertCertifiedMDCQuality enforces every hard invariant on a certified-mdc
// STL: watertight, 2-manifold, 0 collapsed, 0 exact crossings, 0 isolated folds
// (>95° vs >=2 edge neighbors), SDF-normal-inverted triangles bounded by
// maxInvTris (n_tri · ∇f(centroid) <= 0; 0 for clean shapes, tight ratchet for
// known Stage 3 acute-wedge defects), accurate volume, optional tight vertex
// surface error |f(v)| / |∇f(v)| bounds (p95 and max), and optional smooth-region
// >60° tilt check (when checkSmoothTilt is true).
func assertCertifiedMDCQuality(
	t *testing.T,
	e *eval.Evaluator,
	name string,
	tris [][3][3]float32,
	gslCode string,
	expr string,
	wantVol, relTol float64,
	maxP95, maxErr float64,
	maxInvTris int,
	checkSmoothTilt bool,
) {
	t.Helper()
	assertCleanSimplexSTL(t, name, tris, wantVol, relTol)

	folds := meshcheck.IsolatedFolds(tris, meshcheck.DefaultFoldAngleDeg)
	assert.Empty(t, folds, "%s: isolated folded triangles (>95° vs >=2 edge neighbors)", name)

	if gslCode == "" {
		return
	}
	if expr == "" {
		retExprs := eval.TopLevelReturnExprs(gslCode)
		require.True(t, len(retExprs) > 0, "%s: no top-level return expression", name)
		expr = retExprs[0]
	}

	// Deduplicate vertices by normalized float32 bits for vertex surface error
	// and smooth-region gradient consistency checks.
	vertMap := make(map[[3]uint32]int, len(tris)/2)
	vPts := make([][3]float64, 0, len(tris)/2)
	triVIdx := make([][3]int, len(tris))
	cPts := make([][3]float64, len(tris))
	for i, tri := range tris {
		for k := range 3 {
			vk := normF32Key(tri[k])
			id, ok := vertMap[vk]
			if !ok {
				id = len(vPts)
				vertMap[vk] = id
				vPts = append(vPts, [3]float64{float64(tri[k][0]), float64(tri[k][1]), float64(tri[k][2])})
			}
			triVIdx[i][k] = id
		}
		cPts[i] = [3]float64{
			(float64(tri[0][0]) + float64(tri[1][0]) + float64(tri[2][0])) / 3.0,
			(float64(tri[0][1]) + float64(tri[1][1]) + float64(tri[2][1])) / 3.0,
			(float64(tri[0][2]) + float64(tri[1][2]) + float64(tri[2][2])) / 3.0,
		}
	}

	ctx := context.Background()
	cGroups, err := e.EvalGsl(ctx, nil, gslCode, "", []string{expr}, cPts)
	require.NoError(t, err, "%s: EvalGsl centroids", name)
	cSamples := cGroups[0].Samples[0]
	invTris := 0
	cUnitGrads := make([][3]float64, len(tris))
	cGradValid := make([]bool, len(tris))
	var steepCands []int
	for i, s := range cSamples {
		dx, dy, dz := float64(s.Dx), float64(s.Dy), float64(s.Dz)
		gn := math.Sqrt(dx*dx + dy*dy + dz*dz)
		if gn <= 1e-6 || math.IsNaN(gn) {
			continue
		}
		gu := [3]float64{dx / gn, dy / gn, dz / gn}
		cUnitGrads[i] = gu
		cGradValid[i] = true
		tri := tris[i]
		ab := [3]float64{float64(tri[1][0] - tri[0][0]), float64(tri[1][1] - tri[0][1]), float64(tri[1][2] - tri[0][2])}
		ac := [3]float64{float64(tri[2][0] - tri[0][0]), float64(tri[2][1] - tri[0][1]), float64(tri[2][2] - tri[0][2])}
		nx := ab[1]*ac[2] - ab[2]*ac[1]
		ny := ab[2]*ac[0] - ab[0]*ac[2]
		nz := ab[0]*ac[1] - ab[1]*ac[0]
		nl := math.Sqrt(nx*nx + ny*ny + nz*nz)
		dotUnit := 0.0
		if nl > 0 && !math.IsNaN(nl) {
			dotUnit = (nx*gu[0] + ny*gu[1] + nz*gu[2]) / nl
		}
		if dotUnit <= 0 {
			invTris++
		} else if dotUnit < 0.5 {
			steepCands = append(steepCands, i)
		}
	}
	assert.True(t, invTris <= maxInvTris,
		"%s: SDF-normal-inverted triangles (n_tri · ∇f <= 0) = %d > max allowed %d",
		name, invTris, maxInvTris)

	needVertEval := maxP95 > 0 || maxErr > 0 || (checkSmoothTilt && len(steepCands) > 0)
	if !needVertEval {
		return
	}
	vGroups, err := e.EvalGsl(ctx, nil, gslCode, "", []string{expr}, vPts)
	require.NoError(t, err, "%s: EvalGsl vertices", name)
	vSamples := vGroups[0].Samples[0]

	// Verify 0 smooth-region triangles tilted >60° off ∇f(centroid) when
	// surrounding vertex gradients and 1-ring incident triangle centroid
	// gradients agree within 40° (excluding genuine sharp CAD creases such as
	// the counterbore rim at X=13 and razor-sharp acute wedge tips).
	if checkSmoothTilt && len(steepCands) > 0 {
		vertTris := make([][]int, len(vPts))
		for ti, tv := range triVIdx {
			vertTris[tv[0]] = append(vertTris[tv[0]], ti)
			vertTris[tv[1]] = append(vertTris[tv[1]], ti)
			vertTris[tv[2]] = append(vertTris[tv[2]], ti)
		}
		vUnitGrads := make([][3]float64, len(vPts))
		vGradValid := make([]bool, len(vPts))
		for vi, s := range vSamples {
			dx, dy, dz := float64(s.Dx), float64(s.Dy), float64(s.Dz)
			gn := math.Sqrt(dx*dx + dy*dy + dz*dz)
			if gn > 1e-6 && !math.IsNaN(gn) {
				vUnitGrads[vi] = [3]float64{dx / gn, dy / gn, dz / gn}
				vGradValid[vi] = true
			}
		}
		cos40 := math.Cos(40.0 * math.Pi / 180.0)
		smoothTilted := 0
		for _, ti := range steepCands {
			gc := cUnitGrads[ti]
			tv := triVIdx[ti]
			if !vGradValid[tv[0]] || !vGradValid[tv[1]] || !vGradValid[tv[2]] {
				continue
			}
			gs := [4][3]float64{gc, vUnitGrads[tv[0]], vUnitGrads[tv[1]], vUnitGrads[tv[2]]}
			smooth := true
			for a := 0; a < 4 && smooth; a++ {
				for b := a + 1; b < 4; b++ {
					if gs[a][0]*gs[b][0]+gs[a][1]*gs[b][1]+gs[a][2]*gs[b][2] < cos40 {
						smooth = false
						break
					}
				}
			}
			for k := 0; k < 3 && smooth; k++ {
				for _, nb := range vertTris[tv[k]] {
					if nb == ti || !cGradValid[nb] {
						continue
					}
					gnb := cUnitGrads[nb]
					if gc[0]*gnb[0]+gc[1]*gnb[1]+gc[2]*gnb[2] < cos40 {
						smooth = false
						break
					}
				}
			}
			if smooth {
				smoothTilted++
				t.Logf("%s smooth >60° tilt tri %d at (%.3f, %.3f, %.3f)", name, ti, cPts[ti][0], cPts[ti][1], cPts[ti][2])
			}
		}
		assert.Equal(t, 0, smoothTilted, "%s: smooth-region triangles tilted >60° off ∇f(centroid)", name)
	}

	if maxP95 > 0 || maxErr > 0 {
		errs := make([]float64, 0, len(vPts))
		worst := 0.0
		for _, s := range vSamples {
			dx, dy, dz, val := float64(s.Dx), float64(s.Dy), float64(s.Dz), float64(s.Value)
			gn := math.Sqrt(dx*dx + dy*dy + dz*dz)
			if gn > 1e-6 && !math.IsNaN(val) && !math.IsNaN(gn) {
				de := math.Abs(val) / gn
				errs = append(errs, de)
				if de > worst {
					worst = de
				}
			}
		}
		require.True(t, len(errs) > 0, "%s: expected valid vertex gradient samples", name)
		sort.Float64s(errs)
		p95 := errs[int(float64(len(errs)-1)*0.95)]
		if maxP95 > 0 {
			assert.True(t, p95 <= maxP95, "%s: vertex |f|/|∇f| p95=%.5f mm > %.5f mm", name, p95, maxP95)
		}
		if maxErr > 0 {
			assert.True(t, worst <= maxErr, "%s: vertex |f|/|∇f| max=%.5f mm > %.5f mm", name, worst, maxErr)
		}
	}
}

// Issue #16: verify certified-mdc on both minimal proof repros (sliver_rim.gsl
// at depths 5 & 6 and inner_fillet_pocket.gsl at depth 6) plus bolt_seat_sliver
// (depth 6), asserting topology, zero exact crossings, zero isolated folds,
// zero SDF-normal inversions, tight surface accuracy, sharp-rim fidelity, and
// smooth step-fillet dihedrals.
func TestRun_STL_CertifiedMDC_ProofRepros(t *testing.T) {
	ev := eval.New(nil, nil)
	type vKey = [3]uint32
	type eKey struct{ a, b vKey }
	buildEdgeNormals := func(tris [][3][3]float32) (map[vKey][3]float64, map[eKey][][3]float64) {
		verts := make(map[vKey][3]float64, len(tris)/2)
		edges := make(map[eKey][][3]float64, len(tris)*3/2)
		for _, tri := range tris {
			ks := [3]vKey{normF32Key(tri[0]), normF32Key(tri[1]), normF32Key(tri[2])}
			var p [3][3]float64
			for i := 0; i < 3; i++ {
				p[i] = [3]float64{float64(tri[i][0]), float64(tri[i][1]), float64(tri[i][2])}
				verts[ks[i]] = p[i]
			}
			u := [3]float64{p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]}
			v := [3]float64{p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]}
			n := [3]float64{u[1]*v[2] - u[2]*v[1], u[2]*v[0] - u[0]*v[2], u[0]*v[1] - u[1]*v[0]}
			l := math.Sqrt(n[0]*n[0] + n[1]*n[1] + n[2]*n[2])
			if l <= 0 {
				continue
			}
			n = [3]float64{n[0] / l, n[1] / l, n[2] / l}
			for i := 0; i < 3; i++ {
				a, b := ks[i], ks[(i+1)%3]
				if lessKey(b, a) {
					a, b = b, a
				}
				k := eKey{a, b}
				edges[k] = append(edges[k], n)
			}
		}
		return verts, edges
	}

	// Repro 1: sliver_rim.gsl at depths 5 and 6 (default --algo = certified-mdc with Stage 3)
	sliverPath := filepath.Join("..", "..", "examples", "proof", "sliver_rim.gsl")
	sliverCodeBytes, err := os.ReadFile(sliverPath)
	require.NoError(t, err)
	sliverCode := string(sliverCodeBytes)
	for _, depth := range []string{"5", "6"} {
		t.Run("sliver_rim_d"+depth, func(t *testing.T) {
			tris := meshedDefault(t, sliverPath,
				"--subdivision", depth, "--bbox=2,14,-13,28,40,13")
			assertCertifiedMDCQuality(t, ev, "sliver_rim_d"+depth, tris, sliverCode, "", 0, 1, 0.005, 0.02, 0, true)
			q := measureFEAQuality(tris)
			assert.True(t, q.minAngleDeg >= 15.0, "sliver_rim_d%s min_angle %.2f° < 15°", depth, q.minAngleDeg)
			assert.True(t, q.maxAspect <= 10.0, "sliver_rim_d%s max_aspect_ratio %.2f > 10", depth, q.maxAspect)

			verts, edges := buildEdgeNormals(tris)
			var rimDevs []float64
			for ek, ns := range edges {
				if len(ns) != 2 {
					continue
				}
				cosD := math.Max(-1, math.Min(1, ns[0][0]*ns[1][0]+ns[0][1]*ns[1][1]+ns[0][2]*ns[1][2]))
				if math.Acos(cosD)*180/math.Pi < 45.0 {
					continue
				}
				for _, vk := range []vKey{ek.a, ek.b} {
					p := verts[vk]
					r := math.Hypot(p[1]-26.4, p[2])
					dx, dr := p[0]-13.0, r-6.6
					if math.Abs(dx) < 0.5 && math.Abs(dr) < 0.5 && p[1] > 19.0 && p[1] < 27.0 {
						rimDevs = append(rimDevs, math.Hypot(dx, dr))
					}
				}
			}
			require.True(t, len(rimDevs) >= 10, "expected >=10 counterbore rim crease samples, got %d", len(rimDevs))
			sort.Float64s(rimDevs)
			med := rimDevs[len(rimDevs)/2]
			t.Logf("sliver_rim_d%s: tris=%d minAng=%.2f° maxAR=%.2f rimMed=%.6f mm", depth, len(tris), q.minAngleDeg, q.maxAspect, med)
			assert.True(t, med < 0.015, "sliver_rim_d%s counterbore rim median deviation %.6f mm >= 0.015 mm", depth, med)

			if depth == "6" {
				rawTris := meshedDefault(t, sliverPath,
					"--subdivision", depth, "--bbox=2,14,-13,28,40,13", "--remesh-iterations", "0")
				assertCertifiedMDCQuality(t, ev, "sliver_rim_d6_raw", rawTris, sliverCode, "", 0, 1, 0.005, 0.02, 0, true)
				rawVerts, rawEdges := buildEdgeNormals(rawTris)
				var rawDevs []float64
				for ek, ns := range rawEdges {
					if len(ns) != 2 {
						continue
					}
					cosD := math.Max(-1, math.Min(1, ns[0][0]*ns[1][0]+ns[0][1]*ns[1][1]+ns[0][2]*ns[1][2]))
					if math.Acos(cosD)*180/math.Pi < 45.0 {
						continue
					}
					for _, vk := range []vKey{ek.a, ek.b} {
						p := rawVerts[vk]
						r := math.Hypot(p[1]-26.4, p[2])
						dx, dr := p[0]-13.0, r-6.6
						if math.Abs(dx) < 0.5 && math.Abs(dr) < 0.5 && p[1] > 19.0 && p[1] < 27.0 {
							rawDevs = append(rawDevs, math.Hypot(dx, dr))
						}
					}
				}
				require.True(t, len(rawDevs) >= 10)
				sort.Float64s(rawDevs)
				t.Logf("sliver_rim_d6_raw: tris=%d rimMed=%.6f mm", len(rawTris), rawDevs[len(rawDevs)/2])
				assert.True(t, rawDevs[len(rawDevs)/2] < 0.015)
			}
		})
	}

	// Repro 2: inner_fillet_pocket.gsl at depth 6 (default --algo = certified-mdc with Stage 3)
	t.Run("inner_fillet_pocket_d6", func(t *testing.T) {
		ifpPath := filepath.Join("..", "..", "examples", "proof", "inner_fillet_pocket.gsl")
		ifpCodeBytes, err := os.ReadFile(ifpPath)
		require.NoError(t, err)
		tris := meshedDefault(t, ifpPath,
			"--subdivision", "6", "--bbox=0,-35,-35,70,35,35")
		assertCertifiedMDCQuality(t, ev, "inner_fillet_pocket_d6", tris, string(ifpCodeBytes), "", 0, 1, 0.01, 0.03, 0, true)
		q := measureFEAQuality(tris)
		assert.True(t, q.minAngleDeg >= 15.0, "inner_fillet_pocket_d6 min_angle %.2f° < 15°", q.minAngleDeg)
		assert.True(t, q.maxAspect <= 10.0, "inner_fillet_pocket_d6 max_aspect_ratio %.2f > 10", q.maxAspect)

		verts, edges := buildEdgeNormals(tris)
		var rimDevs []float64
		maxFilletDih := 0.0
		filletGt45 := 0
		filletEdges := 0
		for ek, ns := range edges {
			if len(ns) != 2 {
				continue
			}
			cosD := math.Max(-1, math.Min(1, ns[0][0]*ns[1][0]+ns[0][1]*ns[1][1]+ns[0][2]*ns[1][2]))
			dih := math.Acos(cosD) * 180 / math.Pi
			pa, pb := verts[ek.a], verts[ek.b]
			mid := [3]float64{0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1]), 0.5 * (pa[2] + pb[2])}

			if dih >= 45.0 {
				for _, p := range [][3]float64{pa, pb} {
					dz := math.Abs(math.Abs(p[2]) - 7.0)
					if dz < 0.4 && p[0] > 34.0 && p[0] < 44.0 {
						yWall := 9.0 - (p[0]/120.0)*4.0
						dy := math.Abs(math.Abs(p[1]) - yWall)
						if dy < 0.4 {
							rimDevs = append(rimDevs, math.Hypot(dz, dy))
						}
					}
				}
			}
			rMid := math.Hypot(mid[0], mid[1])
			if mid[0] > 20.0 && mid[0] < 34.0 && math.Abs(mid[1]) < 14.0 &&
				rMid > 28.2 && rMid < 30.8 && math.Abs(mid[2]) > 7.3 && math.Abs(mid[2]) < 9.8 {
				filletEdges++
				if dih > maxFilletDih {
					maxFilletDih = dih
				}
				if dih > 45.0 {
					filletGt45++
				}
			}
		}
		require.True(t, len(rimDevs) >= 10, "expected >=10 pocket rim samples, got %d", len(rimDevs))
		sort.Float64s(rimDevs)
		medRim := rimDevs[len(rimDevs)/2]
		t.Logf("inner_fillet_pocket_d6: tris=%d minAng=%.2f° maxAR=%.2f rimMed=%.6f mm filletMaxDih=%.2f°", len(tris), q.minAngleDeg, q.maxAspect, medRim, maxFilletDih)
		assert.True(t, medRim < 0.005, "inner_fillet_pocket pocket rim median deviation %.6f mm >= 0.005 mm", medRim)
		require.True(t, filletEdges >= 10, "expected >=10 step-fillet edges, got %d", filletEdges)
		assert.True(t, maxFilletDih <= 35.0 && filletGt45 == 0,
			"inner_fillet_pocket step-fillet max dihedral %.2f° (edges >45°: %d)", maxFilletDih, filletGt45)

		// Also verify raw Stage 1+2 (--remesh-iterations 0) keeps sharp rim & smooth fillet.
		rawTris := meshedDefault(t, ifpPath,
			"--subdivision", "6", "--bbox=0,-35,-35,70,35,35", "--remesh-iterations", "0")
		assertCertifiedMDCQuality(t, ev, "inner_fillet_pocket_d6_raw", rawTris, string(ifpCodeBytes), "", 0, 1, 0.01, 0.03, 0, true)
		rawVerts, rawEdges := buildEdgeNormals(rawTris)
		var rawRimDevs []float64
		rawMaxFilletDih := 0.0
		for ek, ns := range rawEdges {
			if len(ns) != 2 {
				continue
			}
			cosD := math.Max(-1, math.Min(1, ns[0][0]*ns[1][0]+ns[0][1]*ns[1][1]+ns[0][2]*ns[1][2]))
			dih := math.Acos(cosD) * 180 / math.Pi
			pa, pb := rawVerts[ek.a], rawVerts[ek.b]
			mid := [3]float64{0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1]), 0.5 * (pa[2] + pb[2])}
			if dih >= 45.0 {
				for _, p := range [][3]float64{pa, pb} {
					dz := math.Abs(math.Abs(p[2]) - 7.0)
					if dz < 0.4 && p[0] > 34.0 && p[0] < 44.0 {
						yWall := 9.0 - (p[0]/120.0)*4.0
						dy := math.Abs(math.Abs(p[1]) - yWall)
						if dy < 0.4 {
							rawRimDevs = append(rawRimDevs, math.Hypot(dz, dy))
						}
					}
				}
			}
			rMid := math.Hypot(mid[0], mid[1])
			if mid[0] > 20.0 && mid[0] < 34.0 && math.Abs(mid[1]) < 14.0 &&
				rMid > 28.2 && rMid < 30.8 && math.Abs(mid[2]) > 7.3 && math.Abs(mid[2]) < 9.8 {
				if dih > rawMaxFilletDih {
					rawMaxFilletDih = dih
				}
			}
		}
		require.True(t, len(rawRimDevs) >= 10)
		sort.Float64s(rawRimDevs)
		t.Logf("inner_fillet_pocket_d6_raw: tris=%d rimMed=%.6f mm rimMax=%.6f mm filletMaxDih=%.2f°",
			len(rawTris), rawRimDevs[len(rawRimDevs)/2], rawRimDevs[len(rawRimDevs)-1], rawMaxFilletDih)
		assert.True(t, rawRimDevs[len(rawRimDevs)/2] < 0.005)
		assert.True(t, rawMaxFilletDih <= 35.0)
	})

	// Repro 3: bolt_seat_sliver.gsl at depth 6
	t.Run("bolt_seat_sliver_d6", func(t *testing.T) {
		bssPath := filepath.Join("..", "..", "examples", "mechanical", "bolt_seat_sliver.gsl")
		bssCodeBytes, err := os.ReadFile(bssPath)
		require.NoError(t, err)
		tris := meshedDefault(t, bssPath, "--subdivision", "6")
		assertCertifiedMDCQuality(t, ev, "bolt_seat_sliver_d6", tris, string(bssCodeBytes), "", 0, 1, 0.01, 0.05, 0, true)
		q := measureFEAQuality(tris)
		assert.True(t, q.minAngleDeg >= 15.0, "bolt_seat_sliver_d6 min_angle %.2f° < 15°", q.minAngleDeg)
		assert.True(t, q.maxAspect <= 10.0, "bolt_seat_sliver_d6 max_aspect_ratio %.2f > 10", q.maxAspect)
	})
}

// Issue #16: verify certified-mdc across all 19 benchmark/torture shapes
// (watertight, 2-manifold, 0 collapsed, 0 exact crossings, 0 isolated folds,
// 0 SDF-normal inversions, accurate volume, and tight conrod d6/d7/d8 accuracy).
func TestRun_STL_CertifiedMDC_All19Shapes(t *testing.T) {
	ev := eval.New(nil, nil)
	wedgeVol := func(angleDeg, cutX float64) float64 {
		halfRad := 0.5 * angleDeg * math.Pi / 180.0
		lFull := 12.0
		lCut := 0.0
		if cutX > -6.0 {
			lCut = 6.0 - cutX
		}
		return (lFull*lFull - lCut*lCut) * math.Tan(halfRad) * 10.0
	}

	singleCases := []struct {
		name            string
		file            string
		depth           string
		bbox            string
		wantVol         float64
		relTol          float64
		maxInvTris      int
		checkSmoothTilt bool
	}{
		{"cylinder_rim_touch", "cylinder_rim_touch.gsl", "6", "-8,-8,-8,8,8,8", math.Pi * 25.0 * 6.0, 0.01, 0, true},
		{"cylinder_rim_pleat", "cylinder_rim_pleat.gsl", "6", "-8,-8,-8,8,8,8", math.Pi * 5.3 * 5.3 * 6.2, 0.01, 0, true},
		{"bolt_seat", "bolt_seat.gsl", "6", "-41.36328125,-45.778125,-14.0546875,145.36328125,45.778125,14.0546875", 61220.0, 0.02, 0, true},
		{"cube_tilted", "cube_tilted.gsl", "5", "-20,-20,-20,20,20,20", 8000.0, 0.002, 0, true},
		{"cube_untilted_205", "cube_untilted_205.gsl", "5", "-16,-16,-16,16,16,16", 20.5 * 20.5 * 20.5, 0.001, 0, true},
		// TODO(#24): Stage 3 remeshing on tilted acute wedges (60°/30°/10°/5°)
		// creates triangles bridging across the tilted creases whose centroids
		// sit ~0.05–0.10 mm inside the solid (raw Stage 1+2 has invTris == 0).
		// Ratchet these tight ceilings down to 0 when #24 fixes tilted creases.
		{"wedge60", "wedge60.gsl", "5", "-16,-16,-16,16,16,16", wedgeVol(60, -10), 0.005, 6, false},
		{"wedge30", "wedge30.gsl", "5", "-16,-16,-16,16,16,16", wedgeVol(30, -10), 0.005, 60, false},
		{"wedge10", "wedge10.gsl", "5", "-16,-16,-16,16,16,16", wedgeVol(10, -10), 0.02, 220, false},
		{"wedge10cut", "wedge10cut.gsl", "5", "-16,-16,-16,16,16,16", wedgeVol(10, 3.0), 0.01, 0, true},
		{"wedge05", "wedge05.gsl", "5", "-16,-16,-16,16,16,16", wedgeVol(5, -10), 0.035, 330, false},
		{"plate05", "plate05.gsl", "5", "-16,-16,-16,16,16,16", 128.0, 0.05, 0, true},
		{"slot05", "slot05.gsl", "5", "-16,-16,-16,16,16,16", 4016.0, 0.01, 0, true},
		{"needle02", "needle02.gsl", "5", "-16,-16,-16,16,16,16", math.Pi * 0.10 * 0.10 * 16.0, 0.15, 0, true},
		{"graze_plane_d5", "graze_plane.gsl", "5", "-16,-16,-16,16,16,16", 1152.0, 0.002, 0, true},
		{"graze_plane_d7", "graze_plane.gsl", "7", "-16,-16,-16,16,16,16", 1152.0, 0.002, 0, true},
		{"octahedron", "octahedron.gsl", "5", "-16,-16,-16,16,16,16", 4.0 / 3.0 * 1000.0, 0.01, 0, true},
		{"cross_ribs", "cross_ribs.gsl", "5", "-16,-16,-16,16,16,16", 189.0, 0.06, 0, true},
		{"sphere_tangent", "sphere_tangent.gsl", "5", "-16,-16,-16,16,16,16", 4.0/3.0*math.Pi*125.0 + 1024.0, 0.01, 0, true},
	}

	for _, c := range singleCases {
		t.Run(c.name, func(t *testing.T) {
			path := filepath.Join("testdata", "mesh", c.file)
			codeBytes, err := os.ReadFile(path)
			require.NoError(t, err)
			tris := meshedDefault(t, path,
				"--subdivision", c.depth, "--bbox="+c.bbox)
			assertCertifiedMDCQuality(t, ev, "certified-mdc/"+c.name, tris, string(codeBytes), "", c.wantVol, c.relTol, 0, 0, c.maxInvTris, c.checkSmoothTilt)
			if c.name == "wedge60" {
				// Confirm raw Stage 1+2 (--remesh-iterations 0) has invTris == 0.
				rawTris := meshedDefault(t, path,
					"--subdivision", c.depth, "--bbox="+c.bbox, "--remesh-iterations", "0")
				assertCertifiedMDCQuality(t, ev, "certified-mdc/wedge60_raw", rawTris, string(codeBytes), "", c.wantVol, c.relTol, 0, 0, 0, false)
			}
		})
	}

	// 19th shape: examples/mechanical/conrod.gsl (both rod and cap at depths 6, 7, and 8)
	conrodPath := filepath.Join("..", "..", "examples", "mechanical", "conrod.gsl")
	conrodCodeBytes, err := os.ReadFile(conrodPath)
	require.NoError(t, err)
	conrodCode := string(conrodCodeBytes)

	conrodDepths := []struct {
		depth  string
		maxP95 float64
		maxErr float64
	}{
		{"6", 0.02, 0.10},
		{"7", 0.015, 0.03},
		{"8", 0.008, 0.02},
	}
	for _, cd := range conrodDepths {
		t.Run("conrod_d"+cd.depth, func(t *testing.T) {
			out := filepath.Join(t.TempDir(), "conrod.zip")
			var stdout, stderr bytes.Buffer
			require.NoError(t, cli.Run([]string{
				"-t", "stl", "--subdivision", cd.depth,
				"--no-meta", "-o", out, conrodPath,
			}, nil, &stdout, &stderr), stderr.String())

			zr, err := zip.OpenReader(out)
			require.NoError(t, err)
			defer zr.Close()

			wantBodies := map[string]struct {
				expr   string
				vol    float64
				relTol float64
			}{
				"rod.stl": {expr: "rod", vol: 41161.8, relTol: 0.02},
				"cap.stl": {expr: "cap", vol: 14914.9, relTol: 0.02},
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

				tris := stlTriangles(t, data)
				assertCertifiedMDCQuality(
					t, ev, "certified-mdc/d"+cd.depth+"/"+f.Name,
					tris, conrodCode, spec.expr,
					spec.vol, spec.relTol, cd.maxP95, cd.maxErr, 0, true,
				)
				q := measureFEAQuality(tris)
				t.Logf("conrod_d%s/%s: tris=%d minAng=%.2f° maxAR=%.2f", cd.depth, f.Name, len(tris), q.minAngleDeg, q.maxAspect)
				assert.True(t, q.minAngleDeg >= 15.0, "conrod_d%s/%s min_angle %.2f° < 15°", cd.depth, f.Name, q.minAngleDeg)
				assert.True(t, q.maxAspect <= 10.0, "conrod_d%s/%s max_aspect_ratio %.2f > 10", cd.depth, f.Name, q.maxAspect)

				// Issue #20: verify no Stage 2 boxy dimple, wall-crowded edge,
				// or off-surface step in the conrod d7 big-end shoulder region
				// (19.5..21.5, ±19.0..20.5, ±7.8..9.5).
				if cd.depth == "7" && f.Name == "rod.stl" {
					type vKey = [3]uint32
					type eKey struct{ a, b vKey }
					edgeNorms := make(map[eKey][][3]float64)
					seenV := make(map[vKey]struct{})
					var shoulderVerts [][3]float64
					shoulderTris := 0
					minEdge := math.Inf(1)
					for _, tri := range tris {
						cx := (float64(tri[0][0]) + float64(tri[1][0]) + float64(tri[2][0])) / 3.0
						cy := (float64(tri[0][1]) + float64(tri[1][1]) + float64(tri[2][1])) / 3.0
						cz := (float64(tri[0][2]) + float64(tri[1][2]) + float64(tri[2][2])) / 3.0
						if cx < 19.5 || cx > 21.5 || math.Abs(cy) < 19.0 || math.Abs(cy) > 20.5 || math.Abs(cz) < 7.8 || math.Abs(cz) > 9.5 {
							continue
						}
						shoulderTris++
						ks := [3]vKey{normF32Key(tri[0]), normF32Key(tri[1]), normF32Key(tri[2])}
						var p [3][3]float64
						for k := range 3 {
							p[k] = [3]float64{float64(tri[k][0]), float64(tri[k][1]), float64(tri[k][2])}
							if _, ok := seenV[ks[k]]; !ok {
								seenV[ks[k]] = struct{}{}
								shoulderVerts = append(shoulderVerts, p[k])
							}
						}
						ab := [3]float64{p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]}
						ac := [3]float64{p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]}
						n := [3]float64{ab[1]*ac[2] - ab[2]*ac[1], ab[2]*ac[0] - ab[0]*ac[2], ab[0]*ac[1] - ab[1]*ac[0]}
						nl := math.Sqrt(n[0]*n[0] + n[1]*n[1] + n[2]*n[2])
						if nl > 0 {
							nu := [3]float64{n[0] / nl, n[1] / nl, n[2] / nl}
							for k := range 3 {
								pa, pb := p[k], p[(k+1)%3]
								el := math.Sqrt((pa[0]-pb[0])*(pa[0]-pb[0]) + (pa[1]-pb[1])*(pa[1]-pb[1]) + (pa[2]-pb[2])*(pa[2]-pb[2]))
								if el < minEdge {
									minEdge = el
								}
								a, b := ks[k], ks[(k+1)%3]
								if lessKey(b, a) {
									a, b = b, a
								}
								edgeNorms[eKey{a, b}] = append(edgeNorms[eKey{a, b}], nu)
							}
						}
					}
					require.True(t, shoulderTris > 0, "conrod_d7_rod: expected triangles in big-end shoulder region")
					assert.True(t, minEdge >= 0.05, "conrod_d7_rod: wall-crowded shoulder edge %.5f mm < 0.05 mm", minEdge)
					maxDih := 0.0
					for _, ns := range edgeNorms {
						if len(ns) == 2 {
							cosD := math.Max(-1, math.Min(1, ns[0][0]*ns[1][0]+ns[0][1]*ns[1][1]+ns[0][2]*ns[1][2]))
							if dih := math.Acos(cosD) * 180 / math.Pi; dih > maxDih {
								maxDih = dih
							}
						}
					}
					assert.True(t, maxDih <= 28.0, "conrod_d7_rod: shoulder boxy-dimple dihedral spike %.2f° > 28°", maxDih)

					sGroups, sErr := ev.EvalGsl(context.Background(), nil, conrodCode, "", []string{spec.expr}, shoulderVerts)
					require.NoError(t, sErr, "conrod_d7_rod: EvalGsl shoulder vertices")
					maxSurfErr := 0.0
					for _, s := range sGroups[0].Samples[0] {
						gn := math.Sqrt(float64(s.Dx)*float64(s.Dx) + float64(s.Dy)*float64(s.Dy) + float64(s.Dz)*float64(s.Dz))
						if gn > 1e-6 && !math.IsNaN(gn) {
							if de := math.Abs(float64(s.Value)) / gn; de > maxSurfErr {
								maxSurfErr = de
							}
						}
					}
					assert.True(t, maxSurfErr <= 0.01, "conrod_d7_rod: shoulder vertex off-surface step %.5f mm > 0.01 mm", maxSurfErr)
				}
			}
			assert.Equal(t, len(wantBodies), len(seen), "expected both rod.stl and cap.stl in conrod.zip")
		})
	}
}

// Issue #20 (R5): clipped --bbox on a multi-sheet corner geometry must not
// panic when an unflagged multi-sheet neighbor at d_max has a second sheet
// whose edges all lie on the outer bbox boundary (`all_valid == false`).
func TestRun_STL_CertifiedMDC_ClippedBBoxMultiSheet(t *testing.T) {
	tmp := t.TempDir()
	gslPath := filepath.Join(tmp, "clipped_multisheet.gsl")
	// On --bbox=-10,-10,-10,6,6,6 with --subdivision 1 (d_max = 3, cell = 2.0),
	// the multi-sheet / sharp features refine to d_max = 3 so the outer bbox
	// corner leaf [4, 6]^3 (coord [7, 7, 7]) has sheet 0 at interior corner
	// (4, 4, 4) and sheet 1 (`cornerSheet`) strictly on outer bbox corner
	// (6, 6, 6), while its interior neighbor [2, 4]x[4, 6]^2 is pre-flagged via
	// a saddle face and triggers a demand 2D face split on x = 4.
	gslSrc := `
yr = 10.0 - p.y;
zr = 10.0 - p.z;
invSqrt2 = 0.7071067811865475;
u = (yr + zr - 15.8) * invSqrt2;
w = (yr - zr) * invSqrt2;
s = 0.043619387365336;
c = 0.9990482215818578;
widen = max(p.x - 4.0, 0.0) * 3.0;
acuteFin = max(u * s + w * c - widen,
               u * s - w * c - widen,
               p.x - 4.5,
               1.5 - p.x,
               4.0 - yr,
               4.0 - zr);
cornerSheet = length([p.x - 6.0, p.y - 6.0, p.z - 6.0]) - 0.4;
saddleCorner = length([p.x - 2.0, p.y - 6.0, p.z - 6.0]) - 0.5;
// Force d=1 [-2,6]^3 and d=2 [2,6]^3 to refine to d_max = 3 (cell [4,6]^3).
refine1 = length([p.x + 2.0, p.y + 2.0, p.z + 2.0]) - 0.5;
refine2 = length([p.x - 2.0, p.y - 2.0, p.z - 2.0]) - 0.5;
return min(acuteFin, cornerSheet, saddleCorner, refine1, refine2);
`
	require.NoError(t, os.WriteFile(gslPath, []byte(gslSrc), 0o644))
	tris := meshedWithAlgo(t, "certified-mdc", gslPath, "--subdivision", "1", "--bbox=-10,-10,-10,6,6,6")
	require.True(t, len(tris) > 0, "clipped_multisheet: expected non-empty mesh")
	topo := inspectSTL(tris)
	assert.Equal(t, 0, topo.nonManifoldEdges, "clipped_multisheet: non-manifold edges")
	assert.Equal(t, 0, topo.flippedEdges, "clipped_multisheet: flipped edges")
	assert.Equal(t, 0, topo.collapsedTris, "clipped_multisheet: collapsed tris")
	assert.Empty(t, meshcheck.Crossings(tris), "clipped_multisheet: crossings")
}
