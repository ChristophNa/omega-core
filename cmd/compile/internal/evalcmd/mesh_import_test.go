package evalcmd_test

import (
	"math"
	"os"
	"path/filepath"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/require"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/stlbox"
)

// A document beside the box STL it imports: 20 x 10 x 6 mm about the origin.
func boxDocument(t *testing.T, text string) string {
	t.Helper()
	dir := t.TempDir()
	stlbox.Write(t, dir, "box.stl", [3]float64{-10, -5, -3}, [3]float64{10, 5, 3})
	path := filepath.Join(dir, "part.gsl")
	require.NoError(t, os.WriteFile(path, []byte(text), 0644))
	return path
}

// gsl eval reads the meshes a document imports from its folder: bvhSdf is the exact distance to the box, and its
// volume is the box's.
func TestImportedMesh_EvalAndVolume(t *testing.T) {
	source := boxDocument(t, "@scene(30)\nimportMesh 0 \"box.stl\";\nbody = bvhSdf(0);\nreturn body;\n")
	r, code := ask(t, source, map[string]any{"op": "eval", "exprs": []string{"body"},
		"points": [][3]float64{{0, 0, 0}, {0, 0, 10}, {13, 0, 0}}})
	require.Equal(t, 0, code, r)
	values := r["groups"].([]any)[0].(map[string]any)["values"].([]any)[0].([]any) // component 0, by point
	near(t, -3, values[0], 1e-4)
	near(t, 7, values[1], 1e-4)
	near(t, 3, values[2], 1e-4)

	// bounds fits the box on a grid, padded by up to a cell. (volume brackets it too, but its interval bounds
	// through the BVH oracle are loose and slow: seconds, not milliseconds.)
	r, code = ask(t, source, map[string]any{"op": "bounds"})
	require.Equal(t, 0, code, r)
	require.Equal(t, true, r["found"], r)
	cell := r["cellSize"].([]any)
	for k, want := range []float64{-10, -5, -3} {
		got := number(t, r["bboxMin"].([]any)[k])
		assert.True(t, got <= want && want-got <= 2*number(t, cell[k]), "min %d is %g, want %g", k, got, want)
		got = number(t, r["bboxMax"].([]any)[k])
		assert.True(t, got >= -want && got+want <= 2*number(t, cell[k]), "max %d is %g, want %g", k, got, -want)
	}
}

// vdbSdf reads the same box through its level set: exact near the surface, clamped to the band beyond it.
func TestImportedMesh_VdbSdf(t *testing.T) {
	source := boxDocument(t, "@scene(30)\nbody = vdbSdf(importMesh \"box.stl\");\nreturn body;\n")
	r, code := ask(t, source, map[string]any{"op": "eval", "exprs": []string{"body"},
		"points": [][3]float64{{10.05, 0, 0}, {0, 0, 0}}})
	require.Equal(t, 0, code, r)
	values := r["groups"].([]any)[0].(map[string]any)["values"].([]any)[0].([]any) // component 0, by point
	near(t, 0.05, values[0], 0.02)
	assert.True(t, number(t, values[1]) < 0, "the centre is inside: %v", values[1])
}

// A mesh placed by a slider differentiates through the placement: .dp is the mesh's gradient at the placed point
// and .d(s) its design velocity, off the box's face and off its edge. An exact blend reads the mesh's gradient,
// so the blend's own gradient, the one fidget's mesher reads to place vertices, needs the mesh's Hessian; it
// matches a finite difference of the blend's values, and so does the blend's .dp.
func TestImportedMesh_Derivatives(t *testing.T) {
	source := boxDocument(t, "@scene(40)\nimportMesh 0 \"box.stl\";\n@range(0, 4) s = 2.0;\n"+
		"body = remap(bvhSdf(0), p - [s, 0, 0]);\n"+
		"fillet = unionRoundExact(body, length(p - [12, 0, 7]) - 3, 3);\nreturn fillet;\n")
	r, code := ask(t, source, map[string]any{"op": "eval", "exprs": []string{"body.dp", "body.d(s)"},
		"points": [][3]float64{{15, 0, 0}, {14, 7, 0}}})
	require.Equal(t, 0, code, r)
	groups := r["groups"].([]any)
	component := func(group, comp, point int) any {
		return groups[group].(map[string]any)["values"].([]any)[comp].([]any)[point]
	}
	diagonal := 1 / math.Sqrt2
	for point, want := range [][4]float64{{1, 0, 0, -1}, {diagonal, diagonal, 0, -diagonal}} {
		for k := 0; k < 3; k++ {
			near(t, want[k], component(0, k, point), 1e-5)
		}
		near(t, want[3], component(1, 0, point), 1e-5)
	}

	// Where the blend's normal turns with the box's: the second point was off by 0.2 when the gradient leaves
	// gave no derivative of their own.
	const h = 1e-2
	for _, at := range [][3]float64{{13.5, 0.5, 4.2}, {11, 1, 4.5}} {
		points := [][3]float64{at}
		for k := 0; k < 3; k++ {
			ahead, behind := at, at
			ahead[k] += h
			behind[k] -= h
			points = append(points, ahead, behind)
		}
		r, code := ask(t, source, map[string]any{"op": "eval", "exprs": []string{"fillet", "fillet.dp"}, "points": points})
		require.Equal(t, 0, code, r)
		fillet := r["groups"].([]any)[0].(map[string]any)
		values := fillet["values"].([]any)[0].([]any)
		gradient := fillet["gradients"].([]any)[0].([]any)[0].([]any)
		dp := r["groups"].([]any)[1].(map[string]any)["values"].([]any)
		for k := 0; k < 3; k++ {
			fd := (number(t, values[1+2*k]) - number(t, values[2+2*k])) / (2 * h)
			near(t, fd, gradient[k], 2e-3)
			near(t, fd, dp[k].([]any)[0], 2e-3)
		}
	}
}
