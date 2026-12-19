package codegen

import (
	"fmt"

	"github.com/Gradient-Control-Laboratories/omega-core/backend/wgsl/internal/wgsl"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/build"
	"github.com/Gradient-Control-Laboratories/omega-core/program"
)

// MeshSdfSlots tracks which imported mesh indices the current Module
// references via bvhSdf(i) or vdbSdf(i), and what densified slot number
// each was assigned. Slots are allocated in the order unique indices are
// first seen during a module walk — e.g. a program that uses bvhSdf(3)
// and bvhSdf(7) gets slots 0 and 1 respectively. Keeping slots contiguous
// keeps the browser-side binding layout tight regardless of how the user
// chose to index imports.
type MeshSdfSlots struct {
	byAssetIndex map[int]int // asset index → slot
	ordered      []*program.MeshSdfSlot
}

// NewMeshSdfSlotsFromProto converts pre-allocated protobuf MeshSdfSlot records
// into MeshSdfSlots without walking the AST or re-collecting mesh references.
func NewMeshSdfSlotsFromProto(protoSlots []*program.MeshSdfSlot) *MeshSdfSlots {
	s := &MeshSdfSlots{
		byAssetIndex: make(map[int]int),
	}
	for _, ps := range protoSlots {
		if ps == nil {
			continue
		}
		slot := int(ps.Slot)
		assetIdx := int(ps.AssetIndex)
		s.byAssetIndex[assetIdx] = slot
		s.ordered = append(s.ordered, ps)
	}
	return s
}

// Slot returns the shader binding slot number assigned to the given asset
// index, or (-1, false) if that index is never referenced by bvhSdf() or
// vdbSdf() in the module. Callers should report an error at the call site
// if this is false.
func (s *MeshSdfSlots) Slot(assetIndex int) (int, bool) {
	slot, ok := s.byAssetIndex[assetIndex]
	return slot, ok
}

// Ordered returns the slot-to-asset mapping in slot order (slot 0, slot 1, …).
// Intended for populating RenderResponse.MeshSdfSlots.
func (s *MeshSdfSlots) Ordered() []*program.MeshSdfSlot {
	return s.ordered
}

// Len returns the number of distinct mesh SDF slots referenced.
func (s *MeshSdfSlots) Len() int { return len(s.ordered) }

// SdShapeParamsSuffix returns the comma-prefixed parameter list that must be
// appended to the generated sdShape signature, one group per slot:
//
//	, sdfTex0: texture_3d<f32>, sdfSmp0: sampler, sdfBMin0: vec3<f32>, sdfBSize0: vec3<f32>
//	, sdfTex1: texture_3d<f32>, sdfSmp1: sampler, sdfBMin1: vec3<f32>, sdfBSize1: vec3<f32>
//
// Empty when no slots are present (no extra params added).
func (s *MeshSdfSlots) SdShapeParamsSuffix() string {
	if len(s.ordered) == 0 {
		return ""
	}
	var sb []byte
	for slot := 0; slot < len(s.ordered); slot++ {
		sb = append(sb, fmt.Appendf(nil,
			", sdfTex%d: texture_3d<f32>, sdfSmp%d: sampler, sdfBMin%d: vec3<f32>, sdfBSize%d: vec3<f32>",
			slot, slot, slot, slot)...)
	}
	return string(sb)
}

// MeshSdfExpr is the preview of a bvhSdf(index) or vdbSdf(index, ...) call:
// the sampled f32 distance of its slot at p, as one inline expression
// (meshSdfSampleWGSL).
type MeshSdfExpr struct {
	wgsl.Expression
	slot int
}

func NewMeshSdfExpr(op *program.Operand, slot int) *MeshSdfExpr {
	m := &MeshSdfExpr{slot: slot}
	m.Expression = wgsl.NewExprWithReads(op, wgsl.TypeF32, build.PrecedenceHighest, meshSdfSlotReads(slot)...)
	m.Expression.SetOuter(m)
	return m
}

// meshSdfSlotReads are the uniforms of a mesh slot, which the inline sample
// reads. The expression binds nothing of its own: a helper function (a
// remap's) keeps only the lets its return reads, and an expression's reads are
// fixed when it is built, before Codegen names any let, so a sample read
// inside a larger expression (2·bvhSdf(0) + 1 under a remap, an exact blend's
// operand) lost the lets it bound. p comes from the context (WithPExpr
// carries a rebound p's reads).
func meshSdfSlotReads(slot int) []string {
	return []string{
		fmt.Sprintf("sdfTex%d", slot), fmt.Sprintf("sdfSmp%d", slot),
		fmt.Sprintf("sdfBMin%d", slot), fmt.Sprintf("sdfBSize%d", slot),
	}
}

func (m *MeshSdfExpr) Codegen(ctx wgsl.CodegenContext) string {
	return meshSdfSampleWGSL(m.slot, ctx.P().WGSLName())
}

// BuildMeshSdfCall is the codegen for a bvhSdf(index) or
// vdbSdf(index, ...) builtin call. It returns a MeshSdfExpr, which evaluates
// to the sampled f32 distance.
//
// Precondition: the index argument is a literal non-negative integer, which
// the parser (buildBvhSdfCall / buildVdbSdfCall in
// agent/parser/internal/parser/build.go) already guarantees. The
// asset-index → slot mapping is looked up on the Delegate, which was
// populated at Module build time.
func (d *Delegate) BuildMeshSdfCall(
	op *program.Operand, fnCall *program.FnCall,
	expressions []build.Expression,
) (build.Expression, error) {
	slot, err := d.meshSdfSlot(fnCall)
	if err != nil {
		return nil, err
	}
	return NewMeshSdfExpr(op, slot), nil
}

// meshSdfSlot is the texture slot of the mesh a bvhSdf, vdbSdf or gradient call
// reads.
func (d *Delegate) meshSdfSlot(fnCall *program.FnCall) (int, error) {
	// vdbSdf shares this codegen path and may carry up to 3 arguments
	// (idx, voxelDivisor, halfBandVoxels); the trailing two are bake
	// hints consumed by the canvas agent and are irrelevant to the
	// WGSL preview sampler, which only needs the asset index.
	if len(fnCall.Arguments) < 1 || len(fnCall.Arguments) > 3 {
		return 0, fmt.Errorf("internal error: %s expected 1-3 arguments, got %d", fnCall.Reference.Name, len(fnCall.Arguments))
	}
	valOp, ok := fnCall.Arguments[0].T.(*program.Operand_Value)
	if !ok {
		return 0, fmt.Errorf("%s() first argument must be a literal integer index", fnCall.Reference.Name)
	}
	assetIndex := int(valOp.Value)
	if d.meshSdfSlots == nil {
		return 0, fmt.Errorf("internal error: mesh SDF slots not initialized")
	}
	slot, ok := d.meshSdfSlots.Slot(assetIndex)
	if !ok {
		return 0, fmt.Errorf("internal error: %s(%d) has no assigned slot", fnCall.Reference.Name, assetIndex)
	}
	return slot, nil
}

// meshSdfSampleWGSL is the sampled distance of slot at the position q (a WGSL
// vec3 expression), inline.
//
// The texture is clamped-sampled so the sample is well-defined everywhere:
// inside the bbox it is the real signed distance (can go negative); outside
// the bbox it is the boundary-cell value (always positive because the bake
// pads the bbox by 20% so the mesh never touches the grid boundary).
//
// Outside the bbox the SDF is extended by the triangle inequality: d(p, mesh)
// ≤ d(p, q) + d(q, mesh), where q is the closest bbox point to p, so the
// Euclidean distance to the bbox (0 inside it) is added to the sample. For
// convex meshes this bound is *exact* (a unit sphere mesh at origin with p on
// +x gives d = |p| - 1 = d(p, q) + d(q, mesh)), so offset surfaces like
// `bvhSdf(0) - 0.5` render as the true inflated shape instead of the
// rounded-cube artifact an earlier max(outside, sample) form produced. For
// non-convex meshes the bound is an upper bound, so a ray tracing past the
// bbox could overshoot the true surface — but the Quilez gradient correction
// handles the Lipschitz-1 gradient (gradient is a unit vector pointing outward
// from q plus a constant boundary-sample term) without issue, and the accuracy
// gain on typical mesh shapes is much more important than that edge case.
// Inside the bbox the added distance is exactly 0, so negative (in-mesh)
// values come through unchanged.
func meshSdfSampleWGSL(slot int, q string) string {
	bMin := fmt.Sprintf("sdfBMin%d", slot)
	bSize := fmt.Sprintf("sdfBSize%d", slot)
	sample := fmt.Sprintf(
		"textureSampleLevel(sdfTex%d, sdfSmp%d, clamp((%s - %s) / %s, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0).r",
		slot, slot, q, bMin, bSize)
	outside := fmt.Sprintf("length(max(vec3<f32>(0.0), max(%s - %s, %s - (%s + %s))))",
		bMin, q, q, bMin, bSize)
	return fmt.Sprintf("(%s + %s)", outside, sample)
}

// MeshSdfGradientExpr is the preview of bvhSdfGradient(i) / vdbSdfGradient(i,
// ...): central differences of the sampled grid, one texel either side along
// each axis. A texel is the finest step that sees the trilinear sample turn,
// so the preview's gradient is the grid's, as smooth as its bake; the exact one
// is the fidget path's.
//
// It is one inline expression, binding nothing. A helper function (a remap's)
// keeps only the lets its return reads, and the reads of an expression are
// fixed when it is built, before Codegen names any let; a gradient read inside
// a larger expression (an exact blend's normal) would lose lets of its own.
// The slot's uniforms are its reads; p comes from the context (WithPExpr
// carries a rebound p's).
type MeshSdfGradientExpr struct {
	wgsl.Expression
	slot int
}

func NewMeshSdfGradientExpr(op *program.Operand, slot int) *MeshSdfGradientExpr {
	m := &MeshSdfGradientExpr{slot: slot}
	m.Expression = wgsl.NewExprWithReads(op, wgsl.TypeVec3, build.PrecedenceHighest, meshSdfSlotReads(slot)...)
	m.Expression.SetOuter(m)
	return m
}

func (m *MeshSdfGradientExpr) Codegen(ctx wgsl.CodegenContext) string {
	slot := m.slot
	pName := ctx.P().WGSLName()
	h := fmt.Sprintf("(sdfBSize%d / vec3<f32>(textureDimensions(sdfTex%d, 0)))", slot, slot)
	axes := [3]string{
		fmt.Sprintf("vec3<f32>(%s.x, 0.0, 0.0)", h),
		fmt.Sprintf("vec3<f32>(0.0, %s.y, 0.0)", h),
		fmt.Sprintf("vec3<f32>(0.0, 0.0, %s.z)", h),
	}
	var diffs [3]string
	for k, e := range axes {
		diffs[k] = fmt.Sprintf("%s - %s",
			meshSdfSampleWGSL(slot, fmt.Sprintf("(%s + %s)", pName, e)),
			meshSdfSampleWGSL(slot, fmt.Sprintf("(%s - %s)", pName, e)))
	}
	return fmt.Sprintf("(vec3<f32>(%s, %s, %s) / (2.0 * %s))", diffs[0], diffs[1], diffs[2], h)
}

// BuildMeshSdfGradientCall is the codegen for bvhSdfGradient(index) or
// vdbSdfGradient(index, ...): the same slot as the field's, differenced.
func (d *Delegate) BuildMeshSdfGradientCall(
	op *program.Operand, fnCall *program.FnCall,
	expressions []build.Expression,
) (build.Expression, error) {
	slot, err := d.meshSdfSlot(fnCall)
	if err != nil {
		return nil, err
	}
	return NewMeshSdfGradientExpr(op, slot), nil
}
