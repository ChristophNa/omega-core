package fidget

import (
	"fmt"
	"log"
	gotime "time"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/meshrepair"
)

// AlgorithmMDCRepair is Manifold Dual Contouring followed by a repair of the folds it leaves (meshrepair.Folds),
// guided by the field just meshed.
const AlgorithmMDCRepair = "mdc-repair"

// AlgorithmSimplex is the Quality-Guarded Simplex Mesher (bounded QEF, uniform-depth halo octree,
// 48-tet marching, unified ON == IN Shewchuk snapping, and crossing-guarded QEM post-decimation).
const AlgorithmSimplex = "simplex"

// AlgorithmCertifiedMDC is Adaptive Isotropic 2:1 Balanced Manifold Dual Contouring with
// Ju & Udeshi (2006) cell-contained crossing guarantee and exact-predicate visibility-kernel pullback.
const AlgorithmCertifiedMDC = "certified-mdc"

// SimplexSimplifyAuto selects the default cell-scaled QEM decimation tolerance
// (1% of the characteristic octree cell size) for AlgorithmSimplex.
const SimplexSimplifyAuto = -1.0

// SimplexSimplifyDisabled disables post-meshing decimation for AlgorithmSimplex,
// returning raw undecimated simplex output.
const SimplexSimplifyDisabled = 0.0

// PadBbox grows bbox by cells of an octree of depth subdivisionLevel over it, on every axis: room for a surface lying
// on the box to fall inside the mesher's cells. The room is the mesh's own cells, so it halves with each level. An
// axis of zero size takes its cell from the largest axis.
func PadBbox(bbox [6]float32, subdivisionLevel, cells int) [6]float32 {
	if cells <= 0 {
		return bbox
	}
	n := float32(int(1) << uint(subdivisionLevel))
	largest := float32(0)
	for k := 0; k < 3; k++ {
		largest = max(largest, bbox[k+3]-bbox[k])
	}
	for k := 0; k < 3; k++ {
		size := bbox[k+3] - bbox[k]
		if size <= 0 {
			size = largest
		}
		pad := float32(cells) * size / n
		bbox[k] -= pad
		bbox[k+3] += pad
	}
	return bbox
}

// GenerateSTL meshes the union of treeIndices into binary STL bytes using
// "marching-cubes", Manifold Dual Contouring ("mdc"), MDC with its folds
// repaired against the union's field (AlgorithmMDCRepair), or the
// Quality-Guarded Simplex Mesher (AlgorithmSimplex) with automatic cell-scaled
// QEM post-decimation.
// It assumes the caller holds fidget.Lock().
func GenerateSTL(
	treeIndices []TreeIndex,
	subdivisionLevel int,
	bbox [6]float32,
	algorithm string,
	progressFn func(completed, total uint32, status string),
) ([]byte, error) {
	return GenerateSTLWithSimplify(treeIndices, subdivisionLevel, bbox, algorithm, SimplexSimplifyAuto, progressFn)
}

// GenerateSTLWithSimplify is like GenerateSTL, additionally passing simplifyTol
// to AlgorithmSimplex (SimplexSimplifyAuto for automatic cell-scaled decimation,
// SimplexSimplifyDisabled for raw undecimated output, or a positive world-unit
// tolerance). Non-simplex algorithms ignore simplifyTol.
func GenerateSTLWithSimplify(
	treeIndices []TreeIndex,
	subdivisionLevel int,
	bbox [6]float32,
	algorithm string,
	simplifyTol float64,
	progressFn func(completed, total uint32, status string),
) ([]byte, error) {
	if len(treeIndices) == 0 {
		return nil, fmt.Errorf("no implicit shapes to mesh")
	}

	treeIndex := treeIndices[0]
	for i := 1; i < len(treeIndices); i++ {
		treeIndex = Min(treeIndex, treeIndices[i])
	}

	canvasIndex := BuildCanvas(treeIndex)

	var stlBytes []byte
	var err error
	switch algorithm {
	case "marching-cubes":
		marchingFn := func(completed, total uint32) {
			if progressFn != nil {
				progressFn(completed, total, "")
			}
		}
		log.Printf("marching cubes: depth=%d, bbox=%v", subdivisionLevel, bbox)
		stlBytes, err = MeshStlMarchingCubes(canvasIndex, subdivisionLevel, bbox, marchingFn)
		if err != nil {
			return nil, fmt.Errorf("marching cubes failed to generate stl: %v", err)
		}
	case AlgorithmSimplex:
		phaseNames := map[uint32]string{
			1: "Building simplex grid",
			2: "Extracting simplex mesh",
			3: "Writing STL",
		}
		phaseStart := gotime.Now()
		simplexFn := func(completed, total uint32) {
			if total != 0 {
				if progressFn != nil {
					progressFn(completed, total, "")
				}
				return
			}
			elapsed := gotime.Since(phaseStart)
			if name, ok := phaseNames[completed]; ok {
				if completed > 1 {
					log.Printf("simplex phase %d done in %s", completed-1, elapsed.Round(gotime.Millisecond))
				}
				if progressFn != nil {
					progressFn(completed, total, fmt.Sprintf("%s...", name))
				}
				phaseStart = gotime.Now()
			} else if completed == 4 {
				log.Printf("simplex phase 3 done in %s", elapsed.Round(gotime.Millisecond))
				if progressFn != nil {
					progressFn(completed, total, "Done")
				}
			}
		}
		stlBytes, err = MeshStlSimplexWithTolerance(canvasIndex, subdivisionLevel, bbox, simplifyTol, simplexFn)
		if err != nil {
			return nil, fmt.Errorf("simplex mesher failed to generate stl: %v", err)
		}
	case AlgorithmCertifiedMDC:
		phaseNames := map[uint32]string{
			1: "Building certified-mdc octree",
			2: "Certifying mesh",
			3: "Writing STL",
		}
		phaseStart := gotime.Now()
		certifiedFn := func(completed, total uint32) {
			if total != 0 {
				if progressFn != nil {
					progressFn(completed, total, "")
				}
				return
			}
			elapsed := gotime.Since(phaseStart)
			if name, ok := phaseNames[completed]; ok {
				if completed > 1 {
					log.Printf("certified-mdc phase %d done in %s", completed-1, elapsed.Round(gotime.Millisecond))
				}
				if progressFn != nil {
					progressFn(completed, total, fmt.Sprintf("%s...", name))
				}
				phaseStart = gotime.Now()
			} else if completed == 4 {
				log.Printf("certified-mdc phase 3 done in %s", elapsed.Round(gotime.Millisecond))
				if progressFn != nil {
					progressFn(completed, total, "Done")
				}
			}
		}
		stlBytes, err = MeshStlCertifiedMDC(canvasIndex, subdivisionLevel, bbox, certifiedFn)
		if err != nil {
			return nil, fmt.Errorf("certified-mdc mesher failed to generate stl: %v", err)
		}
	default:
		// MDC sends phase signals: (phase, 0) where total=0 means phase indicator.
		phaseNames := map[uint32]string{
			1: "Building octree",
			2: "Walking dual",
			3: "Writing STL",
		}
		phaseStart := gotime.Now()
		dualFn := func(completed, total uint32) {
			if total != 0 {
				if progressFn != nil {
					progressFn(completed, total, "")
				}
				return
			}
			elapsed := gotime.Since(phaseStart)
			if name, ok := phaseNames[completed]; ok {
				if completed > 1 {
					log.Printf("mdc phase %d done in %s", completed-1, elapsed.Round(gotime.Millisecond))
				}
				if progressFn != nil {
					progressFn(completed, total, fmt.Sprintf("%s...", name))
				}
				phaseStart = gotime.Now()
			} else if completed == 4 {
				log.Printf("mdc phase 3 done in %s", elapsed.Round(gotime.Millisecond))
				// With a repair to come, Done waits for it.
				if progressFn != nil && algorithm != AlgorithmMDCRepair {
					progressFn(completed, total, "Done")
				}
			}
		}
		stlBytes, err = MeshStl(canvasIndex, subdivisionLevel, bbox, dualFn)
		if err != nil {
			return nil, fmt.Errorf("manifold dual-contouring failed to generate stl: %v", err)
		}
		if algorithm == AlgorithmMDCRepair {
			if progressFn != nil {
				progressFn(0, 0, "Repairing folds...")
			}
			start := gotime.Now()
			field := func(xs, ys, zs []float32) ([]meshrepair.Sample, error) {
				grads, err := EvalGrad(canvasIndex, xs, ys, zs)
				if err != nil {
					return nil, err
				}
				out := make([]meshrepair.Sample, len(grads))
				for i, g := range grads {
					out[i] = meshrepair.Sample{Value: g.Value, Dx: g.Dx, Dy: g.Dy, Dz: g.Dz}
				}
				return out, nil
			}
			// A repair that cannot evaluate the field (the gradient's JIT can fail on a tape it can still mesh) leaves
			// the mesh as dual contouring made it.
			repaired, stats, err := meshrepair.Folds(stlBytes, field)
			if err != nil {
				log.Printf("mdc fold repair: not made, the mesh is left as dual contouring made it: %v", err)
			} else {
				log.Printf("mdc fold repair: backward triangles %d -> %d in %d passes (%d vertices moved), %s",
					stats.BackwardBefore, stats.BackwardAfter, stats.Passes, stats.Moved,
					gotime.Since(start).Round(gotime.Millisecond))
				stlBytes = repaired
			}
			if progressFn != nil {
				progressFn(4, 0, "Done")
			}
		}
	}
	return stlBytes, nil
}
