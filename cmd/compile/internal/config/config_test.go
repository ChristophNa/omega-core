package config_test

import (
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/cmd/compile/internal/config"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/require"
)

func TestParseFlags_Defaults(t *testing.T) {
	cfg, err := config.ParseFlags([]string{"foo.gsl"})
	require.NoError(t, err)

	assert.Equal(t, config.TargetWGSL, cfg.Target)
	assert.Equal(t, []string{"foo.gsl"}, cfg.Sources)
	assert.Equal(t, false, cfg.IsStdin)
	assert.Equal(t, "foo.wgsl", cfg.ResolveOutputPath())
	assert.Equal(t, "foo.json", cfg.ResolveMetaPath())
	assert.Equal(t, false, cfg.NoMeta)
	assert.Equal(t, 9, cfg.Subdivision)
	assert.Equal(t, "certified-mdc", cfg.Algo)
	assert.Equal(t, false, cfg.HasSimplifyTol)
	assert.Equal(t, 5, cfg.RemeshIterations)
	assert.Equal(t, false, cfg.HasRemeshIterations)
	assert.Equal(t, 30.0, cfg.CreaseAngle)
	assert.Equal(t, false, cfg.HasCreaseAngle)
	assert.Equal(t, 0.0, cfg.TargetEdgeLength)
	assert.Equal(t, false, cfg.HasTargetEdgeLength)
	assert.Equal(t, false, cfg.RemeshAdaptive)
	assert.Equal(t, false, cfg.HasRemeshAdaptive)
	assert.Equal(t, 0.0, cfg.Time)
	assert.Equal(t, 1, cfg.OptLevel)
	assert.Equal(t, false, cfg.Standalone)
	assert.Equal(t, false, cfg.Verbose)
	assert.Equal(t, false, cfg.Help)
}

func TestParseFlags_Stdin(t *testing.T) {
	cfg, err := config.ParseFlags([]string{})
	require.NoError(t, err)

	assert.Equal(t, true, cfg.IsStdin)
	assert.Empty(t, cfg.Sources)
	assert.Equal(t, "-", cfg.ResolveOutputPath())
	// Auto meta emission is suppressed when streaming to stdout
	assert.Equal(t, "", cfg.ResolveMetaPath())
}

func TestParseFlags_Targets(t *testing.T) {
	tests := []struct {
		target   string
		expected config.Target
		ext      string
	}{
		{"wgsl", config.TargetWGSL, "model.wgsl"},
		{"stl", config.TargetSTL, "model.stl"},
		{"tape", config.TargetTape, "model.tape"},
		{"audio", config.TargetAudio, "model.js"},
		{"ast", config.TargetAST, "model.ast.json"},
	}

	for _, tt := range tests {
		t.Run(tt.target, func(t *testing.T) {
			cfg, err := config.ParseFlags([]string{"-t", tt.target, "model.gsl"})
			require.NoError(t, err)
			assert.Equal(t, tt.expected, cfg.Target)
			assert.Equal(t, tt.ext, cfg.ResolveOutputPath())
		})
	}
}

func TestParseFlags_InvalidTarget(t *testing.T) {
	_, err := config.ParseFlags([]string{"-t", "invalid", "foo.gsl"})
	require.Error(t, err)
	assert.Contains(t, err.Error(), "unsupported target")
}

func TestParseFlags_ExplicitOutput(t *testing.T) {
	cfg, err := config.ParseFlags([]string{"-o", "out/custom.shader", "model.gsl"})
	require.NoError(t, err)
	assert.Equal(t, "out/custom.shader", cfg.ResolveOutputPath())
	assert.Equal(t, "out/custom.json", cfg.ResolveMetaPath())
}

func TestParseFlags_StdoutOutput(t *testing.T) {
	cfg, err := config.ParseFlags([]string{"-o", "-", "model.gsl"})
	require.NoError(t, err)
	assert.Equal(t, "-", cfg.ResolveOutputPath())
	assert.Equal(t, "", cfg.ResolveMetaPath())
}

func TestParseFlags_ExplicitMeta(t *testing.T) {
	cfg, err := config.ParseFlags([]string{"-o", "-", "-m", "custom_meta.json", "model.gsl"})
	require.NoError(t, err)
	assert.Equal(t, "-", cfg.ResolveOutputPath())
	assert.Equal(t, "custom_meta.json", cfg.ResolveMetaPath())
}

func TestParseFlags_NoMeta(t *testing.T) {
	cfg, err := config.ParseFlags([]string{"--no-meta", "model.gsl"})
	require.NoError(t, err)
	assert.Equal(t, true, cfg.NoMeta)
	assert.Equal(t, "", cfg.ResolveMetaPath())
}

func TestParseFlags_SourcePaths(t *testing.T) {
	cfg, err := config.ParseFlags([]string{"-I", "/lib/pkg1", "-I", "/lib/pkg2", "model.gsl"})
	require.NoError(t, err)
	assert.Equal(t, []string{"/lib/pkg1", "/lib/pkg2"}, cfg.SourcePaths)
}

func TestParseFlags_MeshingOptions(t *testing.T) {
	cfg, err := config.ParseFlags([]string{
		"--subdivision", "6",
		"--bbox", "-10,-20,-30,10,20,30",
		"--algo", "mdc",
		"--time", "2.5",
		"model.gsl",
	})
	require.NoError(t, err)
	assert.Equal(t, 6, cfg.Subdivision)
	assert.Equal(t, [6]float32{-10, -20, -30, 10, 20, 30}, cfg.Bbox)
	assert.Equal(t, true, cfg.HasBbox)
	assert.Equal(t, "mdc", cfg.Algo)
	assert.Equal(t, 2.5, cfg.Time)
}

func TestParseFlags_AlgoValidation(t *testing.T) {
	for _, algo := range []string{"mdc-repair", "mdc", "marching-cubes", "simplex", "certified-mdc"} {
		t.Run(algo, func(t *testing.T) {
			cfg, err := config.ParseFlags([]string{"--algo", algo, "model.gsl"})
			require.NoError(t, err)
			assert.Equal(t, algo, cfg.Algo)
		})
	}
	_, err := config.ParseFlags([]string{"--algo", "unknown", "model.gsl"})
	require.Error(t, err)
	assert.Contains(t, err.Error(), "unsupported --algo")
}

func TestParseFlags_SimplifyTol(t *testing.T) {
	cfg, err := config.ParseFlags([]string{"--simplify-tol", "0", "model.gsl"})
	require.NoError(t, err)
	assert.Equal(t, true, cfg.HasSimplifyTol)
	assert.Equal(t, 0.0, cfg.SimplifyTol)

	cfg, err = config.ParseFlags([]string{"--simplify-tol", "0.02", "model.gsl"})
	require.NoError(t, err)
	assert.Equal(t, true, cfg.HasSimplifyTol)
	assert.Equal(t, 0.02, cfg.SimplifyTol)

	_, err = config.ParseFlags([]string{"--simplify-tol", "-0.01", "model.gsl"})
	require.Error(t, err)
	assert.Contains(t, err.Error(), "invalid --simplify-tol")
}

func TestParseFlags_RemeshOptions(t *testing.T) {
	cfg, err := config.ParseFlags([]string{
		"--remesh-iterations", "0",
		"--crease-angle", "45",
		"--target-edge-length", "1.25",
		"--remesh-adaptive",
		"model.gsl",
	})
	require.NoError(t, err)
	assert.Equal(t, true, cfg.HasRemeshIterations)
	assert.Equal(t, 0, cfg.RemeshIterations)
	assert.Equal(t, true, cfg.HasCreaseAngle)
	assert.Equal(t, 45.0, cfg.CreaseAngle)
	assert.Equal(t, true, cfg.HasTargetEdgeLength)
	assert.Equal(t, 1.25, cfg.TargetEdgeLength)
	assert.Equal(t, true, cfg.HasRemeshAdaptive)
	assert.Equal(t, true, cfg.RemeshAdaptive)

	for _, tc := range []struct {
		args []string
		want string
	}{
		{[]string{"--remesh-iterations", "-1", "model.gsl"}, "invalid --remesh-iterations"},
		{[]string{"--crease-angle", "0", "model.gsl"}, "invalid --crease-angle"},
		{[]string{"--crease-angle", "181", "model.gsl"}, "invalid --crease-angle"},
		{[]string{"--target-edge-length", "-0.5", "model.gsl"}, "invalid --target-edge-length"},
	} {
		_, err := config.ParseFlags(tc.args)
		require.Error(t, err)
		assert.Contains(t, err.Error(), tc.want)
	}
}

func TestParseFlags_InvalidBbox(t *testing.T) {
	// Not enough components
	_, err := config.ParseFlags([]string{"--bbox", "-10,10", "model.gsl"})
	require.Error(t, err)

	// Min > Max
	_, err = config.ParseFlags([]string{"--bbox", "10,0,0,0,0,0", "model.gsl"})
	require.Error(t, err)
}

func TestParseFlags_FlagsAndOptions(t *testing.T) {
	cfg, err := config.ParseFlags([]string{
		"-O", "0",
		"--standalone",
		"-v",
		"a.gsl", "b.gsl",
	})
	require.NoError(t, err)
	assert.Equal(t, 0, cfg.OptLevel)
	assert.Equal(t, true, cfg.Standalone)
	assert.Equal(t, true, cfg.Verbose)
	assert.Equal(t, []string{"a.gsl", "b.gsl"}, cfg.Sources)
}

func TestParseFlags_Help(t *testing.T) {
	cfg, err := config.ParseFlags([]string{"--help"})
	require.NoError(t, err)
	assert.Equal(t, true, cfg.Help)
}
