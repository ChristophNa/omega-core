// Package annotation validates the return-type contract of @material functions.
//
// @material marks a browsable surface, and a surface is a material record and
// an albedo together: a record carries no colour of its own, so neither half is
// usable alone. The parser rejects @material on constants (pointing authors to
// @finish), and ValidateReturns checks that every zero-argument @material
// function returns the (material record, colour) pair.
package annotation

import (
	"fmt"

	"github.com/Gradient-Control-Laboratories/omega-core/program"
)

// ValidateReturns holds every zero-argument @material function to the pair it
// promises: a material record and a colour, in that order.
//
// It runs after types.Analyze because it inspects resolved return types. It
// applies only to ZERO-ARGUMENT functions: every other function body is typed
// from a call site, since its parameter types come from the arguments, so an
// uncalled one is never typed and cannot be checked. A zero-parameter function
// has no argument types to supply, so types.Analyze can infer it standalone.
func ValidateReturns(prog *program.Program) error {
	if prog == nil || prog.Primary == nil {
		return nil
	}
	pkgs := append([]*program.Package{prog.Primary}, prog.Dependencies...)
	for _, pkg := range pkgs {
		if pkg == nil {
			continue
		}
		for _, file := range pkg.Files {
			if file == nil {
				continue
			}
			for _, fnType := range file.FnTypes {
				if fnType == nil {
					continue
				}
				for _, group := range fnType.Groups {
					if group == nil || group.ParamCount != 0 {
						continue
					}
					for _, fn := range group.Functions {
						if fn == nil || fn.Surface == nil || fn.Surface.Kind != program.SurfaceKind_SURFACE_MATERIAL {
							continue
						}
						if err := validatePairReturns(file, fnType.Name, fn); err != nil {
							return err
						}
					}
				}
			}
		}
	}
	return nil
}

// validatePairReturns checks a zero-argument @material function's return pair.
func validatePairReturns(file *program.PackageFile, name string, fn *program.Function) error {
	if len(fn.Returns) != 2 {
		return fileErr(file, fn.Surface.Start, fmt.Sprintf(
			"@material %q returns %d values, want 2: a material record and its colour",
			name, len(fn.Returns)))
	}
	if err := wantMaterial(fn.Returns[0].GetType()); err != nil {
		return fileErr(file, fn.Surface.Start, fmt.Sprintf(
			"@material %q: first return %s", name, err))
	}
	if err := wantColor(fn.Returns[1].GetType()); err != nil {
		return fileErr(file, fn.Surface.Start, fmt.Sprintf(
			"@material %q: second return %s", name, err))
	}
	return nil
}

func fileErr(file *program.PackageFile, loc *program.Location, msg string) error {
	path := ""
	if file != nil {
		path = file.Path
	}
	line := 0
	col := 0
	if loc != nil {
		line = int(loc.Line)
		col = int(loc.Column)
	}
	return &program.Error{
		FilePath: path,
		LineNum:  line,
		Column:   col,
		Message:  msg,
	}
}

// wantMaterial reports why t is not a material record: rows of four, four of
// them today. Later versions may append rows (see the material library's
// header), so the row count is a floor rather than an equality.
func wantMaterial(t *program.Type) error {
	if t == nil {
		return fmt.Errorf("has no resolved type")
	}
	if !t.IsMatrix() && !t.IsList() {
		return fmt.Errorf("is not a material record (want rows of four, got %s)", describe(t))
	}
	if t.Size < 4 {
		return fmt.Errorf("has %d rows, want at least 4 (%s)", t.Size, describe(t))
	}
	if elem := t.ElemType; elem == nil || elem.Size != 4 {
		return fmt.Errorf("has rows that are not four wide (%s)", describe(t))
	}
	return nil
}

// wantColor reports why t is not a colour: three components, sRGB in [0, 1].
func wantColor(t *program.Type) error {
	if t == nil {
		return fmt.Errorf("has no resolved type")
	}
	if !t.IsList() || t.Size != 3 {
		return fmt.Errorf("is not a colour (want three components, got %s)", describe(t))
	}
	return nil
}

// describe names a type's shape for an error message.
func describe(t *program.Type) string {
	if t == nil {
		return "nothing"
	}
	switch {
	case t.IsScalar():
		return "a scalar"
	case t.IsFunction():
		return "a function"
	case t.ElemType != nil:
		return fmt.Sprintf("%d of %s", t.Size, describe(t.ElemType))
	default:
		return fmt.Sprintf("%d values", t.Size)
	}
}
