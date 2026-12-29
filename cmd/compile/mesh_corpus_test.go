package main_test

import (
	"archive/zip"
	"bytes"
	"context"
	"io"
	"math"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Gradient-Control-Laboratories/omega-core/cmd/compile/internal/cli"
	"github.com/Gradient-Control-Laboratories/omega-core/eval"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/meshcheck"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/assert"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/test/require"
)

type corpusBodySTL struct {
	name string
	tris [][3][3]float32
}

type cachedSTLResult struct {
	bodies  []corpusBodySTL
	elapsed time.Duration
}

var (
	stlCacheMu sync.Mutex
	stlCache   = map[string]cachedSTLResult{}
)

// canonicalFixturePath maps identical testdata/mesh fixtures onto their
// canonical examples/proof counterparts so in-process test memoization avoids
// duplicate Stage 3 compiles of identical geometries within the same go test run.
func canonicalFixturePath(path string) string {
	clean := filepath.ToSlash(filepath.Clean(path))
	switch clean {
	case "testdata/mesh/cube_tilted.gsl":
		return "../../examples/proof/tilted_cube.gsl"
	case "testdata/mesh/wedge60.gsl":
		return "../../examples/proof/tilted_wedge_60.gsl"
	case "testdata/mesh/wedge30.gsl":
		return "../../examples/proof/tilted_wedge_30.gsl"
	case "testdata/mesh/wedge10.gsl":
		return "../../examples/proof/tilted_wedge_10.gsl"
	case "testdata/mesh/wedge05.gsl":
		return "../../examples/proof/tilted_wedge_05.gsl"
	default:
		return clean
	}
}

func compileDefaultSTLUncached(t testing.TB, gslPath string, args ...string) ([]corpusBodySTL, time.Duration) {
	t.Helper()
	out := filepath.Join(t.TempDir(), "part.out")
	cmdArgs := append([]string{"-t", "stl", "--no-meta", "-o", out}, args...)
	cmdArgs = append(cmdArgs, gslPath)

	var stdout, stderr bytes.Buffer
	t0 := time.Now()
	err := cli.Run(cmdArgs, nil, &stdout, &stderr)
	elapsed := time.Since(t0)
	if err != nil {
		t.Fatalf("%s: cli.Run failed: %v\n%s", gslPath, err, stderr.String())
	}

	data, err := os.ReadFile(out)
	if err != nil {
		t.Fatalf("%s: read output: %v", gslPath, err)
	}
	// Multi-body files produce a zip archive in top-level return order.
	if len(data) >= 4 && data[0] == 'P' && data[1] == 'K' && data[2] == 3 && data[3] == 4 {
		zr, err := zip.NewReader(bytes.NewReader(data), int64(len(data)))
		if err != nil {
			t.Fatalf("%s: open zip: %v", gslPath, err)
		}
		var bodies []corpusBodySTL
		for _, f := range zr.File {
			if !strings.HasSuffix(strings.ToLower(f.Name), ".stl") {
				continue
			}
			rc, err := f.Open()
			if err != nil {
				t.Fatalf("%s/%s: open zip entry: %v", gslPath, f.Name, err)
			}
			b, err := io.ReadAll(rc)
			_ = rc.Close()
			if err != nil {
				t.Fatalf("%s/%s: read zip entry: %v", gslPath, f.Name, err)
			}
			name := strings.TrimSuffix(filepath.Base(f.Name), filepath.Ext(f.Name))
			bodies = append(bodies, corpusBodySTL{name: name, tris: decodeSTLBytes(t, b)})
		}
		if len(bodies) == 0 {
			t.Fatalf("%s: zip contained no .stl entries", gslPath)
		}
		return bodies, elapsed
	}
	stem := strings.TrimSuffix(filepath.Base(gslPath), filepath.Ext(gslPath))
	return []corpusBodySTL{{name: stem, tris: decodeSTLBytes(t, data)}}, elapsed
}

// cachedCompileDefaultSTL memoizes default-algo STL compilations within a
// single test binary invocation so overlapping corpus and legacy tests do not
// repeat identical Stage 3 runs. Benchmarks bypass this cache via
// compileCorpusEntryUncached.
func cachedCompileDefaultSTL(t testing.TB, gslPath string, args ...string) ([]corpusBodySTL, time.Duration) {
	t.Helper()
	key := canonicalFixturePath(gslPath) + "\x00" + strings.Join(args, "\x00")
	stlCacheMu.Lock()
	if hit, ok := stlCache[key]; ok {
		stlCacheMu.Unlock()
		return hit.bodies, hit.elapsed
	}
	stlCacheMu.Unlock()

	bodies, elapsed := compileDefaultSTLUncached(t, gslPath, args...)
	stlCacheMu.Lock()
	stlCache[key] = cachedSTLResult{bodies: bodies, elapsed: elapsed}
	stlCacheMu.Unlock()
	return bodies, elapsed
}

func corpusEntryArgs(entry meshcheck.CorpusEntry, extraArgs ...string) (string, []string) {
	gslPath := filepath.Join("..", "..", filepath.FromSlash(entry.Path))
	args := []string{"--subdivision", strconv.Itoa(entry.Subdivision)}
	if entry.BBox != "" {
		args = append(args, "--bbox="+entry.BBox)
	}
	args = append(args, extraArgs...)
	return gslPath, args
}

func compileCorpusEntry(t testing.TB, entry meshcheck.CorpusEntry, extraArgs ...string) ([]corpusBodySTL, time.Duration) {
	t.Helper()
	gslPath, args := corpusEntryArgs(entry, extraArgs...)
	return cachedCompileDefaultSTL(t, gslPath, args...)
}

func compileCorpusEntryUncached(t testing.TB, entry meshcheck.CorpusEntry, extraArgs ...string) ([]corpusBodySTL, time.Duration) {
	t.Helper()
	gslPath, args := corpusEntryArgs(entry, extraArgs...)
	return compileDefaultSTLUncached(t, gslPath, args...)
}

func decodeSTLBytes(t testing.TB, data []byte) [][3][3]float32 {
	t.Helper()
	if len(data) < 84 {
		t.Fatalf("binary STL too short: %d bytes", len(data))
	}
	n := int(uint32(data[80]) | uint32(data[81])<<8 | uint32(data[82])<<16 | uint32(data[83])<<24)
	if len(data) < 84+50*n {
		t.Fatalf("binary STL truncated: %d < %d", len(data), 84+50*n)
	}
	tris := make([][3][3]float32, n)
	for i := range n {
		base := 84 + 50*i + 12
		for v := range 3 {
			for k := range 3 {
				off := base + 12*v + 4*k
				bits := uint32(data[off]) | uint32(data[off+1])<<8 | uint32(data[off+2])<<16 | uint32(data[off+3])<<24
				tris[i][v][k] = math.Float32frombits(bits)
			}
		}
	}
	return tris
}

func auditCorpusField(t *testing.T, ev *eval.Evaluator, gslCode, expr string, tris [][3][3]float32) meshcheck.FieldFidelity {
	t.Helper()
	ctx := context.Background()
	ff, err := meshcheck.AuditField(tris, func(pts [][3]float64) ([]meshcheck.FieldSample, error) {
		groups, err := ev.EvalGsl(ctx, nil, gslCode, "", []string{expr}, pts)
		if err != nil {
			return nil, err
		}
		raw := groups[0].Samples[0]
		out := make([]meshcheck.FieldSample, len(raw))
		for i, s := range raw {
			out[i] = meshcheck.FieldSample{
				Value: float64(s.Value),
				Dx:    float64(s.Dx),
				Dy:    float64(s.Dy),
				Dz:    float64(s.Dz),
			}
		}
		return out, nil
	})
	require.NoError(t, err, "AuditField(%s)", expr)
	return ff
}

// Issue #23: execute the canonical engineering meshing corpus on the default
// certified-mdc Stage 1+2+3 pipeline, enforcing hard topology invariants (0
// defects) on every body, strict FEA quality and geometric fidelity gates on
// clean parts, and explicit ratchet ceilings (linked to #24) on known tilted
// sharp-feature defects.
func TestRun_STL_EngineeringCorpus(t *testing.T) {
	ev := eval.New(nil, nil)
	corpus := meshcheck.EngineeringCorpus()
	require.True(t, len(corpus) > 0, "expected non-empty engineering corpus")

	for _, entry := range corpus {
		entry := entry
		t.Run(entry.Name, func(t *testing.T) {
			gslPath := filepath.Join("..", "..", filepath.FromSlash(entry.Path))
			codeBytes, err := os.ReadFile(gslPath)
			require.NoError(t, err)
			gslCode := string(codeBytes)
			retExprs := eval.TopLevelReturnExprs(gslCode)
			require.True(t, len(retExprs) > 0, "%s: expected at least one top-level return", entry.Name)

			bodies, elapsed := compileCorpusEntry(t, entry)
			require.Equal(t, len(entry.Bodies), len(bodies), "%s: unexpected body count", entry.Name)

			for bIdx, b := range bodies {
				spec, ok := entry.BodySpecByIndex(b.name, bIdx)
				require.True(t, ok, "%s: missing BodyExpectation for body %d (%q)", entry.Name, bIdx, b.name)
				label := entry.Name
				if len(bodies) > 1 && spec.Name != "" {
					label = entry.Name + "/" + spec.Name
				}

				rep := meshcheck.Audit(b.tris)
				// 1. Hard topology invariants on every body in the corpus.
				assert.True(t, rep.Tris > 0, "%s: empty mesh", label)
				assert.Equal(t, 0, rep.OpenEdges, "%s: open edges (holes)", label)
				assert.Equal(t, 0, rep.NonManifoldEdges, "%s: non-manifold edges", label)
				assert.Equal(t, 0, rep.FlippedEdges, "%s: flipped edges", label)
				assert.Equal(t, 0, rep.CollapsedTris, "%s: collapsed float32 triangles", label)
				assert.Equal(t, 0, rep.IsolatedFolds, "%s: isolated folded triangles", label)
				assert.Equal(t, 0, rep.Crossings, "%s: exact self-intersection pairs", label)
				assert.True(t, rep.SignedVolume > 0, "%s: non-positive volume %g", label, rep.SignedVolume)

				if spec.WantVol > 0 {
					relErr := math.Abs(rep.SignedVolume-spec.WantVol) / spec.WantVol
					assert.True(t, relErr <= spec.VolRelTol,
						"%s: volume %.4f vs want %.4f (relErr=%.4e > %.4e)",
						label, rep.SignedVolume, spec.WantVol, relErr, spec.VolRelTol)
				}

				// 2. FEA element quality gates.
				if spec.MinAngleDeg > 0 {
					assert.True(t, rep.MinAngleDeg >= spec.MinAngleDeg,
						"%s: min_angle %.2f° < %.2f°", label, rep.MinAngleDeg, spec.MinAngleDeg)
				}
				if spec.P01AngleDeg > 0 {
					assert.True(t, rep.P01AngleDeg >= spec.P01AngleDeg,
						"%s: p01_angle %.2f° < %.2f°", label, rep.P01AngleDeg, spec.P01AngleDeg)
				}
				if spec.MaxAspect > 0 {
					assert.True(t, rep.MaxAspect <= spec.MaxAspect,
						"%s: max_AR %.2f > %.2f", label, rep.MaxAspect, spec.MaxAspect)
				}
				if spec.P99Aspect > 0 {
					assert.True(t, rep.P99Aspect <= spec.P99Aspect,
						"%s: p99_AR %.2f > %.2f", label, rep.P99Aspect, spec.P99Aspect)
				}

				// 3. Field geometric surface fidelity gates & ratchets.
				expr := retExprs[bIdx]
				if spec.Expr != "" {
					expr = spec.Expr
				}
				ff := auditCorpusField(t, ev, gslCode, expr, b.tris)
				require.True(t, ff.VertSamples > 0, "%s: expected valid vertex gradient samples", label)
				require.True(t, ff.CentroidSamples > 0, "%s: expected valid centroid gradient samples", label)
				if spec.MaxSurfErrP95 > 0 {
					assert.True(t, ff.SurfErrP95 <= spec.MaxSurfErrP95,
						"%s: |f|/|∇f| p95=%.6f mm > %.6f mm", label, ff.SurfErrP95, spec.MaxSurfErrP95)
				}
				if spec.MaxSurfErrMax > 0 {
					assert.True(t, ff.SurfErrMax <= spec.MaxSurfErrMax,
						"%s: |f|/|∇f| max=%.6f mm > %.6f mm", label, ff.SurfErrMax, spec.MaxSurfErrMax)
				}
				if spec.MaxInvertedTris >= 0 {
					assert.True(t, ff.InvertedTris <= spec.MaxInvertedTris,
						"%s: SDF-normal-inverted tris=%d > ratchet %d (%s)",
						label, ff.InvertedTris, spec.MaxInvertedTris, spec.DefectRatchetNote)
				}
				if spec.MaxSmoothTilted60 >= 0 {
					assert.True(t, ff.SmoothTilted60 <= spec.MaxSmoothTilted60,
						"%s: smooth-region >60° tilted tris=%d > %d",
						label, ff.SmoothTilted60, spec.MaxSmoothTilted60)
				}
				if spec.MaxTilted20Pct > 0 {
					assert.True(t, ff.Tilted20Pct <= spec.MaxTilted20Pct,
						"%s: triangles tilted >20° = %.2f%% > %.2f%% (%s)",
						label, ff.Tilted20Pct, spec.MaxTilted20Pct, spec.DefectRatchetNote)
				}

				// 4. Analytical primitive plane/edge/corner/rim recovery gates & ratchets.
				if entry.Primitive.Kind != meshcheck.PrimitiveNone {
					pf := meshcheck.AuditPrimitive(b.tris, entry.Primitive)
					require.True(t, pf.Valid, "%s: expected valid primitive audit", label)
					if spec.MaxOffPlane10 >= 0 {
						assert.True(t, pf.OffPlane10 <= spec.MaxOffPlane10,
							"%s: off-plane >10° tris=%d > ratchet %d (%s)",
							label, pf.OffPlane10, spec.MaxOffPlane10, spec.DefectRatchetNote)
					}
					if spec.MaxOffPlane20 >= 0 {
						assert.True(t, pf.OffPlane20 <= spec.MaxOffPlane20,
							"%s: off-plane >20° tris=%d > ratchet %d (%s)",
							label, pf.OffPlane20, spec.MaxOffPlane20, spec.DefectRatchetNote)
					}
					if spec.MaxCornerErr > 0 {
						assert.True(t, pf.MaxCornerErr <= spec.MaxCornerErr,
							"%s: corner distance error=%.4f mm > ratchet %.4f mm (%s)",
							label, pf.MaxCornerErr, spec.MaxCornerErr, spec.DefectRatchetNote)
					}
					if spec.MaxRimMedErr > 0 {
						assert.True(t, pf.RimSamples >= 20, "%s: expected >=20 sharp rim samples, got %d", label, pf.RimSamples)
						assert.True(t, pf.RimMedErr <= spec.MaxRimMedErr,
							"%s: rim median error=%.6f mm > %.6f mm", label, pf.RimMedErr, spec.MaxRimMedErr)
					}
					if spec.MaxRimMaxErr > 0 {
						assert.True(t, pf.RimMaxErr <= spec.MaxRimMaxErr,
							"%s: rim max error=%.6f mm > ratchet %.6f mm (%s)",
							label, pf.RimMaxErr, spec.MaxRimMaxErr, spec.DefectRatchetNote)
					}
					if spec.MaxApexBlunting > 0 {
						assert.True(t, pf.ApexBlunting <= spec.MaxApexBlunting,
							"%s: knife-edge apex blunting=%.4f mm (maxX=%.4f) > %.4f mm (%s)",
							label, pf.ApexBlunting, pf.ApexMaxX, spec.MaxApexBlunting, spec.DefectRatchetNote)
					}
					t.Logf("%s: tris=%d minA=%.2f° p01=%.2f° maxAR=%.2f p99AR=%.2f cv=%.3f p95=%.2e inv=%d t10=%.2f%% t20=%.2f%% off10=%d off20=%d corner=%.4f rimMed=%.5f blunt=%.4f wall=%.2fs",
						label, rep.Tris, rep.MinAngleDeg, rep.P01AngleDeg, rep.MaxAspect, rep.P99Aspect, rep.EdgeLenCV,
						ff.SurfErrP95, ff.InvertedTris, ff.Tilted10Pct, ff.Tilted20Pct,
						pf.OffPlane10, pf.OffPlane20, pf.MaxCornerErr, pf.RimMedErr, pf.ApexBlunting, elapsed.Seconds())
				} else {
					t.Logf("%s: tris=%d minA=%.2f° p01=%.2f° maxAR=%.2f p99AR=%.2f cv=%.3f p95=%.2e maxE=%.2e inv=%d t10=%.2f%% t20=%.2f%% vol=%.2f wall=%.2fs",
						label, rep.Tris, rep.MinAngleDeg, rep.P01AngleDeg, rep.MaxAspect, rep.P99Aspect, rep.EdgeLenCV,
						ff.SurfErrP95, ff.SurfErrMax, ff.InvertedTris, ff.Tilted10Pct, ff.Tilted20Pct,
						rep.SignedVolume, elapsed.Seconds())
				}
			}
		})
	}
}

func benchmarkConrod(b *testing.B, depth int) {
	entries, unknown := meshcheck.SelectCorpus("conrod")
	if len(unknown) != 0 || len(entries) != 1 {
		b.Fatalf("SelectCorpus(conrod): got %d entries, unknown=%v", len(entries), unknown)
	}
	entry := entries[0]
	entry.Subdivision = depth

	var totalTris int
	var worstMinAng float64
	var worstMaxAR float64

	b.ResetTimer()
	for range b.N {
		bodies, _ := compileCorpusEntryUncached(b, entry)
		b.StopTimer()
		totalTris = 0
		worstMinAng = 180.0
		worstMaxAR = 0.0
		for _, body := range bodies {
			rep := meshcheck.Audit(body.tris)
			if !rep.TopologyOK() {
				b.Fatalf("conrod d%d/%s topology defect: %+v", depth, body.name, rep)
			}
			totalTris += rep.Tris
			if rep.MinAngleDeg < worstMinAng {
				worstMinAng = rep.MinAngleDeg
			}
			if rep.MaxAspect > worstMaxAR {
				worstMaxAR = rep.MaxAspect
			}
		}
		b.StartTimer()
	}
	b.ReportMetric(float64(totalTris), "tris")
	b.ReportMetric(worstMinAng, "min_angle_deg")
	b.ReportMetric(worstMaxAR, "max_AR")
}

// BenchmarkConrodCertifiedMDC_D6 measures repeatable end-to-end wall time and
// FEA quality on examples/mechanical/conrod.gsl (rod + cap) at depth 6.
func BenchmarkConrodCertifiedMDC_D6(b *testing.B) {
	benchmarkConrod(b, 6)
}

// BenchmarkConrodCertifiedMDC_D7 measures repeatable end-to-end wall time and
// FEA quality on examples/mechanical/conrod.gsl (rod + cap) at canonical depth 7.
func BenchmarkConrodCertifiedMDC_D7(b *testing.B) {
	benchmarkConrod(b, 7)
}
