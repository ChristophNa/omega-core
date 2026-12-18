package ui

import (
	"encoding/json"
	"fmt"
	"sort"
	"strings"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/eval"
	"github.com/Gradient-Control-Laboratories/omega-core/program"
	"github.com/Gradient-Control-Laboratories/omega-core/program/edit"
)

const (
	KindPoint     = "point"
	KindTransform = "transform"
	KindSpline    = "spline"
	KindColor     = "color"
	KindDirection = "direction"
)

type Control struct {
	Kind     string    `json:"kind"`
	Span     edit.Span `json:"span"`
	Value    []float64 `json:"value"`
	Params   []Param   `json:"params,omitempty"`
	Controls []Control `json:"controls,omitempty"`
	// Anchor is where a direction's arrow is drawn from, uiDirection's
	// second argument evaluated as a constant; nil draws it from the origin.
	Anchor []float64 `json:"anchor,omitempty"`
}

type Param struct {
	ParamName string    `json:"paramName"`
	Span      edit.Span `json:"span"`
	Value     float64   `json:"value"`
}

// RewriteSplineControls replaces non-literal uiSpline control expressions in source
// with JSON-marshaled 4x4 matrix literals, returning the rewritten source along
// with the number of spline controls and unique control matrices visited.
func RewriteSplineControls(source string, controls []Control) (string, int, int, error) {
	type replacement struct {
		start, end int
		text       string
	}
	var replacements []replacement
	lines := strings.SplitAfter(source, "\n")
	offset := func(line, column int) (int, error) {
		if line < 1 || line > len(lines) || column < 1 {
			return 0, fmt.Errorf("invalid gate control location")
		}
		runes := []rune(lines[line-1])
		if column > len(runes)+1 {
			return 0, fmt.Errorf("invalid gate control column")
		}
		n := len(string(runes[:column-1]))
		for _, prefix := range lines[:line-1] {
			n += len(prefix)
		}
		return n, nil
	}
	seen := map[int]bool{}
	splines := 0
	for _, spline := range controls {
		if spline.Kind != KindSpline {
			continue
		}
		splines++
		for _, control := range spline.Controls {
			start, err := offset(control.Span.StartLine, control.Span.StartColumn)
			if err != nil {
				return "", 0, 0, err
			}
			end, err := offset(control.Span.EndLine, control.Span.EndColumn)
			if err != nil {
				return "", 0, 0, err
			}
			if end < start || len(control.Value) != 16 {
				return "", 0, 0, fmt.Errorf("invalid gate control matrix")
			}
			if seen[start] {
				continue
			}
			seen[start] = true
			if len(control.Params) == 16 {
				continue
			}
			var matrix [4][4]float64
			for i := range matrix {
				copy(matrix[i][:], control.Value[4*i:4*i+4])
			}
			literal, err := json.Marshal(matrix)
			if err != nil {
				return "", 0, 0, err
			}
			replacements = append(replacements, replacement{start, end, string(literal)})
		}
	}
	sort.Slice(replacements, func(i, j int) bool { return replacements[i].start > replacements[j].start })
	for _, replacement := range replacements {
		source = source[:replacement.start] + replacement.text + source[replacement.end:]
	}
	return source, splines, len(seen), nil
}

func Extract(prog *program.Program) []Control {
	controls, _ := ExtractWithOperands(prog)
	return controls
}

// ExtractWithOperands also binds editable literals to their actual AST operands.
// Inlining can copy a control, or put an unrelated imported literal at the same
// source span. Every control copy shares its parameter; other literals do not.
func ExtractWithOperands(prog *program.Program) ([]Control, map[*program.Operand]edit.Span) {
	operands := make(map[*program.Operand]edit.Span)
	if prog == nil || prog.Primary == nil {
		return nil, operands
	}
	pkg := prog.Primary
	var out []Control
	// Invariant: pkg.Files, FnTypes, Groups, and Functions are guaranteed non-nil by the parser.
	for _, f := range pkg.Files {
		for _, assign := range f.Assignments {
			collect(assign.Expression, pkg, prog, &out, operands)
		}
		for _, fnType := range f.FnTypes {
			collectFnType(fnType, pkg, prog, &out, operands)
		}
		for _, ret := range f.Returns {
			collect(ret, pkg, prog, &out, operands)
		}
	}
	return out, operands
}

func collectFunction(fn *program.Function, pkg *program.Package, prog *program.Program, out *[]Control, operands map[*program.Operand]edit.Span) {
	pkg = &program.Package{Path: pkg.Path, Files: append([]*program.PackageFile{{Assignments: fn.Assignments, FnTypes: fn.FnTypes}}, pkg.Files...)}
	for _, assign := range fn.Assignments {
		collect(assign.Expression, pkg, prog, out, operands)
	}
	for _, ret := range fn.Returns {
		collect(ret, pkg, prog, out, operands)
	}
	for _, fnType := range fn.FnTypes {
		collectFnType(fnType, pkg, prog, out, operands)
	}
}

func collectFnType(fnType *program.FnType, pkg *program.Package, prog *program.Program, out *[]Control, operands map[*program.Operand]edit.Span) {
	for _, group := range fnType.Groups {
		for _, fn := range group.Functions {
			collectFunction(fn, pkg, prog, out, operands)
		}
	}
}

func collect(op *program.Operand, pkg *program.Package, prog *program.Program, out *[]Control, operands map[*program.Operand]edit.Span) {
	if op == nil {
		return
	}
	if op.UiControl != nil {
		if c, ok := controlFromOperand(op, pkg, prog, operands); ok {
			duplicate := false
			for _, existing := range *out {
				if existing.Kind == c.Kind && existing.Span == c.Span {
					duplicate = true
					break
				}
			}
			if !duplicate {
				*out = append(*out, c)
			}
		}
	}
	switch v := op.T.(type) {
	case *program.Operand_FnCall:
		fc := v.FnCall
		if fc == nil {
			return
		}
		for _, arg := range fc.Arguments {
			collect(arg, pkg, prog, out, operands)
		}
	case *program.Operand_Expression:
		if v.Expression == nil {
			return
		}
		for _, arg := range v.Expression.Operands {
			collect(arg, pkg, prog, out, operands)
		}
	}
}

func controlFromOperand(op *program.Operand, pkg *program.Package, prog *program.Program, operands map[*program.Operand]edit.Span) (Control, bool) {
	ctrl := op.GetUiControl()
	if ctrl == nil {
		return Control{}, false
	}
	kind := ""
	want := 0
	var anchor []float64
	switch ctrl.Kind {
	case program.UIControlKind_UI_CONTROL_POINT:
		kind, want = KindPoint, 3
	case program.UIControlKind_UI_CONTROL_TRANSFORM:
		kind, want = KindTransform, 16
	case program.UIControlKind_UI_CONTROL_COLOR:
		kind, want = KindColor, 3
	case program.UIControlKind_UI_CONTROL_DIRECTION:
		kind, want = KindDirection, 3
		if ctrl.Anchor != nil {
			if len(ctrl.Anchor.ConstValues) == 3 {
				anchor = append([]float64(nil), ctrl.Anchor.ConstValues...)
			} else if v, err := eval.ConstPkg(ctrl.Anchor, pkg, prog); err == nil && len(v) == 3 {
				anchor = append([]float64(nil), v...)
			}
		}
	case program.UIControlKind_UI_CONTROL_SPLINE:
		return splineControl(op, pkg, prog, operands)
	default:
		return Control{}, false
	}
	value := op.ConstValues
	if len(value) == 0 {
		var err error
		value, err = eval.ConstPkg(op, pkg, prog)
		if err != nil {
			return Control{}, false
		}
	}
	if len(value) != want {
		return Control{}, false
	}
	params, ops := literalParams(editableOperand(op, pkg))
	if len(params) != want {
		params = nil
	} else {
		for i, litOp := range ops {
			operands[litOp] = params[i].Span
		}
	}
	return Control{
		Kind:   kind,
		Span:   editableSpan(op, pkg),
		Value:  append([]float64(nil), value...),
		Params: params,
		Anchor: anchor,
	}, true
}

func splineControl(arg *program.Operand, pkg *program.Package, prog *program.Program, operands map[*program.Operand]edit.Span) (Control, bool) {
	list := editableOperand(arg, pkg)
	expr := list.GetExpression()
	if expr == nil || expr.Operation != program.Operation_COLLECT || len(expr.Operands) < 3 || len(expr.Operands)%2 != 1 {
		return Control{}, false
	}
	c := Control{Kind: KindSpline, Span: spanOf(list)}
	childOperands := make(map[*program.Operand]edit.Span)
	for _, op := range expr.Operands {
		elem := editableOperand(op, pkg)
		if elem == nil || elem.GetUiControl().GetKind() != program.UIControlKind_UI_CONTROL_TRANSFORM {
			return Control{}, false
		}
		child, ok := controlFromOperand(elem, pkg, prog, childOperands)
		if !ok {
			return Control{}, false
		}
		c.Controls = append(c.Controls, child)
		c.Value = append(c.Value, child.Value...)
	}
	for op, span := range childOperands {
		operands[op] = span
	}
	return c, true
}

func editableSpan(op *program.Operand, pkg *program.Package) edit.Span {
	return spanOf(editableOperand(op, pkg))
}

func editableOperand(op *program.Operand, pkg *program.Package) *program.Operand {
	seen := map[string]bool{}
	for name := getReferenceName(op); name != "" && !seen[name]; name = getReferenceName(op) {
		seen[name] = true
		assign := program.TopLevelAssignment(pkg, name)
		if assign == nil {
			break
		}
		op = assign
	}
	return op
}

func getReferenceName(op *program.Operand) string {
	if op == nil {
		return ""
	}
	refOp, ok := op.T.(*program.Operand_Reference)
	if !ok || refOp == nil || refOp.Reference == nil || refOp.Reference.Prefix != "" {
		return ""
	}
	return refOp.Reference.Name
}

func spanOf(op *program.Operand) edit.Span {
	if op == nil || op.Start == nil || op.End == nil {
		return edit.Span{}
	}
	return edit.Span{
		StartLine:   int(op.Start.Line),
		StartColumn: int(op.Start.Column),
		EndLine:     int(op.End.Line),
		EndColumn:   int(op.End.Column),
	}
}

func literalParams(op *program.Operand) ([]Param, []*program.Operand) {
	var out []Param
	var ops []*program.Operand
	collectLiteralParams(op, &out, &ops)
	return out, ops
}

func collectLiteralParams(op *program.Operand, out *[]Param, ops *[]*program.Operand) {
	if op == nil {
		return
	}
	switch v := op.T.(type) {
	case *program.Operand_Value:
		span := spanOf(op)
		*out = append(*out, Param{ParamName: span.VarName(), Span: span, Value: v.Value})
		*ops = append(*ops, op)
	case *program.Operand_Expression:
		if v.Expression == nil || v.Expression.Operation != program.Operation_COLLECT {
			return
		}
		for _, child := range v.Expression.Operands {
			collectLiteralParams(child, out, ops)
		}
	}
}
