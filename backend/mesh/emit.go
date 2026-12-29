package mesh

import (
	"encoding/base64"
	"encoding/binary"
	"fmt"
	"math"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/build"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/fidget"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/fidget/convert"
	"github.com/Gradient-Control-Laboratories/omega-core/program"
	"github.com/Gradient-Control-Laboratories/omega-core/program/meshasset"
	"github.com/Gradient-Control-Laboratories/omega-core/program/noise/spinodoid"
	"github.com/Gradient-Control-Laboratories/omega-core/program/progress"
)

// Output holds the generated binary STL mesh bytes and extracted triangle soup.
type Output struct {
	STL            []byte
	Vertices       []float32
	Triangles      []uint32
	SpinodoidCalls []spinodoid.Call
	SpinodoidMs    int64
}

// Option configures 3D mesh generation.
type Option func(*options)

type options struct {
	subdivision      int
	bbox             [6]float32
	hasBbox          bool
	padCells         int
	algo             string
	simplifyTol      float64
	hasSimplifyTol   bool
	remeshIterations *int
	creaseAngleDeg   float64
	targetEdgeLength float64
	remeshAdaptive   *bool
	time             float64
	meshOracles      []meshasset.MeshSdfOracle
	vdbOracles       []meshasset.VdbOracle
	progressFn       progress.Callback
	// bodies, when set, is the 1-based returns MeshBodies meshes (WithBodies).
	bodies map[int]bool
	// coatings and relief move each surface by its materials' coatings (their
	// builds) and their relief (WithDisplacement).
	coatings, relief bool
	// clip, when set, intersects the field with this box before meshing (withClip).
	clip    [6]float32
	hasClip bool
}

// DisplacementMargin is how far, in mm, a box worked out for a part (its
// returned .box, the box its field fills, its @scene) is grown for a displaced
// mesh (WithDisplacement): those boxes hold the field as built, and a
// material's height moves a surface out of them. It is the most a height
// should move a surface (material.withDisplacement). A box the caller names is
// meshed as given.
const DisplacementMargin = 3.0

// GrowBox is box grown by mm on every side.
func GrowBox(box [6]float32, mm float32) [6]float32 {
	return [6]float32{box[0] - mm, box[1] - mm, box[2] - mm, box[3] + mm, box[4] + mm, box[5] + mm}
}

// WithDisplacement meshes each surface moved by its materials' heights, as
// the CPU renderer draws it: coatings by the film each coat stands proud by
// (its build, material.withBuild), which is size, and relief by the marks on
// it, which are texture. Both off, the default, meshes the field as built, exactly as
// before. Relief finer than a cell of the mesh's octree is not resolved: it
// aliases, so it is for relief coarser than the cells. On noisy relief (a
// wood's pores) MDC can place vertices well outside their cells; marching
// cubes stays bounded on the same field.
func WithDisplacement(coatings, relief bool) Option {
	return func(o *options) {
		o.coatings, o.relief = coatings, relief
	}
}

// withClip has Mesh mesh the field intersected with box, max(f, the box's field), so a field that runs past the
// box is closed by the box's faces where it meets them. The mesh plan's composer uses it for a part Manifold is to
// combine, which must be closed.
func withClip(box [6]float32) Option {
	return func(o *options) {
		o.clip = box
		o.hasClip = true
	}
}

// clipTree is t intersected with box: max(t, max over the axes of |coordinate − centre| − half size).
func clipTree(t fidget.TreeIndex, box [6]float32) fidget.TreeIndex {
	axes := [3]fidget.TreeIndex{fidget.NewX(), fidget.NewY(), fidget.NewZ()}
	var outside fidget.TreeIndex
	for k, axis := range axes {
		centre := (float64(box[k]) + float64(box[k+3])) / 2
		half := (float64(box[k+3]) - float64(box[k])) / 2
		d := fidget.Sub(fidget.Abs(fidget.Sub(axis, fidget.NewConst(centre))), fidget.NewConst(half))
		if k == 0 {
			outside = d
		} else {
			outside = fidget.Max(outside, d)
		}
	}
	return fidget.Max(t, outside)
}

// WithProgress supplies a progress callback to report meshing progress.
func WithProgress(fn progress.Callback) Option {
	return func(o *options) {
		o.progressFn = fn
	}
}

// Progress is WithProgress.
//
// Deprecated: use WithProgress; Progress will be removed after a release.
func Progress(fn progress.Callback) Option {
	return WithProgress(fn)
}

// WithSubdivision sets the octree subdivision depth (default: 4).
func WithSubdivision(level int) Option {
	return func(o *options) {
		o.subdivision = level
	}
}

// Subdivision is WithSubdivision.
//
// Deprecated: use WithSubdivision; Subdivision will be removed after a release.
func Subdivision(level int) Option {
	return WithSubdivision(level)
}

// WithBbox sets the explicit world-space bounding box for meshing.
// If omitted, the bounding box is automatically derived from the program's @scene or AST bounds.
func WithBbox(bbox [6]float32) Option {
	return func(o *options) {
		o.bbox = bbox
		o.hasBbox = true
	}
}

// Bbox is WithBbox.
//
// Deprecated: use WithBbox; Bbox will be removed after a release.
func Bbox(bbox [6]float32) Option {
	return WithBbox(bbox)
}

// WithBboxPadCells grows the bounding box by cells of the mesh's own octree, at its subdivision, just before meshing
// (fidget.PadBbox): for a box that says where the part is, so a face lying on it falls inside the mesher's cells.
// The room halves with each level of subdivision. Zero, the default, meshes the box as given.
func WithBboxPadCells(cells int) Option {
	return func(o *options) {
		o.padCells = cells
	}
}

// WithAlgorithm selects the polygonization algorithm ("certified-mdc", "simplex", "mdc-repair", "mdc", or "marching-cubes").
func WithAlgorithm(algo string) Option {
	return func(o *options) {
		o.algo = algo
	}
}

// WithSimplifyTolerance configures post-meshing QEM decimation for the "simplex"
// algorithm. A positive value sets the maximum RMS plane error in world units (mm);
// 0 disables decimation and returns the raw simplex mesh; negative values select
// the automatic cell-scaled default. Ignored by non-simplex algorithms.
func WithSimplifyTolerance(tol float64) Option {
	return func(o *options) {
		o.simplifyTol = tol
		o.hasSimplifyTol = true
	}
}

// WithRemeshIterations configures Stage 3 remeshing iterations for "certified-mdc".
// 0 disables Stage 3 completely to output the raw Stage 1+2 certified MDC mesh;
// positive values run the planar-quadric QEM pre-pass followed by that many
// Botsch & Kobbelt isotropic remeshing passes; negative values select the default (5).
// Ignored by other algorithms.
func WithRemeshIterations(iterations int) Option {
	return func(o *options) {
		v := iterations
		o.remeshIterations = &v
	}
}

// WithCreaseAngle sets the sharp crease dihedral angle threshold in degrees for
// "certified-mdc" Stage 3 remeshing (default: 30°). Ignored by other algorithms.
func WithCreaseAngle(deg float64) Option {
	return func(o *options) {
		o.creaseAngleDeg = deg
	}
}

// WithTargetEdgeLength sets the target edge length L in world units (mm) for
// "certified-mdc" Stage 3 remeshing (0 derives it automatically from the mesh).
// Ignored by other algorithms.
func WithTargetEdgeLength(mm float64) Option {
	return func(o *options) {
		o.targetEdgeLength = mm
	}
}

// WithRemeshAdaptive enables or disables curvature-adaptive target edge sizing
// L(x) for "certified-mdc" Stage 3 remeshing (defaults to false, i.e. uniform
// edge length, when unset). Ignored by other algorithms.
func WithRemeshAdaptive(adaptive bool) Option {
	return func(o *options) {
		v := adaptive
		o.remeshAdaptive = &v
	}
}

// Algorithm is WithAlgorithm.
//
// Deprecated: use WithAlgorithm; Algorithm will be removed after a release.
func Algorithm(algo string) Option {
	return WithAlgorithm(algo)
}

// WithTime sets the animation timestamp for evaluating dynamic geometry (default: 0.0).
func WithTime(timeSec float64) Option {
	return func(o *options) {
		o.time = timeSec
	}
}

// Time is WithTime.
//
// Deprecated: use WithTime; Time will be removed after a release.
func Time(timeSec float64) Option {
	return WithTime(timeSec)
}

// WithMeshOracles registers BVH mesh SDF oracles before meshing.
func WithMeshOracles(oracles []meshasset.MeshSdfOracle) Option {
	return func(o *options) {
		o.meshOracles = oracles
	}
}

// MeshOracles is WithMeshOracles.
//
// Deprecated: use WithMeshOracles; MeshOracles will be removed after a release.
func MeshOracles(oracles []meshasset.MeshSdfOracle) Option {
	return WithMeshOracles(oracles)
}

// WithVdbOracles registers OpenVDB narrow-band level-set oracles before meshing.
func WithVdbOracles(oracles []meshasset.VdbOracle) Option {
	return func(o *options) {
		o.vdbOracles = oracles
	}
}

// VdbOracles is WithVdbOracles.
//
// Deprecated: use WithVdbOracles; VdbOracles will be removed after a release.
func VdbOracles(oracles []meshasset.VdbOracle) Option {
	return WithVdbOracles(oracles)
}

// DecodePackedTriangles unpacks base64+f32 triangle data (9 floats per triangle,
// no shared indexing) into flat (vertices, triangles) slices for oracle registration.
func DecodePackedTriangles(verticesB64 string) ([]float32, []uint32, error) {
	raw, err := base64.StdEncoding.DecodeString(verticesB64)
	if err != nil {
		return nil, nil, fmt.Errorf("decode verticesB64: %w", err)
	}
	if len(raw)%4 != 0 {
		return nil, nil, fmt.Errorf("vertex blob length %d not a multiple of 4 (f32)", len(raw))
	}
	floats := make([]float32, len(raw)/4)
	for i := range floats {
		bits := binary.LittleEndian.Uint32(raw[i*4 : i*4+4])
		floats[i] = math.Float32frombits(bits)
	}
	if len(floats)%9 != 0 {
		return nil, nil, fmt.Errorf("vertex count %d not a multiple of 9 floats (3 verts xyz per triangle)", len(floats))
	}
	vertCount := uint32(len(floats) / 3)
	indices := make([]uint32, vertCount)
	for i := range indices {
		indices[i] = uint32(i)
	}
	return floats, indices, nil
}

// RegisterMeshOracle uploads triangle data for a bvhSdf(assetID) leaf.
func RegisterMeshOracle(assetID uint32, vertices []float32, triangles []uint32) error {
	fidget.Lock()
	defer fidget.Unlock()
	return fidget.RegisterMeshOracle(assetID, vertices, triangles)
}

// RegisterVdbOracle bakes a narrow-band OpenVDB level set for vdbSdf(assetID).
func RegisterVdbOracle(assetID uint32, vertices []float32, triangles []uint32, voxelSize, halfBandVoxels float32) error {
	fidget.Lock()
	defer fidget.Unlock()
	return fidget.RegisterVdbOracle(assetID, vertices, triangles, voxelSize, halfBandVoxels)
}

// BakeAndExtractVdbWithProgress bakes a triangle soup into an OpenVDB level set,
// registers the oracle under assetID, samples it onto a uniform dense grid, and
// returns the packed dense-grid bytes.
func BakeAndExtractVdbWithProgress(
	assetID uint32,
	vertices []float32, triangles []uint32,
	voxelSize, halfBandVoxels float32,
	dimsX, dimsY, dimsZ uint32,
	progressFn func(completed, total uint32),
) ([]byte, error) {
	fidget.Lock()
	defer fidget.Unlock()
	return fidget.BakeAndExtractVdbWithProgress(assetID, vertices, triangles, voxelSize, halfBandVoxels, dimsX, dimsY, dimsZ, progressFn)
}

// ExtractVdbDenseBytes samples the registered VDB level set for assetID into a uniform dense grid.
func ExtractVdbDenseBytes(assetID, dimsX, dimsY, dimsZ uint32) ([]byte, error) {
	fidget.Lock()
	defer fidget.Unlock()
	return fidget.ExtractVdbDenseBytes(assetID, dimsX, dimsY, dimsZ)
}

// ExtractVdbLevelSet returns the level set registered under assetID as an encoded tape.VdbLevelSet message.
func ExtractVdbLevelSet(assetID uint32) ([]byte, error) {
	fidget.Lock()
	defer fidget.Unlock()
	return fidget.ExtractVdbLevelSet(assetID)
}

// BakeSpinodoids builds prog and returns the spinodoid table each of its gaborSpinodoid calls reads.
func BakeSpinodoids(prog *program.Program) (map[string]spinodoid.Baked, error) {
	if prog == nil || prog.Primary == nil {
		return nil, fmt.Errorf("program or primary package is nil")
	}
	var gslSource string
	if len(prog.Primary.Files) > 0 {
		gslSource = prog.Primary.Files[0].Source
	}
	d := convert.NewDelegate(gslSource)

	fidget.Lock()
	defer fidget.Unlock()
	defer fidget.Clear()

	if err := build.Build(d, convert.BuildCopy(prog), true); err != nil {
		return nil, build.ErrWithPkgSrc(prog, err)
	}
	return d.BakedSpinodoids(), nil
}

// Body is one top-level return of a program, meshed as its own solid in a
// multi-body export. Index is its 1-based return index.
type Body struct {
	Name  string
	Index int
	STL   []byte
}

// Mesh converts an assembled GSL program into a single watertight binary STL mesh.
// It automatically coordinates the underlying geometry engines:
//   - Uses the Fidget dual-contouring mesher for analytical SDF expressions.
//   - Uses the Manifold boolean engine for exact mesh booleans and imported mesh assets.
func Mesh(prog *program.Program, opts ...Option) ([]byte, error) {
	o := options{
		subdivision: 4,
		algo:        "marching-cubes",
		time:        0.0,
		bbox:        [6]float32{-10, -10, -10, 10, 10, 10},
	}
	for _, opt := range opts {
		if opt != nil {
			opt(&o)
		}
	}

	for _, mo := range o.meshOracles {
		if err := RegisterMeshOracle(mo.AssetID, mo.Vertices, mo.Triangles); err != nil {
			return nil, fmt.Errorf("mesh oracle %d register: %w", mo.AssetID, err)
		}
	}
	for _, vo := range o.vdbOracles {
		if err := RegisterVdbOracle(vo.AssetID, vo.Vertices, vo.Triangles, vo.VoxelSize, vo.HalfBandVoxels); err != nil {
			return nil, fmt.Errorf("vdb oracle %d register: %w", vo.AssetID, err)
		}
	}

	var internalProgress func(completed, total uint32, status string)
	if o.progressFn != nil {
		internalProgress = func(completed, total uint32, status string) {
			o.progressFn(status, completed, total)
		}
	}

	var stlBytes []byte
	var err error
	generate := func(treeIndices []fidget.TreeIndex, _ []string) error {
		if o.hasClip {
			clipped := make([]fidget.TreeIndex, len(treeIndices))
			for i, t := range treeIndices {
				clipped[i] = clipTree(t, o.clip)
			}
			treeIndices = clipped
		}
		stlOpts := fidget.STLOptions{
			RemeshIterations: o.remeshIterations,
			CreaseAngleDeg:   o.creaseAngleDeg,
			TargetEdgeLength: o.targetEdgeLength,
			RemeshAdaptive:   o.remeshAdaptive,
		}
		if o.hasSimplifyTol {
			tol := o.simplifyTol
			stlOpts.SimplifyTol = &tol
		}
		stlBytes, err = fidget.GenerateSTLWithOptions(treeIndices, o.subdivision, fidget.PadBbox(o.bbox, o.subdivision, o.padCells),
			o.algo, stlOpts, internalProgress)
		return err
	}
	if o.coatings || o.relief {
		err = convert.ToDisplacedTreesAtTime(prog, o.time, scale(o.coatings), scale(o.relief), generate)
	} else {
		err = convert.ToTreesAtTime(prog, o.time, generate)
	}
	return stlBytes, err
}

// MeshWithOutput meshes prog and returns the binary STL along with extracted triangle soup.
func MeshWithOutput(prog *program.Program, opts ...Option) (*Output, error) {
	stl, err := Mesh(prog, opts...)
	if err != nil {
		return nil, err
	}
	verts, tris, err := unpackSTLTriangles(stl)
	if err != nil {
		return nil, err
	}
	return &Output{
		STL:       stl,
		Vertices:  verts,
		Triangles: tris,
	}, nil
}

func unpackSTLTriangles(stl []byte) ([]float32, []uint32, error) {
	if len(stl) < 84 {
		return nil, nil, nil
	}
	n := int(binary.LittleEndian.Uint32(stl[80:84]))
	if n <= 0 || len(stl) < 84+n*50 {
		return nil, nil, nil
	}
	verts := make([]float32, 0, n*9)
	tris := make([]uint32, n*3)
	for i := 0; i < n; i++ {
		off := 84 + i*50 + 12
		for j := 0; j < 9; j++ {
			bits := binary.LittleEndian.Uint32(stl[off+j*4:])
			verts = append(verts, math.Float32frombits(bits))
		}
	}
	for i := range tris {
		tris[i] = uint32(i)
	}
	return verts, tris, nil
}

// scale is 1 for a height that is drawn, 0 for one that is not.
func scale(on bool) float64 {
	if on {
		return 1
	}
	return 0
}
