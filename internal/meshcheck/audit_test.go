package meshcheck

import (
	"math"
	"os"
	"path/filepath"
	"testing"
)

// makeCubeTris builds an exact closed, outward-oriented axis-aligned cube
// spanning [-h, h]^3 using 12 right triangles (2 per face).
func makeCubeTris(h float32) [][3][3]float32 {
	v := [8][3]float32{
		{-h, -h, -h}, {h, -h, -h}, {h, h, -h}, {-h, h, -h},
		{-h, -h, h}, {h, -h, h}, {h, h, h}, {-h, h, h},
	}
	idx := [12][3]int{
		// -Z
		{0, 2, 1}, {0, 3, 2},
		// +Z
		{4, 5, 6}, {4, 6, 7},
		// -Y
		{0, 1, 5}, {0, 5, 4},
		// +Y
		{3, 7, 6}, {3, 6, 2},
		// -X
		{0, 4, 7}, {0, 7, 3},
		// +X
		{1, 2, 6}, {1, 6, 5},
	}
	tris := make([][3][3]float32, len(idx))
	for i, f := range idx {
		tris[i] = [3][3]float32{v[f[0]], v[f[1]], v[f[2]]}
	}
	return tris
}

// localToWorld applies GSL's rotateZ(rotateY(rotateX(p, rx), ry), rz).
func localToWorld(p [3]float64, rot [3]float64) [3]float32 {
	x, y, z := p[0], p[1], p[2]
	if rot[0] != 0 {
		c, s := math.Cos(rot[0]), math.Sin(rot[0])
		y, z = c*y-s*z, s*y+c*z
	}
	if rot[1] != 0 {
		c, s := math.Cos(rot[1]), math.Sin(rot[1])
		x, z = c*x+s*z, -s*x+c*z
	}
	if rot[2] != 0 {
		c, s := math.Cos(rot[2]), math.Sin(rot[2])
		x, y = c*x-s*y, s*x+c*y
	}
	return [3]float32{float32(x), float32(y), float32(z)}
}

func rotateTris(tris [][3][3]float32, rot [3]float64) [][3][3]float32 {
	out := make([][3][3]float32, len(tris))
	for i, tri := range tris {
		for k := range 3 {
			out[i][k] = localToWorld(
				[3]float64{float64(tri[k][0]), float64(tri[k][1]), float64(tri[k][2])},
				rot,
			)
		}
	}
	return out
}

func TestAudit_ExactCube(t *testing.T) {
	tris := makeCubeTris(10.0)
	rep := Audit(tris)
	if !rep.TopologyOK() {
		t.Fatalf("expected clean topology on exact cube, got %+v", rep)
	}
	if rep.Tris != 12 || rep.Verts != 8 {
		t.Fatalf("got tris=%d verts=%d, want 12 and 8", rep.Tris, rep.Verts)
	}
	if math.Abs(rep.SignedVolume-8000.0) > 1e-3 {
		t.Fatalf("signed volume = %g, want 8000", rep.SignedVolume)
	}
	if math.Abs(rep.MinAngleDeg-45.0) > 1e-3 {
		t.Fatalf("min angle = %g, want 45°", rep.MinAngleDeg)
	}
	// Right isosceles triangle: hypotenuse = 20*sqrt(2), altitude = 10*sqrt(2), AR = 2.0.
	if math.Abs(rep.MaxAspect-2.0) > 1e-3 {
		t.Fatalf("max aspect = %g, want 2.0", rep.MaxAspect)
	}
	if rep.EdgeLenCV <= 0 || rep.EdgeLenCV >= 0.3 {
		t.Fatalf("unexpected edge_len_cv = %g", rep.EdgeLenCV)
	}
}

func TestAuditField_CleanAndSawtoothBevel(t *testing.T) {
	// Analytical box SDF f(p) = max(|x|,|y|,|z|) - 10.
	cubeField := func(pts [][3]float64) ([]FieldSample, error) {
		out := make([]FieldSample, len(pts))
		for i, p := range pts {
			ax, ay, az := math.Abs(p[0]), math.Abs(p[1]), math.Abs(p[2])
			switch {
			case ax >= ay && ax >= az:
				dx := 1.0
				if p[0] < 0 {
					dx = -1.0
				}
				out[i] = FieldSample{Value: ax - 10.0, Dx: dx}
			case ay >= ax && ay >= az:
				dy := 1.0
				if p[1] < 0 {
					dy = -1.0
				}
				out[i] = FieldSample{Value: ay - 10.0, Dy: dy}
			default:
				dz := 1.0
				if p[2] < 0 {
					dz = -1.0
				}
				out[i] = FieldSample{Value: az - 10.0, Dz: dz}
			}
		}
		return out, nil
	}

	clean := makeCubeTris(10.0)
	ff, err := AuditField(clean, cubeField)
	if err != nil {
		t.Fatalf("AuditField clean: %v", err)
	}
	if ff.SurfErrMax > 1e-6 || ff.InvertedTris != 0 || ff.Tilted10 != 0 || ff.Tilted20 != 0 {
		t.Fatalf("expected zero error on exact cube, got %+v", ff)
	}

	// Chamfer one corner inward by 5 mm -> incident face triangles tilt ~14° off
	// the true planes and vertex surface error jumps to 5 mm.
	chamfered := make([][3][3]float32, len(clean))
	copy(chamfered, clean)
	for i := range chamfered {
		for k := range 3 {
			if chamfered[i][k] == [3]float32{10, 10, 10} {
				chamfered[i][k] = [3]float32{5, 5, 5}
			}
		}
	}
	ffBad, err := AuditField(chamfered, cubeField)
	if err != nil {
		t.Fatalf("AuditField chamfered: %v", err)
	}
	if ffBad.SurfErrMax < 4.9 {
		t.Fatalf("expected SurfErrMax >= 4.9 mm on chamfered corner, got %g", ffBad.SurfErrMax)
	}
	if ffBad.Tilted10 == 0 {
		t.Fatalf("expected Tilted10 > 0 on chamfered corner, got %+v", ffBad)
	}
}

func TestAuditPrimitive_TiltedCubeAndWedgeDetectsDefects(t *testing.T) {
	rot := [3]float64{0.41, 0.63, 0.27}
	cubeSpec := PrimitiveSpec{Kind: PrimitiveCube, HalfSize: 10.0, RotEuler: rot}
	cleanCube := rotateTris(makeCubeTris(10.0), rot)

	pf := AuditPrimitive(cleanCube, cubeSpec)
	if !pf.Valid || pf.Kind != PrimitiveCube || pf.OffPlane10 != 0 || pf.OffPlane20 != 0 || pf.MaxCornerErr > 1e-4 {
		t.Fatalf("expected exact tilted cube recovery, got %+v", pf)
	}

	// Pull one corner inward by 5 mm in local frame: both corner error and
	// off-plane triangle count must flag the defect.
	raw := makeCubeTris(10.0)
	for i := range raw {
		for k := range 3 {
			if raw[i][k] == [3]float32{10, 10, 10} {
				raw[i][k] = [3]float32{5, 5, 5}
			}
		}
	}
	badCube := rotateTris(raw, rot)
	pfBad := AuditPrimitive(badCube, cubeSpec)
	if pfBad.MaxCornerErr < 8.0 {
		t.Fatalf("expected MaxCornerErr >= 8.0 mm, got %+v", pfBad)
	}
	if pfBad.OffPlane10 == 0 {
		t.Fatalf("expected OffPlane10 > 0 on chamfered tilted cube, got %+v", pfBad)
	}

	// Exact tilted 60° wedge -> 0 off-plane, 0 corner error, 0 apex blunting.
	wedgeRot := [3]float64{0.22, -0.35, 0.19}
	wedgeSpec := PrimitiveSpec{
		Kind:     PrimitiveWedge,
		AngleDeg: 60.0,
		ApexX:    6.0,
		BackX:    -6.0,
		HalfZ:    5.0,
		RotEuler: wedgeRot,
	}
	half := 30.0 * math.Pi / 180.0
	by := float32(12.0 * math.Tan(half))
	wv := [6][3]float32{
		{6, 0, -5}, {-6, -by, -5}, {-6, by, -5},
		{6, 0, 5}, {-6, -by, 5}, {-6, by, 5},
	}
	wIdx := [8][3]int{
		{0, 1, 2},            // -Z
		{3, 5, 4},            // +Z
		{0, 3, 4}, {0, 4, 1}, // bot (-Y)
		{0, 2, 5}, {0, 5, 3}, // top (+Y)
		{1, 4, 5}, {1, 5, 2}, // back (-X)
	}
	wTris := make([][3][3]float32, len(wIdx))
	for i, f := range wIdx {
		wTris[i] = [3][3]float32{wv[f[0]], wv[f[1]], wv[f[2]]}
	}
	pfW := AuditPrimitive(rotateTris(wTris, wedgeRot), wedgeSpec)
	if !pfW.Valid || pfW.Kind != PrimitiveWedge || pfW.OffPlane10 != 0 || pfW.OffPlane20 != 0 || pfW.MaxCornerErr > 1e-4 || pfW.ApexBlunting > 1e-4 {
		t.Fatalf("expected exact tilted wedge recovery, got %+v", pfW)
	}

	// Blunt the knife-edge apex from x=6 to x=5.2 -> ApexBlunting ≈ 0.8 mm.
	for i := range wTris {
		for k := range 3 {
			if wTris[i][k][0] == 6 {
				wTris[i][k][0] = 5.2
			}
		}
	}
	pfWBad := AuditPrimitive(rotateTris(wTris, wedgeRot), wedgeSpec)
	if pfWBad.ApexBlunting < 0.75 || pfWBad.MaxCornerErr < 0.75 {
		t.Fatalf("expected knife-edge blunting ~0.8 mm, got %+v", pfWBad)
	}
}

func TestEngineeringCorpus_FilesExistAndSelectionWorks(t *testing.T) {
	corpus := EngineeringCorpus()
	if len(corpus) != 19 {
		t.Fatalf("expected 19 canonical corpus files, got %d", len(corpus))
	}
	root := filepath.Join("..", "..")
	seen := make(map[string]bool, len(corpus))
	for _, entry := range corpus {
		if seen[entry.Name] {
			t.Fatalf("duplicate corpus entry %q", entry.Name)
		}
		seen[entry.Name] = true
		full := filepath.Join(root, filepath.FromSlash(entry.Path))
		if _, err := os.Stat(full); err != nil {
			t.Errorf("corpus entry %q missing file %s: %v", entry.Name, entry.Path, err)
		}
	}

	prims, unknown := SelectCorpus("primitive")
	if len(unknown) != 0 || len(prims) != 8 {
		t.Fatalf("SelectCorpus(primitive): got %d entries, unknown=%v", len(prims), unknown)
	}
	repros, unknown := SelectCorpus("repro")
	if len(unknown) != 0 || len(repros) != 3 {
		t.Fatalf("SelectCorpus(repro): got %d entries, unknown=%v", len(repros), unknown)
	}
	parts, unknown := SelectCorpus("engineering")
	if len(unknown) != 0 || len(parts) != 8 {
		t.Fatalf("SelectCorpus(engineering): got %d entries, unknown=%v", len(parts), unknown)
	}
	sub, unknown := SelectCorpus("conrod,tilted_wedge_60,bogus")
	if len(sub) != 2 || len(unknown) != 1 || unknown[0] != "bogus" {
		t.Fatalf("SelectCorpus(subset): got %d entries, unknown=%v", len(sub), unknown)
	}
}
