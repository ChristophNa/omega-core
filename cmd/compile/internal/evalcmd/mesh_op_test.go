package evalcmd_test

import (
	"math"
	"os"
	"path/filepath"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/require"
)

// mesh writes the part, with defs applied, as a .glb at out, and answers with the box it meshed over and what each
// body's triangles say: closed, and the volume of the ball at the radius the defs set.
func TestMesh_WritesAGLBAndReportsItsBodies(t *testing.T) {
	out := filepath.Join(t.TempDir(), "parts", "ball.glb")
	r, code := ask(t, document(t, ball), map[string]any{"op": "mesh", "out": out, "defs": "r = 5.0;", "subdivision": 6, "algorithm": "mdc"})
	require.Equal(t, 0, code, r)
	assert.Equal(t, out, r["out"])

	region := r["region"].([]any)
	require.Len(t, region, 6)
	assert.True(t, number(t, region[0]) < -5 && number(t, region[3]) > 5, "the region %v holds the ball", region)

	bodies := r["bodies"].([]any)
	require.Len(t, bodies, 1)
	body := bodies[0].(map[string]any)
	assert.Equal(t, "ball", body["name"])
	assert.Equal(t, 1.0, body["index"])
	assert.Equal(t, 0.0, body["openEdges"])
	assert.Equal(t, 0.0, body["nonManifoldEdges"])
	assert.True(t, number(t, body["vertices"]) > 100 && number(t, body["triangles"]) > 100, "%v has a mesh", body)
	exact := 4.0 / 3 * math.Pi * 125
	near(t, exact, body["volumeMm3"], 0.02*exact)

	data, err := os.ReadFile(out)
	require.NoError(t, err)
	require.True(t, len(data) > 20, "a file was written")
	assert.Equal(t, "glTF", string(data[0:4]))
}

// A region named is the region meshed, and each return is a body.
func TestMesh_RegionAndBodies(t *testing.T) {
	doc := "@scene(40)\nball = length(p - [8, 0, 0]) - 5;\nblk = box([-14, -4, -4], [-4, 4, 4]);\nreturn ball, blk;\n"
	out := filepath.Join(t.TempDir(), "two.glb")
	r, code := ask(t, document(t, doc), map[string]any{"op": "mesh", "out": out, "subdivision": 6,
		"region": []float64{-20, -20, -20, 20, 20, 20}, "algorithm": "mdc"})
	require.Equal(t, 0, code, r)
	assert.Equal(t, []any{-20.0, -20.0, -20.0, 20.0, 20.0, 20.0}, r["region"])
	bodies := r["bodies"].([]any)
	require.Len(t, bodies, 2)
	assert.Equal(t, "ball", bodies[0].(map[string]any)["name"])
	assert.Equal(t, "blk", bodies[1].(map[string]any)["name"])
	assert.Equal(t, 2.0, bodies[1].(map[string]any)["index"])
}

// mesh writes a file, so it names one; a subdivision or an algorithm the mesher does not have is a malformed
// request, not a failed one.
func TestMesh_MalformedRequests(t *testing.T) {
	source := document(t, ball)
	out := filepath.Join(t.TempDir(), "ball.glb")
	for _, c := range []struct {
		req  map[string]any
		says string
	}{
		{map[string]any{"op": "mesh"}, "names out"},
		{map[string]any{"op": "mesh", "out": out, "subdivision": -1}, "subdivision"},
		{map[string]any{"op": "mesh", "out": out, "algorithm": "guess"}, "algorithm"},
		{map[string]any{"op": "mesh", "out": out, "region": []float64{0, 0, 0, -1, 1, 1}}, "max must exceed its min"},
		{map[string]any{"op": "mesh", "out": out, "expr": "ball"}, "expr"},
	} {
		r, code := ask(t, source, c.req)
		assert.Equal(t, 2, code, "%v: %v", c.req, r)
		assert.Equal(t, false, r["ok"])
		msg, _ := r["error"].(string)
		assert.Contains(t, msg, c.says)
	}
	_, err := os.Stat(out)
	assert.True(t, os.IsNotExist(err), "no file from a malformed request")
}

// TestMesh_WritesAGLBAndReportsItsBodies with the folds repaired (mdc-repair).
func TestMesh_WritesAGLBAndReportsItsBodies_MDCRepair(t *testing.T) {
	out := filepath.Join(t.TempDir(), "parts", "ball.glb")
	r, code := ask(t, document(t, ball), map[string]any{"op": "mesh", "out": out, "defs": "r = 5.0;", "subdivision": 6, "algorithm": "mdc-repair"})
	require.Equal(t, 0, code, r)
	assert.Equal(t, out, r["out"])

	region := r["region"].([]any)
	require.Len(t, region, 6)
	assert.True(t, number(t, region[0]) < -5 && number(t, region[3]) > 5, "the region %v holds the ball", region)

	bodies := r["bodies"].([]any)
	require.Len(t, bodies, 1)
	body := bodies[0].(map[string]any)
	assert.Equal(t, "ball", body["name"])
	assert.Equal(t, 1.0, body["index"])
	assert.Equal(t, 0.0, body["openEdges"])
	assert.Equal(t, 0.0, body["nonManifoldEdges"])
	assert.True(t, number(t, body["vertices"]) > 100 && number(t, body["triangles"]) > 100, "%v has a mesh", body)
	exact := 4.0 / 3 * math.Pi * 125
	near(t, exact, body["volumeMm3"], 0.02*exact)

	data, err := os.ReadFile(out)
	require.NoError(t, err)
	require.True(t, len(data) > 20, "a file was written")
	assert.Equal(t, "glTF", string(data[0:4]))
}

// TestMesh_WritesAGLBAndReportsItsBodies with the Quality-Guarded Simplex Mesher (simplex).
func TestMesh_WritesAGLBAndReportsItsBodies_Simplex(t *testing.T) {
	out := filepath.Join(t.TempDir(), "parts", "ball.glb")
	r, code := ask(t, document(t, ball), map[string]any{"op": "mesh", "out": out, "defs": "r = 5.0;", "subdivision": 5, "algorithm": "simplex"})
	require.Equal(t, 0, code, r)
	assert.Equal(t, out, r["out"])

	region := r["region"].([]any)
	require.Len(t, region, 6)
	assert.True(t, number(t, region[0]) < -5 && number(t, region[3]) > 5, "the region %v holds the ball", region)

	bodies := r["bodies"].([]any)
	require.Len(t, bodies, 1)
	body := bodies[0].(map[string]any)
	assert.Equal(t, "ball", body["name"])
	assert.Equal(t, 1.0, body["index"])
	assert.Equal(t, 0.0, body["openEdges"])
	assert.Equal(t, 0.0, body["nonManifoldEdges"])
	assert.True(t, number(t, body["vertices"]) > 100 && number(t, body["triangles"]) > 100, "%v has a mesh", body)
	exact := 4.0 / 3 * math.Pi * 125
	near(t, exact, body["volumeMm3"], 0.02*exact)

	data, err := os.ReadFile(out)
	require.NoError(t, err)
	require.True(t, len(data) > 20, "a file was written")
	assert.Equal(t, "glTF", string(data[0:4]))

	// Disabling decimation via simplifyTolerance: 0 returns raw simplex output
	// with significantly more triangles than default auto decimation.
	outRaw := filepath.Join(t.TempDir(), "parts", "ball_raw.glb")
	rRaw, code := ask(t, document(t, ball), map[string]any{"op": "mesh", "out": outRaw, "defs": "r = 5.0;", "subdivision": 5, "algorithm": "simplex", "simplifyTolerance": 0.0})
	require.Equal(t, 0, code, rRaw)
	rawBody := rRaw["bodies"].([]any)[0].(map[string]any)
	assert.True(t, number(t, rawBody["triangles"]) > number(t, body["triangles"]),
		"raw simplex (%v tris) should have more triangles than decimated (%v tris)", rawBody["triangles"], body["triangles"])

	// Negative simplifyTolerance is malformed.
	rBad, code := ask(t, document(t, ball), map[string]any{"op": "mesh", "out": outRaw, "subdivision": 4, "simplifyTolerance": -0.1})
	assert.Equal(t, 2, code, rBad)
	assert.Equal(t, false, rBad["ok"])
}

// TestMesh_WritesAGLBAndReportsItsBodies with Adaptive Isotropic Certified MDC (default algorithm)
// and Stage 3 remeshing options.
func TestMesh_WritesAGLBAndReportsItsBodies_CertifiedMDC(t *testing.T) {
	// Default (omitted algorithm) uses certified-mdc with Stage 3 remeshing.
	out := filepath.Join(t.TempDir(), "parts", "ball.glb")
	r, code := ask(t, document(t, ball), map[string]any{"op": "mesh", "out": out, "defs": "r = 5.0;", "subdivision": 5})
	require.Equal(t, 0, code, r)
	assert.Equal(t, out, r["out"])

	bodies := r["bodies"].([]any)
	require.Len(t, bodies, 1)
	body := bodies[0].(map[string]any)
	assert.Equal(t, "ball", body["name"])
	assert.Equal(t, 1.0, body["index"])
	assert.Equal(t, 0.0, body["openEdges"])
	assert.Equal(t, 0.0, body["nonManifoldEdges"])
	assert.True(t, number(t, body["vertices"]) > 50 && number(t, body["triangles"]) > 50, "%v has a mesh", body)
	exact := 4.0 / 3 * math.Pi * 125
	near(t, exact, body["volumeMm3"], 0.02*exact)

	data, err := os.ReadFile(out)
	require.NoError(t, err)
	require.True(t, len(data) > 20, "a file was written")
	assert.Equal(t, "glTF", string(data[0:4]))

	// Explicit remeshIterations: 0 disables Stage 3 to inspect the raw Stage 1+2 mesh.
	outRaw := filepath.Join(t.TempDir(), "parts", "ball_raw.glb")
	rRaw, code := ask(t, document(t, ball), map[string]any{
		"op": "mesh", "out": outRaw, "defs": "r = 5.0;", "subdivision": 5,
		"algorithm": "certified-mdc", "remeshIterations": 0,
	})
	require.Equal(t, 0, code, rRaw)
	rawBody := rRaw["bodies"].([]any)[0].(map[string]any)
	assert.Equal(t, 0.0, rawBody["openEdges"])
	assert.Equal(t, 0.0, rawBody["nonManifoldEdges"])
	near(t, exact, rawBody["volumeMm3"], 0.02*exact)
	assert.True(t, number(t, rawBody["triangles"]) != number(t, body["triangles"]),
		"expected remeshIterations=0 to produce a distinct mesh from default Stage 3: raw=%v default=%v",
		rawBody["triangles"], body["triangles"])

	// Explicit Stage 3 remesh knobs (creaseAngleDeg, targetEdgeLength, remeshAdaptive).
	outTuned := filepath.Join(t.TempDir(), "parts", "ball_tuned.glb")
	rTuned, code := ask(t, document(t, ball), map[string]any{
		"op": "mesh", "out": outTuned, "defs": "r = 5.0;", "subdivision": 5,
		"remeshIterations": 3, "creaseAngleDeg": 35.0, "targetEdgeLength": 0.8, "remeshAdaptive": false,
	})
	require.Equal(t, 0, code, rTuned)
	tunedBody := rTuned["bodies"].([]any)[0].(map[string]any)
	assert.Equal(t, 0.0, tunedBody["openEdges"])
	assert.Equal(t, 0.0, tunedBody["nonManifoldEdges"])
	near(t, exact, tunedBody["volumeMm3"], 0.02*exact)
	assert.True(t, number(t, tunedBody["triangles"]) != number(t, body["triangles"]),
		"expected explicit targetEdgeLength=0.8 to produce a distinct mesh from default Stage 3: tuned=%v default=%v",
		tunedBody["triangles"], body["triangles"])
	assert.True(t, number(t, tunedBody["triangles"]) != number(t, rawBody["triangles"]),
		"expected tuned Stage 3 mesh to differ from raw Stage 1+2: tuned=%v raw=%v",
		tunedBody["triangles"], rawBody["triangles"])

	// Malformed Stage 3 remesh options are rejected with exit code 2.
	for _, badReq := range []map[string]any{
		{"op": "mesh", "out": outRaw, "subdivision": 4, "remeshIterations": -1},
		{"op": "mesh", "out": outRaw, "subdivision": 4, "creaseAngleDeg": 0.0},
		{"op": "mesh", "out": outRaw, "subdivision": 4, "creaseAngleDeg": 181.0},
		{"op": "mesh", "out": outRaw, "subdivision": 4, "targetEdgeLength": -0.5},
	} {
		rBad, badCode := ask(t, document(t, ball), badReq)
		assert.Equal(t, 2, badCode, "%v: %v", badReq, rBad)
		assert.Equal(t, false, rBad["ok"])
	}
}
