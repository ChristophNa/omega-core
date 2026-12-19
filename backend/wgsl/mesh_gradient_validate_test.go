package wgsl_test

import (
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/assembler"
	"github.com/Gradient-Control-Laboratories/omega-core/backend/wgsl"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/source"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/require"
)

// TestValidateFragment_MeshSdf: previews that read an imported mesh inside a
// larger expression are WGSL naga accepts. A helper function (a remap's, an
// exact blend's) keeps only the lets its return reads, so a mesh sample or
// gradient that bound lets of its own lost them there; both are inline. The
// derivative of an exact blend selects between a clamp bound's scalar tangent
// and a vector one, which WGSL's select only takes once the scalar is
// splatted.
func TestValidateFragment_MeshSdf(t *testing.T) {
	for name, src := range map[string]string{
		"remapped sample in an expression": `
s = 2;
return remap(2 * bvhSdf(0) + length(p), p - [0, 0, s]);
`,
		"meshes in an exact blend": `
ring = remap(bvhSdf(0), p - [0, 0, 2]);
boss = max(length(p.yz) - 4, abs(p.x - 20) - 14);
return min(unionRoundExact(ring, boss, 3), unionRoundExact(vdbSdf(1), length(p) - 5, 1));
`,
		"design velocity and gradients": `
s = 2;
ring = remap(bvhSdf(0), p - [0, 0, s]);
boss = max(length(p.yz) - 4, abs(p.x - 20) - 14);
body = min(ring, boss);
velocity = -body.d(s) / length(body.dp);
normals = dot(bvhSdfGradient(0), vdbSdfGradient(1));
return body + 1e-3 * (velocity + normals);
`,
		"derivatives of exact blends": `
s = 2;
ring = remap(bvhSdf(0), p - [0, 0, s]);
balls = unionRoundExact(length(p - [1, 0, 0]) - 2, length(p + [1, 0, 0]) - 2, 1);
fillet = unionRoundExact(ring, length(p) - 5, 1);
edge = edgeDistance(vdbSdf(1), length(p) - 5, 4);
return fillet + 1e-3 * (balls.dp.x + fillet.dp.y + fillet.d(s) + edge.d(s));
`,
	} {
		t.Run(name, func(t *testing.T) {
			asmRes, err := assembler.Assemble([]string{src}, assembler.SourceManager(&source.MockManager{}))
			require.NoError(t, err)
			res, err := wgsl.Render(src, asmRes.Program)
			require.NoError(t, err)
			if err := wgsl.ValidateFragment(res.WGSL); err != nil {
				t.Fatalf("naga rejects the preview: %v\n%s", err, res.WGSL)
			}
		})
	}
}
