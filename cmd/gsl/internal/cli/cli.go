package cli

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/version"
)

// PrintUsage writes the unified gsl CLI help message to w, listing every command.
func PrintUsage(w io.Writer) {
	printUsage(w, true)
}

// serveLine is serve's line in the usage, which lists it only where the installation has it.
const serveLine = "    serve      launch local HTTP server and interactive WebGPU viewer\n"

// printUsage writes the usage, with serve's line when withServe.
func printUsage(w io.Writer, withServe bool) {
	serve := ""
	if withServe {
		serve = serveLine
	}
	fmt.Fprintf(w, `GSL is a tool for managing and compiling Geometry Shading Language (GSL) source code.

Usage: gsl <command> [arguments]

The commands are:

    compile     compile GSL sources to target outputs
    eval        query a document's field: values, gradients, extrema, proofs, pictures (JSON)
    render      draw GSL sources into a PNG on the CPU (compile -t png)
%s    viewer      open a GSL file, or the examples, in the WebGPU viewer in the browser
    export      write GSL files and the WebGPU viewer as a folder of static web pages
    skill      print the GSL reference for a model: the language and a package index, or packages in full
    fix         refactor GSL source files to current syntax
    help        display help for gsl or a specific subcommand
    version     print the version

Use "gsl help <command>" or "gsl <command> --help" for more information about a command.
`, serve)
}

// hasServe says whether the installation in binDir has serve, in binDir or on PATH. With no binDir there is no
// installation to look at, so it says yes.
func hasServe(binDir string) bool {
	if binDir == "" {
		return true
	}
	_, err := resolveToolBinary(binDir, "serve")
	return err == nil
}

// errNoServe is gsl serve's error where the installation has no serve: the wheel's, whose gsl viewer serves the
// viewer instead.
var errNoServe = errors.New(`this installation has no "gsl serve" (the viewer's development server); "gsl viewer" opens the viewer`)

// MapSubcommand resolves command aliases (e.g. "build" or "c" -> "compile") to the target binary name.
func MapSubcommand(subcmd string) string {
	switch subcmd {
	case "compile", "build", "c":
		return "compile"
	case "serve":
		return "serve"
	case "fix":
		return "fix"
	default:
		return subcmd
	}
}

func isKnownTool(target string) bool {
	switch target {
	case "compile", "serve", "fix":
		return true
	default:
		return false
	}
}

// ResolveExecutableDir returns the directory containing the currently running gsl binary.
func ResolveExecutableDir() string {
	exe, err := os.Executable()
	if err != nil {
		return ""
	}
	if resolved, err := filepath.EvalSymlinks(exe); err == nil {
		exe = resolved
	}
	return filepath.Dir(exe)
}

func resolveToolBinary(binDir, target string) (string, error) {
	binName := target
	if runtime.GOOS == "windows" && filepath.Ext(binName) == "" {
		binName += ".exe"
	}

	if binDir != "" {
		candidate := filepath.Join(binDir, binName)
		if info, err := os.Stat(candidate); err == nil && !info.IsDir() {
			return candidate, nil
		}
	}

	if isKnownTool(target) {
		if path, err := exec.LookPath(binName); err == nil {
			return path, nil
		}
	}

	return "", fmt.Errorf("unknown command or missing tool binary %q (run ./tool/build-cli.sh to build toolchain binaries)", target)
}

// ExitCode extracts the process exit status from err, returning 0 if err is nil and 1 for non-exec errors.
func ExitCode(err error) int {
	if err == nil {
		return 0
	}
	var exitErr *exec.ExitError
	if errors.As(err, &exitErr) {
		return exitErr.ExitCode()
	}
	return 1
}

// Run dispatches the requested gsl subcommand to the corresponding sibling tool binary.
func Run(ctx context.Context, binDir string, args []string, stdin io.Reader, stdout, stderr io.Writer) error {
	if len(args) == 0 {
		printUsage(stdout, hasServe(binDir))
		return nil
	}

	subcmd := args[0]
	switch subcmd {
	case "-h", "-help", "--help":
		printUsage(stdout, hasServe(binDir))
		return nil
	case "version", "-version", "--version":
		fmt.Fprintf(stdout, "gsl %s\n", version.Version)
		return nil
	case "help":
		if len(args) == 1 {
			printUsage(stdout, hasServe(binDir))
			return nil
		}
		target, lead := toolFor(args[1])
		binPath, err := resolveTool(binDir, target)
		if err != nil {
			return err
		}
		return execSubprocess(ctx, binPath, append(lead, "--help"), stdin, stdout, stderr)
	}

	target, lead := toolFor(subcmd)
	binPath, err := resolveTool(binDir, target)
	if err != nil {
		return err
	}

	return execSubprocess(ctx, binPath, append(lead, args[1:]...), stdin, stdout, stderr)
}

// toolFor is the sibling binary a subcommand runs and the arguments it leads with: `gsl eval ARGS` is
// `compile eval ARGS`, which keeps one Fidget-linked program in the toolchain, `gsl render ARGS` is
// `compile -t png ARGS`, `gsl viewer ARGS` is `compile viewer ARGS`, and `gsl export ARGS` is
// `compile export ARGS`.
func toolFor(subcmd string) (string, []string) {
	switch subcmd {
	case "eval":
		return "compile", []string{"eval"}
	case "viewer":
		return "compile", []string{"viewer"}
	case "export":
		return "compile", []string{"export"}
	case "render":
		return "compile", []string{"-t", "png"}
	case "skill":
		return "compile", []string{"skill"}
	}
	return MapSubcommand(subcmd), nil
}

func execSubprocess(ctx context.Context, binPath string, subArgs []string, stdin io.Reader, stdout, stderr io.Writer) error {
	cmd := exec.CommandContext(ctx, binPath, subArgs...)
	cmd.Stdin = stdin
	cmd.Stdout = stdout
	cmd.Stderr = stderr
	return cmd.Run()
}

// resolveTool is resolveToolBinary, with gsl serve's own error where the installation has no serve.
func resolveTool(binDir, target string) (string, error) {
	path, err := resolveToolBinary(binDir, target)
	if err != nil && target == "serve" && binDir != "" {
		return "", errNoServe
	}
	return path, err
}
