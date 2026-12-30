package meshcheck

import (
	"math"
	"strings"
)

// CorpusCategory groups fixtures in the canonical engineering meshing corpus.
type CorpusCategory string

const (
	CategoryPrimitive   CorpusCategory = "primitive"
	CategoryRepro       CorpusCategory = "repro"
	CategoryEngineering CorpusCategory = "engineering"
)

// BodyExpectation holds per-body reference volume and quality/fidelity gates or
// ratchets for a corpus entry. Zero-valued float thresholds and negative int
// thresholds are unchecked.
type BodyExpectation struct {
	// Name is a clean human-readable body identifier (for multi-body files such
	// as conrod's "rod"/"cap" or gears' "gear1"/"gear2"; "" for single-body files).
	Name string
	// Expr is the top-level GSL expression name to evaluate for field fidelity
	// ("" defaults to the body's return expression in return order).
	Expr string
	// WantVol is the reference volume in mm^3 (0 = unchecked).
	WantVol float64
	// VolRelTol is the maximum allowed relative volume error (e.g. 0.02 = 2%).
	VolRelTol float64

	// FEA quality gates (applied on default Stage 1+2+3 certified-mdc).
	MinAngleDeg float64 // minimum allowed triangle interior angle in degrees (0 = unchecked)
	P01AngleDeg float64 // minimum allowed 1st-percentile triangle angle in degrees (0 = unchecked)
	MaxAspect   float64 // maximum allowed aspect ratio max_edge/min_altitude (0 = unchecked)
	P99Aspect   float64 // maximum allowed 99th-percentile aspect ratio (0 = unchecked)

	// Field fidelity gates / ratchets.
	MaxSurfErrP95  float64 // maximum allowed vertex |f|/|∇f| p95 in mm (0 = unchecked)
	MaxSurfErrMax  float64 // maximum allowed vertex |f|/|∇f| max in mm (0 = unchecked)
	MaxTilted20Pct float64 // maximum allowed percentage of triangles tilted >20° off ∇f(centroid) (0 = unchecked)
	// MaxInvertedTris is the maximum allowed SDF-normal-inverted triangles
	// (n_tri · ∇f(centroid) <= 0). Negative values disable the check; 0 enforces zero.
	MaxInvertedTris int
	// MaxSmoothTilted60 is the maximum allowed smooth-region triangles tilted >60°.
	// Negative values disable the check; 0 enforces zero.
	MaxSmoothTilted60 int

	// Analytical primitive fidelity gates / ratchets (when Primitive.Kind != PrimitiveNone).
	MaxOffPlane10   int     // ceiling on triangles >10° off analytical planes (-1 = unchecked)
	MaxOffPlane20   int     // ceiling on triangles >20° off analytical planes (-1 = unchecked)
	MaxCornerErr    float64 // ceiling on worst analytical corner distance error in mm (0 = unchecked)
	MaxRimMedErr    float64 // ceiling on cylinder sharp-rim median deviation in mm (0 = unchecked)
	MaxRimMaxErr    float64 // ceiling on cylinder sharp-rim max deviation in mm (0 = unchecked)
	MaxApexBlunting float64 // ceiling on wedge knife-edge maxX blunting in mm (0 = unchecked)

	// DefectRatchetNote documents a known defect ceiling (e.g. TODO(#24)) when
	// a ratchet is looser than the long-term target.
	DefectRatchetNote string
}

// CorpusEntry describes one canonical .gsl fixture in the engineering meshing
// corpus shared by tool/meshreview and automated regression tests.
type CorpusEntry struct {
	Name        string
	Category    CorpusCategory
	Path        string // repository-relative path to the .gsl file
	Subdivision int    // canonical octree subdivision depth
	BBox        string // explicit --bbox argument, or "" for document default (@scene / auto)
	Primitive   PrimitiveSpec
	Bodies      []BodyExpectation
}

// BodySpecByIndex returns the BodyExpectation matching bodyName or positional
// return index bIdx (for multi-body files whose anonymous return expressions do
// not carry simple variable names).
func (e CorpusEntry) BodySpecByIndex(bodyName string, bIdx int) (BodyExpectation, bool) {
	if len(e.Bodies) == 0 {
		return BodyExpectation{}, false
	}
	if len(e.Bodies) == 1 && (e.Bodies[0].Name == "" || e.Bodies[0].Name == bodyName) {
		return e.Bodies[0], true
	}
	for _, b := range e.Bodies {
		if b.Name != "" && b.Name == bodyName {
			return b, true
		}
	}
	if bIdx >= 0 && bIdx < len(e.Bodies) {
		return e.Bodies[bIdx], true
	}
	return BodyExpectation{}, false
}

func wedgeVolume(angleDeg float64) float64 {
	halfRad := 0.5 * angleDeg * math.Pi / 180.0
	return 12.0 * 12.0 * math.Tan(halfRad) * 10.0
}

// EngineeringCorpus returns the single canonical engineering meshing corpus
// covering analytical sharp-feature primitives, isolated CAD torture repros,
// and representative real engineering CAD parts.
//
// Gate values are calibrated against the default certified-mdc Stage 1+2+3
// pipeline. Known tilted-primitive and acute-wedge Stage 3 defects carry
// explicit ratchet ceilings linked to issue #24 so regressions fail immediately
// and #24 tightens them cleanly.
func EngineeringCorpus() []CorpusEntry {
	cubeTilt := [3]float64{0.41, 0.63, 0.27}
	wedgeTilt := [3]float64{0.22, -0.35, 0.19}
	cylVol := math.Pi * 5.3 * 5.3 * 6.2

	return []CorpusEntry{
		// 1. Analytical sharp-feature primitives
		{
			Name:        "cube",
			Category:    CategoryPrimitive,
			Path:        "examples/proof/cube.gsl",
			Subdivision: 5,
			BBox:        "-20,-20,-20,20,20,20",
			Primitive: PrimitiveSpec{
				Kind:     PrimitiveCube,
				HalfSize: 10.0,
			},
			Bodies: []BodyExpectation{{
				WantVol:           8000.0,
				VolRelTol:         0.002,
				MinAngleDeg:       25.0,
				P01AngleDeg:       35.0,
				MaxAspect:         4.0,
				P99Aspect:         2.5,
				MaxSurfErrP95:     0.001,
				MaxSurfErrMax:     0.005,
				MaxTilted20Pct:    0.05,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     0,
				MaxOffPlane20:     0,
				MaxCornerErr:      0.005,
			}},
		},
		{
			Name:        "tilted_cube",
			Category:    CategoryPrimitive,
			Path:        "examples/proof/tilted_cube.gsl",
			Subdivision: 5,
			BBox:        "-20,-20,-20,20,20,20",
			Primitive: PrimitiveSpec{
				Kind:     PrimitiveCube,
				HalfSize: 10.0,
				RotEuler: cubeTilt,
			},
			Bodies: []BodyExpectation{{
				WantVol:           8000.0,
				VolRelTol:         0.005,
				MinAngleDeg:       20.0,
				P01AngleDeg:       35.0,
				MaxAspect:         4.5,
				P99Aspect:         2.5,
				MaxSurfErrP95:     0.002,
				MaxSurfErrMax:     0.01,
				MaxTilted20Pct:    0.05,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     0,
				MaxOffPlane20:     0,
				MaxCornerErr:      0.01,
			}},
		},
		{
			Name:        "cylinder",
			Category:    CategoryPrimitive,
			Path:        "examples/proof/cylinder.gsl",
			Subdivision: 5,
			BBox:        "-8,-8,-8,8,8,8",
			Primitive: PrimitiveSpec{
				Kind:       PrimitiveCylinder,
				Radius:     5.3,
				HalfHeight: 3.1,
			},
			Bodies: []BodyExpectation{{
				WantVol:           cylVol,
				VolRelTol:         0.01,
				MinAngleDeg:       20.0,
				P01AngleDeg:       30.0,
				MaxAspect:         5.0,
				P99Aspect:         3.0,
				MaxSurfErrP95:     0.002,
				MaxSurfErrMax:     0.01,
				MaxTilted20Pct:    0.05,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     0,
				MaxOffPlane20:     0,
				MaxRimMedErr:      0.005,
				MaxRimMaxErr:      0.01,
			}},
		},
		{
			Name:        "tilted_cylinder",
			Category:    CategoryPrimitive,
			Path:        "examples/proof/tilted_cylinder.gsl",
			Subdivision: 5,
			BBox:        "-8,-8,-8,8,8,8",
			Primitive: PrimitiveSpec{
				Kind:       PrimitiveCylinder,
				Radius:     5.3,
				HalfHeight: 3.1,
				RotEuler:   cubeTilt,
			},
			Bodies: []BodyExpectation{{
				WantVol:           cylVol,
				VolRelTol:         0.01,
				MinAngleDeg:       20.0,
				P01AngleDeg:       35.0,
				MaxAspect:         5.0,
				P99Aspect:         2.5,
				MaxSurfErrP95:     0.005,
				MaxSurfErrMax:     0.02,
				MaxTilted20Pct:    0.05,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     5,
				MaxOffPlane20:     0,
				MaxRimMedErr:      0.005,
				MaxRimMaxErr:      0.05,
			}},
		},
		{
			Name:        "tilted_wedge_60",
			Category:    CategoryPrimitive,
			Path:        "examples/proof/tilted_wedge_60.gsl",
			Subdivision: 5,
			BBox:        "-16,-16,-16,16,16,16",
			Primitive: PrimitiveSpec{
				Kind:     PrimitiveWedge,
				AngleDeg: 60.0,
				ApexX:    6.0,
				BackX:    -6.0,
				HalfZ:    5.0,
				RotEuler: wedgeTilt,
			},
			Bodies: []BodyExpectation{{
				WantVol:           wedgeVolume(60.0),
				VolRelTol:         0.005,
				MinAngleDeg:       20.0,
				P01AngleDeg:       35.0,
				MaxAspect:         5.0,
				P99Aspect:         2.5,
				MaxSurfErrP95:     0.005,
				MaxSurfErrMax:     0.10,
				MaxTilted20Pct:    0.05,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: -1,
				MaxOffPlane10:     30,
				MaxOffPlane20:     5,
				MaxCornerErr:      0.01,
				MaxApexBlunting:   0.01,
			}},
		},
		{
			Name:        "tilted_wedge_30",
			Category:    CategoryPrimitive,
			Path:        "examples/proof/tilted_wedge_30.gsl",
			Subdivision: 5,
			BBox:        "-16,-16,-16,16,16,16",
			Primitive: PrimitiveSpec{
				Kind:     PrimitiveWedge,
				AngleDeg: 30.0,
				ApexX:    6.0,
				BackX:    -6.0,
				HalfZ:    5.0,
				RotEuler: wedgeTilt,
			},
			Bodies: []BodyExpectation{{
				WantVol:        wedgeVolume(30.0),
				VolRelTol:      0.005,
				MinAngleDeg:    4.0,
				P01AngleDeg:    30.0,
				MaxAspect:      25.0,
				P99Aspect:      3.0,
				MaxSurfErrP95:  0.005,
				MaxSurfErrMax:  0.12,
				MaxTilted20Pct: 0.80,
				// Observed after #24: 9,246 tris (down 6x from 56,702), Inv=0, OffPlane10=70, OffPlane20=38, MaxCornerErr=0.0688 mm, Blunt=0.0000 mm.
				MaxInvertedTris:   0,
				MaxSmoothTilted60: -1,
				MaxOffPlane10:     95,
				MaxOffPlane20:     60,
				MaxCornerErr:      0.10,
				MaxApexBlunting:   0.01,
				DefectRatchetNote: "TODO(#24-followup): eliminate residual Stage 2 acute-tip micro-comb along tilted 30° knife-edge (OffPlane10/20 -> 0, CornerErr -> <0.02 mm, minAngle >= 15°)",
			}},
		},
		{
			Name:        "tilted_wedge_10",
			Category:    CategoryPrimitive,
			Path:        "examples/proof/tilted_wedge_10.gsl",
			Subdivision: 5,
			BBox:        "-16,-16,-16,16,16,16",
			Primitive: PrimitiveSpec{
				Kind:     PrimitiveWedge,
				AngleDeg: 10.0,
				ApexX:    6.0,
				BackX:    -6.0,
				HalfZ:    5.0,
				RotEuler: wedgeTilt,
			},
			Bodies: []BodyExpectation{{
				WantVol:   wedgeVolume(10.0),
				VolRelTol: 0.02,
				// Note: #24 eliminated the 187k-tri flat-face over-refinement
				// blowup (187,604 -> 13,178 tris, 14.2x smaller) while cutting
				// absolute OffPlane20 2.6x (2,369 -> 919), CornerErr 5.4x
				// (0.427 -> 0.079 mm), Blunt -> 0.0000 mm, and Inv 190 -> 0.
				// Because flat faces are no longer 14x over-tessellated, the
				// residual d=9 acute knife-edge band forms a higher fraction of
				// total triangles (affecting P01/P99 and T20% percentages).
				MinAngleDeg:       0.8,
				P01AngleDeg:       10.0,
				MaxAspect:         80.0,
				P99Aspect:         7.0,
				MaxSurfErrP95:     0.005,
				MaxSurfErrMax:     0.08,
				MaxTilted20Pct:    9.00,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: -1,
				MaxOffPlane10:     1450,
				MaxOffPlane20:     1100,
				MaxCornerErr:      0.12,
				MaxApexBlunting:   0.01,
				DefectRatchetNote: "TODO(#24-followup): eliminate residual d=9 Stage 2 split-cell comb along tilted 10° knife-edge (OffPlane10/20, CornerErr, minAngle)",
			}},
		},
		{
			Name:        "tilted_wedge_05",
			Category:    CategoryPrimitive,
			Path:        "examples/proof/tilted_wedge_05.gsl",
			Subdivision: 5,
			BBox:        "-16,-16,-16,16,16,16",
			Primitive: PrimitiveSpec{
				Kind:     PrimitiveWedge,
				AngleDeg: 5.0,
				ApexX:    6.0,
				BackX:    -6.0,
				HalfZ:    5.0,
				RotEuler: wedgeTilt,
			},
			Bodies: []BodyExpectation{{
				WantVol:   wedgeVolume(5.0),
				VolRelTol: 0.035,
				// Note: #24 cut triangle count 7.2x (161,032 -> 22,422 tris),
				// absolute OffPlane20 2.2x (4,425 -> 1,987), Blunt -> 0.0000 mm,
				// and Inv 286 -> 0; percentage/percentile metrics reflect the
				// smaller flat-face denominator around the d=9 knife-edge band.
				P01AngleDeg:       10.0,
				P99Aspect:         7.5,
				MaxSurfErrP95:     0.005,
				MaxSurfErrMax:     0.08,
				MaxTilted20Pct:    11.50,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: -1,
				MaxOffPlane10:     2900,
				MaxOffPlane20:     2300,
				MaxCornerErr:      0.22,
				MaxApexBlunting:   0.01,
				DefectRatchetNote: "TODO(#24-followup): eliminate residual d=9 Stage 2 split-cell comb along tilted 5° knife-edge (OffPlane10/20, CornerErr, minAngle)",
			}},
		},

		// 2. Isolated CAD torture repros
		{
			Name:        "sliver_rim",
			Category:    CategoryRepro,
			Path:        "examples/proof/sliver_rim.gsl",
			Subdivision: 6,
			BBox:        "2,14,-13,28,40,13",
			Bodies: []BodyExpectation{{
				MinAngleDeg:       15.0,
				P01AngleDeg:       35.0,
				MaxAspect:         10.0,
				P99Aspect:         3.0,
				MaxSurfErrP95:     0.005,
				MaxSurfErrMax:     0.02,
				MaxTilted20Pct:    0.10,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
			}},
		},
		{
			Name:        "inner_fillet_pocket",
			Category:    CategoryRepro,
			Path:        "examples/proof/inner_fillet_pocket.gsl",
			Subdivision: 6,
			BBox:        "0,-35,-35,70,35,35",
			Bodies: []BodyExpectation{{
				MinAngleDeg:       15.0,
				P01AngleDeg:       30.0,
				MaxAspect:         10.0,
				P99Aspect:         3.0,
				MaxSurfErrP95:     0.01,
				MaxSurfErrMax:     0.03,
				MaxTilted20Pct:    0.10,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
			}},
		},
		{
			Name:        "bolt_seat_sliver",
			Category:    CategoryRepro,
			Path:        "examples/mechanical/bolt_seat_sliver.gsl",
			Subdivision: 6,
			Bodies: []BodyExpectation{{
				MinAngleDeg:       15.0,
				P01AngleDeg:       30.0,
				MaxAspect:         10.0,
				P99Aspect:         3.0,
				MaxSurfErrP95:     0.01,
				MaxSurfErrMax:     0.05,
				MaxTilted20Pct:    0.10,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
			}},
		},

		// 3. Real engineering CAD parts
		{
			Name:        "conrod",
			Category:    CategoryEngineering,
			Path:        "examples/mechanical/conrod.gsl",
			Subdivision: 7,
			Bodies: []BodyExpectation{
				{
					Name:              "rod",
					Expr:              "rod",
					WantVol:           41161.8,
					VolRelTol:         0.02,
					MinAngleDeg:       15.0,
					P01AngleDeg:       30.0,
					MaxAspect:         10.0,
					P99Aspect:         3.0,
					MaxSurfErrP95:     0.015,
					MaxSurfErrMax:     0.03,
					MaxTilted20Pct:    0.15,
					MaxInvertedTris:   0,
					MaxSmoothTilted60: 0,
					MaxOffPlane10:     -1,
					MaxOffPlane20:     -1,
				},
				{
					Name:              "cap",
					Expr:              "cap",
					WantVol:           14914.9,
					VolRelTol:         0.02,
					MinAngleDeg:       15.0,
					P01AngleDeg:       30.0,
					MaxAspect:         10.0,
					P99Aspect:         3.0,
					MaxSurfErrP95:     0.015,
					MaxSurfErrMax:     0.03,
					MaxTilted20Pct:    0.15,
					MaxInvertedTris:   0,
					MaxSmoothTilted60: 0,
					MaxOffPlane10:     -1,
					MaxOffPlane20:     -1,
				},
			},
		},
		{
			// Depth 4 on @scene(200): at depth 5+ the 0.5 mm chamfer edges trigger
			// Stage 1+2 folds and uniform Stage 3 auto-sizing explosion (>150k tris).
			Name:        "aerospace_bracket",
			Category:    CategoryEngineering,
			Path:        "examples/assemblies/aerospace_bracket.gsl",
			Subdivision: 4,
			Bodies: []BodyExpectation{{
				MinAngleDeg:       2.5,
				P01AngleDeg:       10.0,
				MaxAspect:         25.0,
				P99Aspect:         7.0,
				MaxSurfErrP95:     0.01,
				MaxSurfErrMax:     0.45,
				MaxTilted20Pct:    4.50,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: -1,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
				DefectRatchetNote: "TODO(#24-followup): promote aerospace_bracket from depth 4 on @scene(200) to depth 6+ once sub-cell chamfer octree budget is tuned",
			}},
		},
		{
			Name:        "crank",
			Category:    CategoryEngineering,
			Path:        "examples/shaft/crank.gsl",
			Subdivision: 6,
			Bodies: []BodyExpectation{{
				MinAngleDeg:       18.0,
				P01AngleDeg:       30.0,
				MaxAspect:         5.0,
				P99Aspect:         3.0,
				MaxSurfErrP95:     0.01,
				MaxSurfErrMax:     0.05,
				MaxTilted20Pct:    0.25,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
			}},
		},
		{
			Name:        "pinion",
			Category:    CategoryEngineering,
			Path:        "examples/shaft/pinion.gsl",
			Subdivision: 6,
			Bodies: []BodyExpectation{{
				MinAngleDeg:       4.0,
				P01AngleDeg:       28.0,
				MaxAspect:         15.0,
				P99Aspect:         3.5,
				MaxSurfErrP95:     0.01,
				MaxSurfErrMax:     0.10,
				MaxTilted20Pct:    0.50,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: -1,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
				DefectRatchetNote: "TODO(#24-followup): tighten helical pinion narrow tooth-tip minAngle >= 15° (currently ~6.0°, Inv=0, T20%<0.30%)",
			}},
		},
		{
			Name:        "turned",
			Category:    CategoryEngineering,
			Path:        "examples/shaft/turned.gsl",
			Subdivision: 6,
			Bodies: []BodyExpectation{{
				MinAngleDeg:       15.0,
				P01AngleDeg:       25.0,
				MaxAspect:         10.0,
				P99Aspect:         3.5,
				MaxSurfErrP95:     0.01,
				MaxSurfErrMax:     0.05,
				MaxTilted20Pct:    0.10,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
			}},
		},
		{
			Name:        "blended",
			Category:    CategoryEngineering,
			Path:        "examples/shaft/blended.gsl",
			Subdivision: 6,
			Bodies: []BodyExpectation{{
				MinAngleDeg:       15.0,
				P01AngleDeg:       30.0,
				MaxAspect:         10.0,
				P99Aspect:         3.5,
				MaxSurfErrP95:     0.01,
				MaxSurfErrMax:     0.01,
				MaxTilted20Pct:    0.20,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
			}},
		},
		{
			Name:        "gears",
			Category:    CategoryEngineering,
			Path:        "examples/mechanical/gears.gsl",
			Subdivision: 6,
			Bodies: []BodyExpectation{
				{
					Name:              "gear1",
					MinAngleDeg:       2.5,
					P01AngleDeg:       25.0,
					MaxAspect:         25.0,
					P99Aspect:         3.5,
					MaxSurfErrP95:     0.01,
					MaxSurfErrMax:     0.30,
					MaxTilted20Pct:    0.60,
					MaxInvertedTris:   0,
					MaxSmoothTilted60: -1,
					MaxOffPlane10:     -1,
					MaxOffPlane20:     -1,
					DefectRatchetNote: "TODO(#24-followup): tighten helical gear1 tooth-chamfer minAngle >= 15° (currently ~3.4°, Inv=0, T20%<0.40%)",
				},
				{
					Name:              "gear2",
					MinAngleDeg:       5.0,
					P01AngleDeg:       25.0,
					P99Aspect:         3.5,
					MaxSurfErrP95:     0.01,
					MaxSurfErrMax:     0.30,
					MaxTilted20Pct:    0.60,
					MaxInvertedTris:   0,
					MaxSmoothTilted60: -1,
					MaxOffPlane10:     -1,
					MaxOffPlane20:     -1,
					DefectRatchetNote: "TODO(#24-followup): tighten helical gear2 tooth-chamfer minAngle >= 15° (currently ~8.8°, Inv=0, T20%<0.35%)",
				},
			},
		},
		{
			Name:        "ball_and_post",
			Category:    CategoryEngineering,
			Path:        "examples/blends/ball_and_post.gsl",
			Subdivision: 6,
			Bodies: []BodyExpectation{{
				MinAngleDeg:       15.0,
				P01AngleDeg:       35.0,
				MaxAspect:         5.0,
				P99Aspect:         3.0,
				MaxSurfErrP95:     0.01,
				MaxSurfErrMax:     0.20,
				MaxTilted20Pct:    0.15,
				MaxInvertedTris:   0,
				MaxSmoothTilted60: 0,
				MaxOffPlane10:     -1,
				MaxOffPlane20:     -1,
			}},
		},
	}
}

// SelectCorpus filters EngineeringCorpus by a comma-separated list of entry
// names or category names ("all", "primitive", "repro", "engineering", or
// individual entry names like "conrod,tilted_wedge_60").
func SelectCorpus(filter string) ([]CorpusEntry, []string) {
	all := EngineeringCorpus()
	trimmed := strings.TrimSpace(filter)
	if trimmed == "" || strings.EqualFold(trimmed, "all") {
		return all, nil
	}

	byName := make(map[string]CorpusEntry, len(all))
	for _, e := range all {
		byName[strings.ToLower(e.Name)] = e
	}

	seen := make(map[string]bool)
	var selected []CorpusEntry
	var unknown []string
	for _, tok := range strings.Split(trimmed, ",") {
		key := strings.ToLower(strings.TrimSpace(tok))
		if key == "" {
			continue
		}
		switch key {
		case "all":
			for _, e := range all {
				if !seen[e.Name] {
					seen[e.Name] = true
					selected = append(selected, e)
				}
			}
		case string(CategoryPrimitive), "primitives":
			for _, e := range all {
				if e.Category == CategoryPrimitive && !seen[e.Name] {
					seen[e.Name] = true
					selected = append(selected, e)
				}
			}
		case string(CategoryRepro), "repros":
			for _, e := range all {
				if e.Category == CategoryRepro && !seen[e.Name] {
					seen[e.Name] = true
					selected = append(selected, e)
				}
			}
		case string(CategoryEngineering), "parts":
			for _, e := range all {
				if e.Category == CategoryEngineering && !seen[e.Name] {
					seen[e.Name] = true
					selected = append(selected, e)
				}
			}
		default:
			if e, ok := byName[key]; ok {
				if !seen[e.Name] {
					seen[e.Name] = true
					selected = append(selected, e)
				}
			} else {
				unknown = append(unknown, tok)
			}
		}
	}
	return selected, unknown
}
