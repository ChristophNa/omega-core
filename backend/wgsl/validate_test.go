package wgsl_test

import (
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/assembler"
	"github.com/Gradient-Control-Laboratories/omega-core/backend/wgsl"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/source"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/require"
)

func TestValidate_StandaloneWGSL(t *testing.T) {
	valid := `
fn add(a: f32, b: f32) -> f32 {
    return a + b;
}
`
	assert.NoError(t, wgsl.Validate(valid))

	// Syntax error
	assert.Error(t, wgsl.Validate("fn broken( {"))

	// Type error (indexing into f32, matching the matrix_swapRows regression)
	assert.Error(t, wgsl.Validate("fn bad(m: vec4<f32>) -> f32 { return m[0].x; }"))
}

func TestValidateFragment_CompiledGSL(t *testing.T) {
	src := `
import "matrix";
import "vector";

m = [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [10, 0, 0, 1]];
return sphere(vector.multiplyPoint(matrix.inverse(m), p), 5);
`
	asmRes, err := assembler.Assemble([]string{src}, assembler.SourceManager(&source.MockManager{}))
	require.NoError(t, err)

	res, err := wgsl.Render(src, asmRes.Program)
	require.NoError(t, err)
	assert.NoError(t, wgsl.ValidateFragment(res.WGSL))

	// Invalid fragment is rejected.
	badFragment := `
fn sdShape(p: vec3<f32>, time: f32) -> gsl_shape {
    let m = vec4<f32>(1.0);
    return gsl_shape(m[0].x, 1u);
}
`
	assert.Error(t, wgsl.ValidateFragment(badFragment))
}
