package parser2_test

import (
	"strings"
	"testing"
)

// @deprecated("use ...") is stored directly on the Function overload it marks,
// and the function is built as usual.
func TestDeprecatedAnnotationRecordsMessageOnFunction(t *testing.T) {
	file := parseFile(t, "@deprecated(\"use turn(shape, angle)\")\nspin(v, angle) { return v * angle; }\nreturn sphere(1);")

	if len(file.FnTypes) != 1 || file.FnTypes[0].Name != "spin" {
		t.Fatalf("the annotated function was not built: %+v", file.FnTypes)
	}
	groups := file.FnTypes[0].Groups
	if len(groups) != 1 || groups[0].ParamCount != 2 || len(groups[0].Functions) != 1 {
		t.Fatalf("unexpected function groups: %+v", groups)
	}
	if got := groups[0].Functions[0].Deprecated; got != "use turn(shape, angle)" {
		t.Errorf("got Function.Deprecated=%q, want %q", got, "use turn(shape, angle)")
	}
}

// Deprecation marks an overload, so one overload can be retired while another
// stays, and two overloads can each carry their own text.
func TestDeprecatedAnnotationMarksOneOverload(t *testing.T) {
	file := parseFile(t, strings.Join([]string{
		"@deprecated(\"use spin(v, angle)\")",
		"spin(v) { return v; }",
		"spin(v, angle) { return v * angle; }",
		"@deprecated(\"use spin(v, angle) about an axis\")",
		"spin(v, axis, angle) { return v * angle + axis; }",
		"return sphere(1);",
	}, "\n"))

	if len(file.FnTypes) != 1 || file.FnTypes[0].Name != "spin" {
		t.Fatalf("expected spin FnType, got %+v", file.FnTypes)
	}
	gotByArity := map[int32]string{}
	for _, g := range file.FnTypes[0].Groups {
		if len(g.Functions) != 1 {
			t.Fatalf("arity %d: expected 1 function, got %d", g.ParamCount, len(g.Functions))
		}
		gotByArity[g.ParamCount] = g.Functions[0].Deprecated
	}
	if gotByArity[1] != "use spin(v, angle)" {
		t.Errorf("arity 1 Deprecated=%q, want %q", gotByArity[1], "use spin(v, angle)")
	}
	if gotByArity[2] != "" {
		t.Errorf("arity 2 Deprecated=%q, want empty", gotByArity[2])
	}
	if gotByArity[3] != "use spin(v, angle) about an axis" {
		t.Errorf("arity 3 Deprecated=%q, want %q", gotByArity[3], "use spin(v, angle) about an axis")
	}
}

func TestDeprecatedAnnotationRejections(t *testing.T) {
	cases := []struct {
		name, src, want string
	}{
		{
			name: "no message",
			src:  "@deprecated\nspin(v) { return v; }\nreturn sphere(1);",
			want: "@deprecated annotation requires one argument",
		},
		{
			name: "empty parentheses",
			src:  "@deprecated()\nspin(v) { return v; }\nreturn sphere(1);",
			want: "@deprecated annotation requires one argument",
		},
		{
			name: "message is not a string",
			src:  "@deprecated(3)\nspin(v) { return v; }\nreturn sphere(1);",
			want: "@deprecated takes a string saying what to use instead",
		},
		{
			name: "blank message",
			src:  "@deprecated(\" \")\nspin(v) { return v; }\nreturn sphere(1);",
			want: "@deprecated takes a string saying what to use instead",
		},
		{
			name: "on a constant",
			src:  "@deprecated(\"use tau\")\ntwoPi = 6.28;\nreturn sphere(1);",
			want: "@deprecated annotation can only be applied to function declarations",
		},
		{
			name: "inside a function",
			src:  "outer(x) {\n  @deprecated(\"nope\")\n  inner(y) { return y; }\n  return inner(x);\n}\nreturn sphere(outer(1));",
			want: "@deprecated can only annotate a top-level declaration",
		},
		{
			name: "same overload twice",
			src:  "@deprecated(\"a\")\nspin(v) { return v; }\n@deprecated(\"b\")\nspin(w) { return w; }\nreturn sphere(1);",
			want: "already",
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got := parseErr(t, tc.src)
			if !strings.Contains(got, tc.want) {
				t.Errorf("got %q, want it to contain %q", got, tc.want)
			}
		})
	}
}
