package cli_test

import (
	"bytes"
	"context"
	"strings"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/cmd/gsl/internal/cli"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/require"
)

// An installation without serve, as the wheel is, leaves serve out of the usage, and gsl serve says to use gsl
// viewer rather than how to build the toolchain.
func TestRun_NoServe(t *testing.T) {
	binDir := t.TempDir()
	createMockTool(t, binDir, "compile", `echo "MOCK_COMPILE:$@"`)
	t.Setenv("PATH", t.TempDir())

	for _, args := range [][]string{nil, {"help"}, {"--help"}} {
		var stdout, stderr bytes.Buffer
		require.NoError(t, cli.Run(context.Background(), binDir, args, nil, &stdout, &stderr))
		assert.Contains(t, stdout.String(), "Usage: gsl <command> [arguments]")
		assert.Contains(t, stdout.String(), "viewer")
		assert.False(t, strings.Contains(stdout.String(), "serve "), stdout.String())
	}

	for _, args := range [][]string{{"serve"}, {"serve", "--open"}, {"help", "serve"}} {
		var stdout, stderr bytes.Buffer
		err := cli.Run(context.Background(), binDir, args, nil, &stdout, &stderr)
		require.Error(t, err)
		assert.Contains(t, err.Error(), `"gsl viewer" opens the viewer`)
		assert.False(t, strings.Contains(err.Error(), "build-cli.sh"), err.Error())
	}
}

// An installation with serve lists it.
func TestRun_WithServe(t *testing.T) {
	binDir := t.TempDir()
	createMockTool(t, binDir, "serve", `echo "MOCK_SERVE:$@"`)
	t.Setenv("PATH", t.TempDir())

	var stdout, stderr bytes.Buffer
	require.NoError(t, cli.Run(context.Background(), binDir, nil, nil, &stdout, &stderr))
	assert.Contains(t, stdout.String(), "    serve      launch local HTTP server")
}
