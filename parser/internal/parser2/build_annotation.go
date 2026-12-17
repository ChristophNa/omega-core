package parser2

import (
	"fmt"
	"strconv"
	"strings"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/scope"
	"github.com/Gradient-Control-Laboratories/omega-core/parser/internal/annotation"
	"github.com/Gradient-Control-Laboratories/omega-core/program"
	participle "github.com/alecthomas/participle/v2"
	"github.com/alecthomas/participle/v2/lexer"
)

func buildAnnotatedDeclaration(buildScope scope.BuilderScope, decl *AnnotatedDeclaration) error {
	// Invariant: decl.Annotation is guaranteed non-nil by parser grammar ("@@").
	annotName := decl.Annotation.Name

	// Function- and declaration-level catalog annotations come first, because
	// they can mark function declarations and never wrap an expression.
	if annotName == annotation.Deprecated {
		return buildDeprecatedDeclaration(buildScope, decl)
	}
	if surfKind, ok := annotation.SurfaceKind(annotName); ok {
		return buildSurfaceDeclaration(buildScope, annotName, surfKind, decl)
	}

	assign, ok := decl.Declaration.(*Assignment)
	if !ok {
		return &participle.ParseError{
			Pos: decl.Pos,
			Msg: fmt.Sprintf("@%s annotation can only be applied to variable assignments", annotName),
		}
	}
	if err := annotation.ValidateTarget(annotName, annotation.TargetAssignment); err != nil {
		return &participle.ParseError{
			Pos: decl.Pos,
			Msg: err.Error(),
		}
	}
	if err := annotation.ValidateArgCount(annotName, len(decl.Annotation.Args)); err != nil {
		return &participle.ParseError{
			Pos: decl.Annotation.Pos,
			Msg: err.Error(),
		}
	}

	if annotName == annotation.Range {
		rng, err := buildRangeAnnotation(buildScope, decl.Annotation.Pos, decl.Annotation.EndPos, decl.Annotation.Args)
		if err != nil {
			return err
		}
		return buildAssignment(buildScope, assign, rng)
	}

	kind, ok := annotation.UIControlKind(annotName)
	if !ok {
		return &participle.ParseError{
			Pos: decl.Pos,
			Msg: fmt.Sprintf("unsupported annotation @%s", annotName),
		}
	}

	rhsOp, err := buildExpression(buildScope, assign.Expression)
	if err != nil {
		return err
	}
	if err := attachUIControl(buildScope, rhsOp, decl.Annotation, kind); err != nil {
		return err
	}
	return addAssignment(buildScope, assign, rhsOp, nil)
}

func buildAnnotatedExpr(buildScope scope.BuilderScope, v *AnnotatedExpr) (*program.Operand, error) {
	// Invariant: v.Annotation is guaranteed non-nil by parser grammar ("@@").
	annotName := v.Annotation.Name
	// A slider is a top-level variable's: nothing turns a @range on a value
	// inside an expression into one, so it is refused rather than ignored.
	// A malformed one reports its arguments first.
	if annotName == annotation.Range {
		if err := annotation.ValidateArgCount(annotName, len(v.Annotation.Args)); err != nil {
			return nil, &participle.ParseError{
				Pos: v.Annotation.Pos,
				Msg: err.Error(),
			}
		}
		return nil, &participle.ParseError{
			Pos: v.Pos,
			Msg: "@range on a value inside an expression makes no slider; put it on a top-level variable: @range(min, max) name = value;",
		}
	}
	if err := annotation.ValidateTarget(annotName, annotation.TargetExpression); err != nil {
		return nil, &participle.ParseError{
			Pos: v.Pos,
			Msg: fmt.Sprintf("unsupported expression annotation @%s", annotName),
		}
	}
	if err := annotation.ValidateArgCount(annotName, len(v.Annotation.Args)); err != nil {
		return nil, &participle.ParseError{
			Pos: v.Annotation.Pos,
			Msg: err.Error(),
		}
	}

	kind, ok := annotation.UIControlKind(annotName)
	if !ok {
		return nil, &participle.ParseError{
			Pos: v.Pos,
			Msg: fmt.Sprintf("unsupported expression annotation @%s", annotName),
		}
	}

	rhsOp, err := buildExpression(buildScope, v.Expression)
	if err != nil {
		return nil, err
	}
	if err := attachUIControl(buildScope, rhsOp, v.Annotation, kind); err != nil {
		return nil, err
	}
	return rhsOp, nil
}

// attachUIControl attaches a UIControl hint directly to target, rejecting
// conflicting stacked UIControl annotations and promoting @spline collection
// elements that are not plain references.
func attachUIControl(buildScope scope.BuilderScope, target *program.Operand, ann *AnnotationDirective, kind program.UIControlKind) error {
	if target.UiControl != nil {
		return &participle.ParseError{
			Pos: ann.Pos,
			Msg: fmt.Sprintf("cannot apply @%s to an expression that already has @%s", ann.Name, target.UiControl.Kind.AnnotationName()),
		}
	}
	var anchor *program.Operand
	if len(ann.Args) == 1 {
		var err error
		anchor, err = buildExpression(buildScope, ann.Args[0].Expr)
		if err != nil {
			return err
		}
	}
	target.UiControl = &program.UIControl{
		Start:  posToLocation(ann.Pos),
		End:    posToLocation(ann.EndPos),
		Kind:   kind,
		Anchor: anchor,
	}
	if annotation.RequiresElementPromotion(ann.Name) {
		promoteSplineOperandElements(target)
	}
	return nil
}

// promoteSplineOperandElements attaches UI_CONTROL_TRANSFORM to each element of
// a @spline collection literal that is not a plain Reference and does not
// already carry a UIControl.
func promoteSplineOperandElements(target *program.Operand) {
	expr := target.GetExpression()
	if expr == nil || expr.Operation != program.Operation_COLLECT {
		return
	}
	for _, elem := range expr.Operands {
		if elem.UiControl != nil || elem.GetReference() != nil {
			continue
		}
		elem.UiControl = &program.UIControl{
			Start: program.CloneLocation(elem.Start),
			End:   program.CloneLocation(elem.End),
			Kind:  program.UIControlKind_UI_CONTROL_TRANSFORM,
		}
	}
}

// plainReference is the name an expression consists of, when it is a bare
// identifier and nothing else: no sign, no field, no index, no operator.
func plainReference(expr *Expression) (string, bool) {
	if expr == nil || expr.Value == nil || expr.Value.Left == nil || len(expr.Value.Right) > 0 {
		return "", false
	}
	logicAnd := expr.Value.Left
	if len(logicAnd.Right) > 0 || logicAnd.Left == nil || logicAnd.Left.Right != nil ||
		logicAnd.Left.Left == nil || logicAnd.Left.Left.Right != nil ||
		logicAnd.Left.Left.Left == nil || len(logicAnd.Left.Left.Left.Right) > 0 ||
		logicAnd.Left.Left.Left.Left == nil || len(logicAnd.Left.Left.Left.Left.Right) > 0 {
		return "", false
	}
	factor := logicAnd.Left.Left.Left.Left.Left
	if factor == nil || factor.Not || factor.Negative || len(factor.Modifiers) > 0 {
		return "", false
	}
	ref, ok := factor.Value.(*Reference)
	if !ok || ref == nil {
		return "", false
	}
	return ref.Name, true
}

func buildRangeAnnotation(
	buildScope scope.BuilderScope,
	startPos, endPos lexer.Position,
	args []*AnnotationArg,
) (*program.Range, error) {
	if len(args) < 2 || len(args) > 3 {
		return nil, &participle.ParseError{
			Pos: startPos,
			Msg: "@range annotation requires 2 or 3 arguments: @range(min, max[, period])",
		}
	}

	minOp, err := buildExpression(buildScope, args[0].Expr)
	if err != nil {
		return nil, err
	}

	maxOp, err := buildExpression(buildScope, args[1].Expr)
	if err != nil {
		return nil, err
	}

	var periodOp *program.Operand
	if len(args) == 3 {
		periodOp, err = buildExpression(buildScope, args[2].Expr)
		if err != nil {
			return nil, err
		}
	}

	return &program.Range{
		Start:  posToLocation(startPos),
		End:    posToLocation(endPos),
		Min:    minOp,
		Max:    maxOp,
		Period: periodOp,
	}, nil
}

// buildDeprecatedDeclaration validates @deprecated("use ...") on a top-level
// function declaration and stores the message directly on Function.Deprecated.
func buildDeprecatedDeclaration(buildScope scope.BuilderScope, decl *AnnotatedDeclaration) error {
	if _, isFn := unwrapScope(buildScope).(*scope.FnScope); isFn {
		return &participle.ParseError{
			Pos: decl.Pos,
			Msg: "@deprecated can only annotate a top-level declaration",
		}
	}
	namedFn, ok := decl.Declaration.(*NamedFunction)
	if !ok {
		return &participle.ParseError{
			Pos: decl.Pos,
			Msg: "@deprecated annotation can only be applied to function declarations",
		}
	}
	if err := annotation.ValidateArgCount(annotation.Deprecated, len(decl.Annotation.Args)); err != nil {
		return &participle.ParseError{Pos: decl.Annotation.Pos, Msg: err.Error()}
	}
	message, err := deprecationMessage(decl.Annotation)
	if err != nil {
		return err
	}
	fnScope, err := buildFunction(buildScope, namedFn)
	if err != nil {
		return err
	}
	// Parsing never inspects Function.Deprecated (only linking does), so
	// attaching the message after buildFunction completes is equivalent.
	fnScope.SetDeprecated(message)
	return nil
}

// buildSurfaceDeclaration validates @material, @finish, or @surface on a
// top-level declaration and attaches the Surface directly to the built
// Function or Assignment.
func buildSurfaceDeclaration(
	buildScope scope.BuilderScope,
	annotName string,
	surfKind program.SurfaceKind,
	decl *AnnotatedDeclaration,
) error {
	pkgFileScope, ok := unwrapScope(buildScope).(*scope.PkgFileScope)
	if !ok {
		return &participle.ParseError{
			Pos: decl.Pos,
			Msg: fmt.Sprintf("@%s can only annotate a top-level declaration", annotName),
		}
	}

	switch inner := decl.Declaration.(type) {
	case *NamedFunction:
		if err := annotation.ValidateTarget(annotName, annotation.TargetFunction); err != nil {
			return &participle.ParseError{Pos: decl.Pos, Msg: err.Error()}
		}
		if err := annotation.ValidateArgCount(annotName, len(decl.Annotation.Args)); err != nil {
			return &participle.ParseError{Pos: decl.Annotation.Pos, Msg: err.Error()}
		}
		fnScope, err := buildFunction(buildScope, inner)
		if err != nil {
			return err
		}
		fnScope.SetSurface(makeSurface(decl.Pos, inner.Pos, string(inner.Name), surfKind))
		return nil

	case *Assignment:
		if len(inner.Names.Names) != 1 {
			return &participle.ParseError{
				Pos: decl.Pos,
				Msg: fmt.Sprintf("@%s annotates a single name, got %d", annotName, len(inner.Names.Names)),
			}
		}
		name := inner.Names.Names[0].Name
		if annotName == annotation.Material {
			return &participle.ParseError{
				Pos: decl.Pos,
				Msg: fmt.Sprintf(
					"@%s %q is a constant: a material is a record and its colour together, so an "+
						"@%s is a function returning both (\"%s() { return material.make(...), "+
						"[r, g, b]; }\"). A record with no albedo is a @%s",
					annotName, name, annotation.Material, name, annotation.Finish),
			}
		}
		if err := annotation.ValidateTarget(annotName, annotation.TargetAssignment); err != nil {
			return &participle.ParseError{Pos: decl.Pos, Msg: err.Error()}
		}
		if err := annotation.ValidateArgCount(annotName, len(decl.Annotation.Args)); err != nil {
			return &participle.ParseError{Pos: decl.Annotation.Pos, Msg: err.Error()}
		}
		if err := buildAssignment(buildScope, inner, nil); err != nil {
			return err
		}
		// Invariant: buildAssignment succeeded on pkgFileScope and appended the
		// new Assignment at the tail of pkgFileScope.File.Assignments.
		assigns := pkgFileScope.File.Assignments
		assigns[len(assigns)-1].Surface = makeSurface(decl.Pos, inner.Names.Names[0].Pos, name, surfKind)
		return nil

	default:
		return &participle.ParseError{
			Pos: decl.Pos,
			Msg: fmt.Sprintf("@%s can only annotate a variable assignment or a function declaration", annotName),
		}
	}
}

func makeSurface(atPos, symbolPos lexer.Position, symbol string, kind program.SurfaceKind) *program.Surface {
	end := posToLocation(symbolPos)
	end.Column += int32(len(symbol))
	end.Offset += int32(len(symbol))
	return &program.Surface{
		Start: posToLocation(atPos),
		End:   end,
		Kind:  kind,
	}
}

// deprecationMessage is the text of a @deprecated annotation: its one
// argument, which must be a string literal that says what to use instead.
func deprecationMessage(a *AnnotationDirective) (string, error) {
	bad := &participle.ParseError{
		Pos: a.Pos,
		Msg: "@deprecated takes a string saying what to use instead: @deprecated(\"use ...\")",
	}
	if len(a.Args) != 1 {
		return "", bad
	}
	expr := a.Args[0].Expr
	if expr == nil || expr.Value == nil || expr.Value.Left == nil || len(expr.Value.Right) > 0 {
		return "", bad
	}
	logicAnd := expr.Value.Left
	if len(logicAnd.Right) > 0 || logicAnd.Left == nil || logicAnd.Left.Right != nil ||
		logicAnd.Left.Left == nil || logicAnd.Left.Left.Right != nil ||
		logicAnd.Left.Left.Left == nil || len(logicAnd.Left.Left.Left.Right) > 0 ||
		logicAnd.Left.Left.Left.Left == nil || len(logicAnd.Left.Left.Left.Left.Right) > 0 {
		return "", bad
	}
	factor := logicAnd.Left.Left.Left.Left.Left
	if factor == nil || factor.Not || factor.Negative || len(factor.Modifiers) > 0 {
		return "", bad
	}
	str, ok := factor.Value.(*String)
	if !ok || str == nil {
		return "", bad
	}
	message, err := strconv.Unquote(str.Value)
	if err != nil || strings.TrimSpace(message) == "" {
		return "", bad
	}
	return message, nil
}
