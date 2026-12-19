package property

import (
	"fmt"
	"math"
	"testing"

	"github.com/Gradient-Control-Laboratories/omega-core/program"
)

// standInCalls evaluates, in the test evaluator, builtins whose real values
// come from an oracle: here the mesh distance fields and their gradients,
// played by a smooth field with a known gradient, f(p) = |p - c| - 1 +
// k·x·y, read at the implicit p. It is not a distance (its gradient is not a
// unit vector), which is the point: the rules must hold for whatever field the
// oracle is, and a second derivative must turn.
var standInCalls = map[string]func(args [][]float64, vars map[string][]float64) ([]float64, error){
	"bvhSdf":               standInField(1),
	"vdbSdf":               standInField(3),
	program.BvhSdfGradient: standInGradient(1),
	program.VdbSdfGradient: standInGradient(3),
}

var standInCentre = [3]float64{0.2, -0.1, 0.3}

// fromStandInCentre is the offset r = (x, y, z) − centre the stand-in's sphere
// term reads.
func fromStandInCentre(x, y, z float64) []float64 {
	return []float64{x - standInCentre[0], y - standInCentre[1], z - standInCentre[2]}
}

const standInTwist = 0.1

func standInArgs(arity int, args [][]float64, vars map[string][]float64) ([]float64, error) {
	if len(args) != arity {
		return nil, fmt.Errorf("stand-in: %d arguments, want %d", len(args), arity)
	}
	p, ok := vars[program.PVarName]
	if !ok || len(p) != 3 {
		return nil, fmt.Errorf("stand-in: p unbound")
	}
	return p, nil
}

func standInField(arity int) func([][]float64, map[string][]float64) ([]float64, error) {
	return func(args [][]float64, vars map[string][]float64) ([]float64, error) {
		p, err := standInArgs(arity, args, vars)
		if err != nil {
			return nil, err
		}
		r := fromStandInCentre(p[0], p[1], p[2])
		return []float64{vecLen(r) - 1 + standInTwist*p[0]*p[1]}, nil
	}
}

func standInGradient(arity int) func([][]float64, map[string][]float64) ([]float64, error) {
	return func(args [][]float64, vars map[string][]float64) ([]float64, error) {
		p, err := standInArgs(arity, args, vars)
		if err != nil {
			return nil, err
		}
		r := fromStandInCentre(p[0], p[1], p[2])
		l := vecLen(r)
		return []float64{r[0]/l + standInTwist*p[1], r[1]/l + standInTwist*p[0], r[2] / l}, nil
	}
}

// meshPoints stay clear of the stand-in's centre, where its gradient is
// undefined, under every remap below.
var meshPoints = []point{{1.3, -0.4, 0.8, 0.3}, {-0.7, 1.1, -0.5, 0.9}, {0.6, 0.5, -1.4, -0.6}}

// movedBy is the coordinate a mesh placed by time reads: turned about z by
// time and slid along x by it, q = R(time)·p + [time, 0, 0].
func movedBy() *program.Operand {
	x, y, z, t := ref(program.XVarName), ref(program.YVarName), ref(program.ZVarName), ref(program.TimeVarName)
	c, s := un(program.Operation_COS, t), un(program.Operation_SIN, t)
	return nary(program.Operation_COLLECT,
		add(sub(mul(c, x), mul(s, y)), t),
		add(mul(s, x), mul(c, y)),
		z)
}

// checkSpatial compares each axis tangent of target with a central difference.
func checkSpatial(t *testing.T, d *derivative, target *program.Operand) {
	t.Helper()
	checkSpatialWithin(t, d, target, closeEnough)
}

// checkSpatialWithin is checkSpatial with near deciding whether a tangent is
// close enough to the central difference.
func checkSpatialWithin(t *testing.T, d *derivative, target *program.Operand, near func(analytic, numeric float64) bool) {
	t.Helper()
	for k := 0; k < 3; k++ {
		deriv, err := d.axisTangent(target, k)
		if err != nil {
			t.Fatalf("axis %d: %v", k, err)
		}
		for _, pt := range meshPoints {
			analytic := evalScalar(t, deriv, pt)
			numeric := fdSpatial(t, target, pt, k)
			if !near(analytic, numeric) {
				t.Errorf("axis %d at %+v: analytic=%v finite-diff=%v", k, pt, analytic, numeric)
			}
		}
	}
}

// TestMeshSdfSpatial: .dp of a mesh field is its gradient builtin, for both
// fields, the vdbSdf one keeping the bake hints that select its level set.
func TestMeshSdfSpatial(t *testing.T) {
	d := newDerivative()
	checkSpatial(t, d, sub(call("bvhSdf", num(0)), num(0.5)))
	checkSpatial(t, d, mul(num(2), call("vdbSdf", num(1), num(128), num(4))))

	deriv, err := d.axisTangent(call("bvhSdf", num(0)), 0)
	if err != nil {
		t.Fatal(err)
	}
	if !containsCall(deriv, program.BvhSdfGradient) {
		t.Errorf("bvhSdf's x tangent does not read bvhSdfGradient:\n%s", deriv.PrettyPrint(0))
	}
}

// TestMeshSdfRemapped: a mesh placed by a remap (here turned and slid by time)
// is read at the remap's coordinate, and its derivatives take the chain rule
// through it: in time, the design velocity of a mesh placed by a parameter,
// and in space.
func TestMeshSdfRemapped(t *testing.T) {
	d := newDerivative()
	for _, field := range []*program.Operand{
		call("bvhSdf", num(0)),
		call("vdbSdf", num(0), num(64), num(3)),
	} {
		target := nary(program.Operation_REMAP, field, movedBy())
		deriv, err := d.temporal(target)
		if err != nil {
			t.Fatalf("temporal: %v", err)
		}
		for _, pt := range meshPoints {
			analytic := evalScalar(t, deriv, pt)
			numeric := fdTime(t, target, pt)
			if !closeEnough(analytic, numeric) {
				t.Errorf("d/dtime at %+v: analytic=%v finite-diff=%v", pt, analytic, numeric)
			}
		}
		checkSpatial(t, d, target)
	}
}

// TestMeshSdfStaysPut: a mesh nothing moves has a zero derivative in anything
// but space, and it is the literal zero, so it costs nothing downstream.
func TestMeshSdfStaysPut(t *testing.T) {
	d := newDerivative()
	for _, target := range []*program.Operand{
		call("bvhSdf", num(0)),
		call(program.BvhSdfGradient, num(0)),
		nary(program.Operation_REMAP, call("vdbSdf", num(2)),
			nary(program.Operation_COLLECT, add(ref(program.XVarName), num(1)), ref(program.YVarName), ref(program.ZVarName))),
	} {
		deriv, err := d.temporal(target)
		if err != nil {
			t.Fatalf("temporal: %v", err)
		}
		if !isZeroLit(deriv) {
			t.Errorf("d/dtime of a fixed mesh is not literal zero:\n%s", deriv.PrettyPrint(0))
		}
	}
}

// TestMeshSdfGradientDerivative: the gradient's own derivative (a second
// derivative of the field, which an exact blend's .dp needs, since the blend
// reads its operands' normals) is a central difference along p's tangent,
// close to the true one where the field is smooth.
func TestMeshSdfGradientDerivative(t *testing.T) {
	d := newDerivative()
	weights := nary(program.Operation_COLLECT, num(1), num(-2), num(0.5))
	for _, target := range []*program.Operand{
		call("dot", call(program.BvhSdfGradient, num(0)), weights),
		nary(program.Operation_REMAP, call("dot", call(program.VdbSdfGradient, num(0), num(64), num(3)), weights), movedBy()),
	} {
		// The rule's own step is about 1e-3 of the distance: second order,
		// so ~1e-6 here.
		checkSpatialWithin(t, d, target, func(analytic, numeric float64) bool {
			return math.Abs(analytic-numeric) <= 1e-4*(1+math.Abs(numeric))
		})
	}
}

// TestMeshSdfGradientDerivativeScale: the gradient's derivative does not
// assume a unit. A model drawn in metres reads a mesh whose features are a
// thousandth of the size, which is what q = k·p does to the stand-in at
// k = 1000; and a remap's tangent carries its own length (k here, the
// distance from the axis for a rotation), which the step must not take on.
// The rule is held to the stand-in's exact Hessian, k·H(q)·w.
func TestMeshSdfGradientDerivativeScale(t *testing.T) {
	d := newDerivative()
	weights := []float64{1, -2, 0.5}
	w := nary(program.Operation_COLLECT, num(weights[0]), num(weights[1]), num(weights[2]))
	for _, k := range []float64{1e3, 1e-3} {
		scaled := nary(program.Operation_COLLECT,
			mul(num(k), ref(program.XVarName)), mul(num(k), ref(program.YVarName)), mul(num(k), ref(program.ZVarName)))
		target := nary(program.Operation_REMAP, call("dot", call(program.BvhSdfGradient, num(0)), w), scaled)
		for axis := 0; axis < 3; axis++ {
			deriv, err := d.axisTangent(target, axis)
			if err != nil {
				t.Fatalf("k=%g axis %d: %v", k, axis, err)
			}
			for _, q := range meshPoints {
				pt := point{q.x / k, q.y / k, q.z / k, q.time}
				want := k * standInHessianRow(q, weights, axis)
				got := evalScalar(t, deriv, pt)
				if math.Abs(got-want) > 1e-5*(1+math.Abs(want)) {
					t.Errorf("k=%g axis %d at q=%+v: rule=%v exact=%v", k, axis, q, got, want)
				}
			}
		}
	}
}

// standInHessianRow is Σ_i w_i ∂g_i/∂q_axis for the stand-in's gradient g =
// r/|r| + twist·(y, x, 0), r = q − centre.
func standInHessianRow(q point, w []float64, axis int) float64 {
	r := fromStandInCentre(q.x, q.y, q.z)
	l := vecLen(r)
	twist := [3][3]float64{{0, 1, 0}, {1, 0, 0}, {0, 0, 0}}
	sum := 0.0
	for i := 0; i < 3; i++ {
		h := -r[i] * r[axis] / (l * l * l)
		if i == axis {
			h += 1 / l
		}
		sum += w[i] * (h + standInTwist*twist[i][axis])
	}
	return sum
}

func containsCall(op *program.Operand, name string) bool {
	switch v := op.T.(type) {
	case *program.Operand_FnCall:
		if v.FnCall.Reference.Name == name {
			return true
		}
		for _, a := range v.FnCall.Arguments {
			if containsCall(a, name) {
				return true
			}
		}
	case *program.Operand_Expression:
		for _, o := range v.Expression.Operands {
			if containsCall(o, name) {
				return true
			}
		}
	}
	return false
}
