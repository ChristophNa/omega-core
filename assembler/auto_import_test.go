package assembler_test

import (
	"strings"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/assembler"
	"github.com/Gradient-Control-Laboratories/omega-core/assembler/source"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/collect"
	internalsource "github.com/Gradient-Control-Laboratories/omega-core/internal/source"
	"github.com/Gradient-Control-Laboratories/omega-core/parser"
	"github.com/Gradient-Control-Laboratories/omega-core/program"
)

type mapSourceManager struct {
	pkgs   map[string][]string
	stdlib source.Manager
}

func (m *mapSourceManager) Sources(pkgPath string) ([]string, []string, error) {
	if srcs, ok := m.pkgs[pkgPath]; ok {
		return srcs, nil, nil
	}
	return m.stdlib.Sources(pkgPath)
}

func (m *mapSourceManager) Asset(pkgPath, assetPath string) ([]byte, error) {
	return m.stdlib.Asset(pkgPath, assetPath)
}

func hasImportPath(pkg *program.Package, target string) bool {
	if pkg == nil {
		return false
	}
	for _, f := range pkg.Files {
		for _, imp := range f.Imports {
			if imp.Path == target {
				return true
			}
		}
	}
	return false
}

func hasDepPath(prog *program.Program, target string) bool {
	if prog == nil {
		return false
	}
	for _, dep := range prog.Dependencies {
		if dep.Path == target {
			return true
		}
	}
	return false
}

func TestAutoImport_ExplicitAliasShadowsStdlibPrefix(t *testing.T) {
	mgr := &mapSourceManager{
		pkgs: map[string][]string{
			"custom/palette": {`radius = 2.5;`},
		},
		stdlib: internalsource.NewStdLibManager(),
	}
	src := `
import color "custom/palette";
return sphere(color.radius);
`
	res, err := assembler.Assemble([]string{src}, assembler.SourceManager(mgr))
	if err != nil {
		t.Fatalf("Assemble failed: %v", err)
	}
	if hasImportPath(res.Program.Primary, "color") || hasDepPath(res.Program, "color") {
		t.Fatalf("stdlib \"color\" should not be auto-imported when explicit alias `import color \"custom/palette\"` is declared")
	}
}

func TestAutoImport_TopLevelVarShadowsStdlibPrefix(t *testing.T) {
	mgr := internalsource.NewStdLibManager()
	src := `
metal = [2.0, 3.0, 4.0];
return sphere(metal.x);
`
	// Verify UpdateImports / collect does not eagerly pull in material/bulk/metal.
	prog, _, err := collect.Program([]string{src}, mgr, parser.ParsePackage)
	if err != nil {
		t.Fatalf("collect.Program failed: %v", err)
	}
	if hasImportPath(prog.Primary, "material/bulk/metal") || hasDepPath(prog, "material/bulk/metal") {
		t.Fatalf("stdlib \"material/bulk/metal\" should not be auto-imported when top-level var `metal` is declared")
	}

	res, err := assembler.Assemble([]string{src}, assembler.SourceManager(mgr))
	if err != nil {
		t.Fatalf("Assemble failed: %v", err)
	}
	if hasImportPath(res.Program.Primary, "material/bulk/metal") || hasDepPath(res.Program, "material/bulk/metal") {
		t.Fatalf("assembled program should not import \"material/bulk/metal\"")
	}
}

func TestAutoImport_ForwardTopLevelVarShadowsStdlibPrefix(t *testing.T) {
	mgr := internalsource.NewStdLibManager()
	src := `
r = color.x;
color = [2.0, 3.0, 4.0];
return sphere(r);
`
	res, err := assembler.Assemble([]string{src}, assembler.SourceManager(mgr))
	if err != nil {
		t.Fatalf("Assemble failed: %v", err)
	}
	if hasImportPath(res.Program.Primary, "color") || hasDepPath(res.Program, "color") {
		t.Fatalf("stdlib \"color\" should not be auto-imported when top-level var `color` is declared later in file")
	}
}

func TestAutoImport_FunctionParamShadowsStdlibPrefix(t *testing.T) {
	mgr := internalsource.NewStdLibManager()
	src := `
tint(color) {
	return color.x;
}
return sphere(tint([2.0, 0.0, 0.0]));
`
	prog, _, err := collect.Program([]string{src}, mgr, parser.ParsePackage)
	if err != nil {
		t.Fatalf("collect.Program failed: %v", err)
	}
	if hasImportPath(prog.Primary, "color") || hasDepPath(prog, "color") {
		t.Fatalf("stdlib \"color\" should not be auto-imported when `color` is only used as a function parameter")
	}

	if _, err := assembler.Assemble([]string{src}, assembler.SourceManager(mgr)); err != nil {
		t.Fatalf("Assemble failed: %v", err)
	}
}

func TestAutoImport_FunctionParamShadowDoesNotSuppressTopLevelAutoImport(t *testing.T) {
	mgr := internalsource.NewStdLibManager()
	src := `
tint(color) {
	return color.x;
}
s = sphere(tint([2.0, 0.0, 0.0]));
s.color = color.red;
return s;
`
	res, err := assembler.Assemble([]string{src}, assembler.SourceManager(mgr))
	if err != nil {
		t.Fatalf("Assemble failed: %v", err)
	}
	if !hasImportPath(res.Program.Primary, "color") {
		t.Fatalf("expected top-level `color.red` to still auto-import stdlib \"color\"")
	}
}

func TestAutoImport_LocalVarInFunctionShadowsStdlibPrefix(t *testing.T) {
	mgr := internalsource.NewStdLibManager()
	src := `
helper() {
	metal = [2.0, 3.0, 4.0];
	return metal.x;
}
return sphere(helper());
`
	prog, _, err := collect.Program([]string{src}, mgr, parser.ParsePackage)
	if err != nil {
		t.Fatalf("collect.Program failed: %v", err)
	}
	if hasImportPath(prog.Primary, "material/bulk/metal") || hasDepPath(prog, "material/bulk/metal") {
		t.Fatalf("stdlib \"material/bulk/metal\" should not be auto-imported when `metal` is a function-local variable")
	}

	if _, err := assembler.Assemble([]string{src}, assembler.SourceManager(mgr)); err != nil {
		t.Fatalf("Assemble failed: %v", err)
	}
}

func TestAutoImport_DotImportSymbolShadowsStdlibPrefix(t *testing.T) {
	mgr := &mapSourceManager{
		pkgs: map[string][]string{
			"custom/vars": {`color = [2.0, 3.0, 4.0];`},
		},
		stdlib: internalsource.NewStdLibManager(),
	}
	src := `
import . "custom/vars";
return sphere(color.x + ease.quadratic(0.5));
`
	res, err := assembler.Assemble([]string{src}, assembler.SourceManager(mgr))
	if err != nil {
		t.Fatalf("Assemble failed: %v", err)
	}
	if hasImportPath(res.Program.Primary, "color") || hasDepPath(res.Program, "color") {
		t.Fatalf("stdlib \"color\" should not be auto-imported when `import . \"custom/vars\"` exports `color`")
	}
	if !hasImportPath(res.Program.Primary, "ease") {
		t.Fatalf("expected unshadowed stdlib `ease` to still be auto-imported alongside explicit dot-import")
	}
}

func TestAutoImport_BareUndefinedStdlibPrefixReportsError(t *testing.T) {
	mgr := internalsource.NewStdLibManager()
	src := `return color;`
	_, err := assembler.Assemble([]string{src}, assembler.SourceManager(mgr))
	if err == nil {
		t.Fatalf("expected error for bare undefined identifier `color`")
	}
	if !strings.Contains(err.Error(), "undefined") {
		t.Fatalf("expected undefined identifier error, got: %v", err)
	}
}
