package parser2_test

import (
	"strings"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/parser/internal/parser2"
	"github.com/Gradient-Control-Laboratories/omega-core/program"
)

// parseFile parses one source and returns its single package file, failing the
// test on any parse error.
func parseFile(t *testing.T, src string) *program.PackageFile {
	t.Helper()
	pkg, diags, err := parser2.Parse([]string{src})
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if len(diags) != 0 {
		t.Fatalf("unexpected diagnostics: %+v", diags)
	}
	if pkg == nil || len(pkg.Files) != 1 {
		t.Fatalf("expected one package file, got %+v", pkg)
	}
	return pkg.Files[0]
}

// parseErr parses one source expecting it to be rejected, and returns the
// message so the caller can check which rule rejected it.
func parseErr(t *testing.T, src string) string {
	t.Helper()
	_, diags, err := parser2.Parse([]string{src})
	if err == nil {
		t.Fatalf("expected a parse error, got none")
	}
	if len(diags) != 0 {
		t.Fatalf("unexpected diagnostics: %+v", diags)
	}
	return err.Error()
}

func TestMaterialAnnotationOnConstantRejected(t *testing.T) {
	got := parseErr(t, "@material brass = 0.3;\nbrassColor = [1, 1, 0];\nreturn sphere(1);")
	if !strings.Contains(got, "is a constant") || !strings.Contains(got, "@finish") {
		t.Errorf("got %q, want constant guidance pointing to @finish", got)
	}
}

func TestMaterialAnnotationOnFunction(t *testing.T) {
	file := parseFile(t, `
@material walnut(axisOrigin, axisDir) {
  return axisOrigin + axisDir, [0.4, 0.26, 0.13];
}
return sphere(1);
`)

	if len(file.FnTypes) != 1 || file.FnTypes[0].Name != "walnut" {
		t.Fatalf("expected the walnut function to be declared, got %+v", file.FnTypes)
	}
	fn := file.FnTypes[0].Groups[0].Functions[0]
	if fn.Surface == nil {
		t.Fatalf("expected Function.Surface on walnut, got nil")
	}
	if fn.Surface.Kind != program.SurfaceKind_SURFACE_MATERIAL {
		t.Errorf("got Surface.Kind=%v, want SURFACE_MATERIAL", fn.Surface.Kind)
	}
	if fn.Surface.Start == nil || fn.Surface.Start.Line != 2 || fn.Surface.Start.Column != 1 {
		t.Errorf("got start=%+v, want line 2 column 1", fn.Surface.Start)
	}
	if fn.Surface.End == nil || fn.Surface.End.Column != int32(len("@material walnut")+1) {
		t.Errorf("got end=%+v, want column %d", fn.Surface.End, len("@material walnut")+1)
	}
}

func TestMaterialAnnotationMarksSpecificOverload(t *testing.T) {
	file := parseFile(t, `
@material walnut(axisOrigin, axisDir) {
  return walnut(axisOrigin, axisDir, 0.3);
}
walnut(axisOrigin, axisDir, oil) {
  return axisOrigin + axisDir * oil, [0.4, 0.26, 0.13];
}
return sphere(1);
`)

	if len(file.FnTypes) != 1 || len(file.FnTypes[0].Groups) != 2 {
		t.Fatalf("expected one function name with two arities, got %+v", file.FnTypes)
	}
	for _, g := range file.FnTypes[0].Groups {
		fn := g.Functions[0]
		if g.ParamCount == 2 {
			if fn.GetSurface().GetKind() != program.SurfaceKind_SURFACE_MATERIAL {
				t.Errorf("2-arg overload Surface.Kind=%v, want SURFACE_MATERIAL", fn.GetSurface().GetKind())
			}
		} else if fn.Surface != nil {
			t.Errorf("%d-arg overload Surface=%+v, want nil", g.ParamCount, fn.Surface)
		}
	}
}

func TestFinishAnnotationOnConstant(t *testing.T) {
	file := parseFile(t, "@finish matte = 1.0;\nreturn sphere(1);")

	if len(file.Assignments) != 1 {
		t.Fatalf("expected one assignment, got %d", len(file.Assignments))
	}
	matte := file.Assignments[0]
	if len(matte.Variables) != 1 || matte.Variables[0].Name != "matte" {
		t.Fatalf("expected matte assignment, got %+v", matte.Variables)
	}
	if matte.Surface == nil {
		t.Fatalf("expected Assignment.Surface on matte, got nil")
	}
	if matte.Surface.Kind != program.SurfaceKind_SURFACE_FINISH {
		t.Errorf("got Surface.Kind=%v, want SURFACE_FINISH", matte.Surface.Kind)
	}
	if matte.Surface.Start == nil || matte.Surface.Start.Line != 1 || matte.Surface.Start.Column != 1 {
		t.Errorf("got start=%+v, want line 1 column 1", matte.Surface.Start)
	}
	if matte.Surface.End == nil || matte.Surface.End.Column != int32(len("@finish matte")+1) {
		t.Errorf("got end=%+v, want column %d", matte.Surface.End, len("@finish matte")+1)
	}
	if call, wrapped := matte.Expression.T.(*program.Operand_FnCall); wrapped {
		t.Errorf("annotation wrapped the expression in a call to %q", call.FnCall.Reference.Name)
	}
}

func TestMaterialAnnotationRejections(t *testing.T) {
	cases := []struct {
		name string
		src  string
		want string
	}{{
		name: "multiple names",
		src: "walnut(axisOrigin, axisDir) {\n  return axisOrigin, axisDir;\n}\n" +
			"@finish m, c = walnut([0, 0, 0], [0, 0, 1]);\nreturn sphere(1);",
		want: "annotates a single name",
	}, {
		name: "property assignment",
		src:  "s = sphere(1);\n@material s.color = [1, 0, 0];\nreturn s;",
		want: "can only annotate a variable assignment or a function declaration",
	}, {
		name: "inside a function body",
		src:  "f(x) {\n  @finish m = x;\n  return m;\n}\nreturn sphere(f(1));",
		want: "can only annotate a top-level declaration",
	}, {
		name: "duplicate finish constant",
		src:  "@finish matte = 0.3;\n@finish matte = 0.4;\nreturn sphere(1);",
		want: "existing variable",
	}, {
		name: "unknown annotation",
		src:  "@texture brass = 0.3;\nreturn sphere(1);",
		// The grammar admits only the annotations it knows, so an unknown one
		// is refused by the parser rather than by buildAnnotatedDeclaration.
		want: `unexpected token "texture"`,
	}}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := parseErr(t, tc.src)
			if !strings.Contains(got, tc.want) {
				t.Errorf("got %q, want it to contain %q", got, tc.want)
			}
		})
	}
}

func TestSurfaceAnnotationMarksTheOperatorsName(t *testing.T) {
	// A @surface preset is an overload of the operator it bakes defaults for,
	// taking only the slots a document supplies: the substrate first, its
	// colour, the body's frame. The annotation marks the name, so one entry
	// covers the preset and the operator, and @frame is recorded on the
	// parameter as @color is.
	file := parseFile(t, `
@surface turned(baseMaterial, @color baseColor, @frame frame) {
  cut, tone = turned(baseMaterial, baseColor, frame, 0.15);
  return cut, tone;
}
turned(baseMaterial, baseColor, frame, feed) {
  return baseMaterial + feed, baseColor[0] + frame.x;
}
return sphere(1);
`)

	if len(file.FnTypes) != 1 || len(file.FnTypes[0].Groups) != 2 {
		t.Fatalf("expected one function name with two arities, got %+v", file.FnTypes)
	}
	var preset *program.Function
	for _, g := range file.FnTypes[0].Groups {
		if g.ParamCount == 3 {
			preset = g.Functions[0]
		} else if g.Functions[0].Surface != nil {
			t.Errorf("%d-arg overload Surface=%+v, want nil", g.ParamCount, g.Functions[0].Surface)
		}
	}
	if preset == nil {
		t.Fatalf("expected the three-parameter preset, got %+v", file.FnTypes[0].Groups)
	}
	if preset.GetSurface().GetKind() != program.SurfaceKind_SURFACE_PRESET {
		t.Errorf("preset Surface.Kind = %v, want SURFACE_PRESET", preset.GetSurface().GetKind())
	}
	if got := preset.Parameters[1].GetUiControl().GetKind(); got != program.UIControlKind_UI_CONTROL_COLOR {
		t.Errorf("baseColor UiControl.Kind = %v, want UI_CONTROL_COLOR", got)
	}
	if got := preset.Parameters[2].GetUiControl().GetKind(); got != program.UIControlKind_UI_CONTROL_FRAME {
		t.Errorf("frame UiControl.Kind = %v, want UI_CONTROL_FRAME", got)
	}
	if got := preset.Parameters[0].UiControl; got != nil {
		t.Errorf("baseMaterial UiControl = %v, want nil", got)
	}
}

func TestSurfaceAndFrameRejections(t *testing.T) {
	cases := []struct {
		name string
		src  string
		want string
	}{{
		name: "surface on a constant",
		src:  "@surface matte = 1.0;\nreturn sphere(1);",
		want: "@surface annotation can only be applied to function declarations",
	}, {
		name: "surface with an argument",
		src:  "@surface(4) coated(m) {\n  return m;\n}\nreturn sphere(1);",
		want: "@surface annotation does not take arguments",
	}, {
		name: "surface on a parameter",
		src:  "coated(@surface m) {\n  return m;\n}\nreturn sphere(1);",
		want: "unsupported parameter annotation @surface",
	}, {
		name: "frame on a variable",
		src:  "@frame f = [[1, 0, 0], [0, 1, 0]];\nreturn sphere(1);",
		want: "@frame annotation can only be applied to function parameters",
	}, {
		name: "frame with an argument",
		src:  "g(@frame(x) f) {\n  return f;\n}\nreturn sphere(1);",
		want: "@frame annotation does not take arguments",
	}}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := parseErr(t, tc.src)
			if !strings.Contains(got, tc.want) {
				t.Errorf("got %q, want it to contain %q", got, tc.want)
			}
		})
	}
}

func TestPointAnnotationAttachesUIControl(t *testing.T) {
	file := parseFile(t, "@point center = [1, 2, 3];\nreturn sphere(1);")

	if len(file.Assignments) != 1 {
		t.Fatalf("expected one assignment, got %d", len(file.Assignments))
	}
	expr := file.Assignments[0].Expression
	if got := expr.GetUiControl().GetKind(); got != program.UIControlKind_UI_CONTROL_POINT {
		t.Fatalf("UiControl.Kind = %v, want UI_CONTROL_POINT", got)
	}
	if expr.GetExpression() == nil || expr.GetExpression().Operation != program.Operation_COLLECT {
		t.Errorf("expected COLLECT expression directly on RHS, got %T", expr.T)
	}
}

func TestLegacyUIControlCallsRejected(t *testing.T) {
	for _, tc := range []struct {
		src, want string
	}{
		{"p = uiPoint([1, 2, 3]); return sphere(1);", "@point"},
		{"m = uiTransform([[1,0,0,0],[0,1,0,0],[0,0,1,0],[0,0,0,1]]); return sphere(1);", "@transform"},
		{"d = uiDirection([0, 0, 1]); return sphere(1);", "@direction"},
		{"c = uiColor([1, 0, 0]); return sphere(1);", "@color"},
		{"s = uiSpline([m, m, m]); return sphere(1);", "@spline"},
	} {
		got := parseErr(t, tc.src)
		if !strings.Contains(got, tc.want) || !strings.Contains(got, "gsl fix") {
			t.Errorf("parseErr(%q) = %q, want %q and 'gsl fix'", tc.src, got, tc.want)
		}
	}
}

func TestStackedUIControlsRejected(t *testing.T) {
	got := parseErr(t, "@point x = @color [1, 2, 3];\nreturn sphere(1);")
	if !strings.Contains(got, "cannot apply @point") {
		t.Errorf("got %q, want stacked UIControl error", got)
	}
}
