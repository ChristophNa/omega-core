// Command meshreview compiles GSL files (or the canonical engineering meshing
// corpus) to welded Wavefront OBJ meshes and audits each body for:
//   - Hard topology invariants (watertightness, 2-manifoldness, 0 flipped,
//     0 collapsed, 0 isolated folds, 0 exact crossings, positive volume)
//   - FEA element quality (min_angle, p01_angle, max_AR, p99_AR, edge_len_cv)
//   - Geometric surface fidelity against f(x), ∇f(x) (vertex |f|/|∇f| p95/max,
//     SDF-normal inversions, and >10°/>20° face-normal tilt counts/percentages)
//   - Analytical plane/edge/corner/rim recovery on primitive fixtures
//   - Per-body wall-clock timings (total and Stage 1+2 vs Stage 3 breakdown)
//
// Usage:
//
//	go run ./tool/meshreview [flags]                    # runs full engineering corpus
//	go run ./tool/meshreview -corpus primitive,repro    # runs named corpus subset
//	go run ./tool/meshreview [flags] <file1.gsl> [...]  # runs explicit GSL files
package main

import (
	"archive/zip"
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"flag"
	"fmt"
	"io"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/Gradient-Control-Laboratories/omega-core/eval"
	"github.com/Gradient-Control-Laboratories/omega-core/internal/meshcheck"
)

type bodyMesh struct {
	name string
	stl  []byte
	tris [][3][3]float32
}

type stageTiming struct {
	stage12 time.Duration
	stage3  time.Duration
	stl     time.Duration
	hasS12  bool
	hasS3   bool
}

type runTarget struct {
	name        string
	path        string
	subdivision int
	bbox        string
	entry       *meshcheck.CorpusEntry
}

type bodySummary struct {
	bodyName string
	category string
	depth    int
	rep      meshcheck.Report
	field    meshcheck.FieldFidelity
	hasField bool
	prim     meshcheck.PrimitiveFidelity
	timing   stageTiming
	wallTime time.Duration
	objPath  string
	ok       bool
}

var phaseLogRe = regexp.MustCompile(`certified-mdc phase (\d+) done in ([^\s]+)`)

func main() {
	outDir := flag.String("out", "tmp/meshreview", "Output directory for welded .obj meshes and summary report")
	reportPath := flag.String("report", "", "Markdown report path (default: <out>/report.md; 'none' disables)")
	corpusFlag := flag.String("corpus", "", "Canonical corpus subset ('all', 'primitive', 'repro', 'engineering', or comma-separated names; default 'all' when no files are given)")
	subdivision := flag.Int("subdivision", 6, "Octree subdivision depth (overrides corpus per-entry depth when explicitly passed)")
	algo := flag.String("algo", "certified-mdc", "Meshing algorithm (certified-mdc, simplex, mdc-repair, mdc, marching-cubes)")
	simplifyTol := flag.Float64("simplify-tol", -1, "Simplex simplification tolerance in mm (<0 = auto, 0 = raw undecimated)")
	remeshIterations := flag.Int("remesh-iterations", -1, "certified-mdc Stage 3 remesh iterations (<0 = CLI default, 0 = raw Stage 1+2)")
	creaseAngle := flag.Float64("crease-angle", 0, "certified-mdc Stage 3 sharp crease angle threshold in degrees (<=0 = CLI default)")
	targetEdgeLength := flag.Float64("target-edge-length", 0, "certified-mdc Stage 3 target edge length in mm (<=0 = auto)")
	remeshAdaptive := flag.String("remesh-adaptive", "", "certified-mdc Stage 3 adaptive sizing ('true', 'false', or '' for CLI default)")
	bbox := flag.String("bbox", "", "Optional bounding box override (e.g. auto or x0,y0,z0,x1,y1,z1)")
	gslBin := flag.String("gsl", "./bin/gsl", "Path to the compiled gsl binary")
	keepSTL := flag.Bool("keep-stl", false, "Also copy the generated .stl files alongside .obj")
	noField := flag.Bool("no-field", false, "Skip compiled GSL field evaluation (|f|/|∇f| and normal alignment)")
	flag.Usage = func() {
		fmt.Fprintf(os.Stderr, "Usage: go run ./tool/meshreview [flags] [file1.gsl file2.gsl ...]\n\n"+
			"When no .gsl files are passed, runs the canonical engineering meshing corpus.\n\nFlags:\n")
		flag.PrintDefaults()
	}
	flag.Parse()

	explicitSubdiv := false
	explicitBBox := false
	flag.Visit(func(f *flag.Flag) {
		switch f.Name {
		case "subdivision":
			explicitSubdiv = true
		case "bbox":
			explicitBBox = true
		}
	})

	targets, err := resolveTargets(*corpusFlag, flag.Args(), *subdivision, explicitSubdiv, *bbox, explicitBBox)
	if err != nil {
		fmt.Fprintf(os.Stderr, "error: %v\n", err)
		os.Exit(2)
	}

	if _, err := os.Stat(*gslBin); err != nil {
		fmt.Fprintf(os.Stderr, "error: gsl binary not found at %q (run ./tool/build-fidget.sh --no-prompt && ./tool/build-cli.sh first)\n", *gslBin)
		os.Exit(1)
	}
	if err := os.MkdirAll(*outDir, 0o755); err != nil {
		fmt.Fprintf(os.Stderr, "error: creating output directory %q: %v\n", *outDir, err)
		os.Exit(1)
	}

	tmpDir, err := os.MkdirTemp("", "meshreview-*")
	if err != nil {
		fmt.Fprintf(os.Stderr, "error: creating temp dir: %v\n", err)
		os.Exit(1)
	}
	defer os.RemoveAll(tmpDir)

	var evaluator *eval.Evaluator
	if !*noField {
		evaluator = eval.New(nil, nil)
	}

	printHeader()

	var summaries []bodySummary
	failed := 0
	for idx, tgt := range targets {
		stem := tgt.name
		tmpOut := filepath.Join(tmpDir, fmt.Sprintf("%03d_%s.out", idx, stem))

		args := []string{
			"compile",
			"-t", "stl",
			"--algo", *algo,
			"--subdivision", strconv.Itoa(tgt.subdivision),
			"--no-meta",
			"-o", tmpOut,
		}
		if *algo == "simplex" && *simplifyTol >= 0 {
			args = append(args, "--simplify-tol", strconv.FormatFloat(*simplifyTol, 'g', -1, 64))
		}
		if *algo == "certified-mdc" {
			if *remeshIterations >= 0 {
				args = append(args, "--remesh-iterations", strconv.Itoa(*remeshIterations))
			}
			if *creaseAngle > 0 {
				args = append(args, "--crease-angle", strconv.FormatFloat(*creaseAngle, 'g', -1, 64))
			}
			if *targetEdgeLength > 0 {
				args = append(args, "--target-edge-length", strconv.FormatFloat(*targetEdgeLength, 'g', -1, 64))
			}
			if *remeshAdaptive != "" {
				args = append(args, "--remesh-adaptive="+*remeshAdaptive)
			}
		}
		if tgt.bbox != "" {
			args = append(args, "--bbox="+tgt.bbox)
		}
		args = append(args, tgt.path)

		t0 := time.Now()
		cmd := exec.Command(*gslBin, args...)
		var stderr bytes.Buffer
		cmd.Stderr = &stderr
		if err := cmd.Run(); err != nil {
			fmt.Fprintf(os.Stderr, "FAIL %s: gsl compile failed: %v\n%s\n", tgt.path, err, stderr.String())
			failed++
			continue
		}
		elapsed := time.Since(t0)
		stageTimings := parseCertifiedMDCTimings(stderr.String())

		bodies, err := loadCompiledBodies(tmpOut, stem)
		if err != nil {
			fmt.Fprintf(os.Stderr, "FAIL %s: reading compiled STL: %v\n", tgt.path, err)
			failed++
			continue
		}

		var gslCode string
		var retExprs []string
		if evaluator != nil {
			codeBytes, readErr := os.ReadFile(tgt.path)
			if readErr != nil {
				fmt.Fprintf(os.Stderr, "FAIL %s: reading GSL source: %v\n", tgt.path, readErr)
				failed++
				continue
			}
			gslCode = string(codeBytes)
			retExprs = eval.TopLevelReturnExprs(gslCode)
		}

		for bIdx, b := range bodies {
			bodyLabel := b.name
			var bSpec meshcheck.BodyExpectation
			hasSpec := false
			if tgt.entry != nil {
				bSpec, hasSpec = tgt.entry.BodySpecByIndex(b.name, bIdx)
				if hasSpec && bSpec.Name != "" {
					bodyLabel = bSpec.Name
				}
			}
			if strings.ContainsAny(bodyLabel, " ()[],") {
				bodyLabel = fmt.Sprintf("body%d", bIdx+1)
			}
			outName := bodyLabel
			if len(bodies) > 1 {
				outName = stem + "_" + bodyLabel
			}
			objPath := filepath.Join(*outDir, outName+".obj")
			if _, err := writeWeldedOBJ(objPath, outName, b.tris); err != nil {
				fmt.Fprintf(os.Stderr, "FAIL %s: writing %s: %v\n", outName, objPath, err)
				failed++
				continue
			}
			if *keepSTL {
				stlPath := filepath.Join(*outDir, outName+".stl")
				if err := os.WriteFile(stlPath, b.stl, 0o644); err != nil {
					fmt.Fprintf(os.Stderr, "FAIL %s: writing %s: %v\n", outName, stlPath, err)
					failed++
					continue
				}
			}

			rep := meshcheck.Audit(b.tris)
			var ff meshcheck.FieldFidelity
			hasField := false
			if evaluator != nil && bIdx < len(retExprs) {
				expr := retExprs[bIdx]
				if hasSpec && bSpec.Expr != "" {
					expr = bSpec.Expr
				}
				var evalErr error
				ff, evalErr = auditBodyField(evaluator, gslCode, expr, b.tris)
				if evalErr != nil {
					fmt.Fprintf(os.Stderr, "WARN %s: field fidelity audit skipped: %v\n", outName, evalErr)
				} else {
					hasField = true
				}
			}

			var pf meshcheck.PrimitiveFidelity
			if tgt.entry != nil && tgt.entry.Primitive.Kind != meshcheck.PrimitiveNone {
				pf = meshcheck.AuditPrimitive(b.tris, tgt.entry.Primitive)
			}

			var st stageTiming
			if bIdx < len(stageTimings) {
				st = stageTimings[bIdx]
			}
			bodyWall := elapsed
			if len(bodies) > 1 && st.hasS12 {
				bodyWall = st.stage12 + st.stage3 + st.stl
			}

			cat := "custom"
			if tgt.entry != nil {
				cat = string(tgt.entry.Category)
			}
			ok := rep.TopologyOK()
			if !ok {
				failed++
			}
			sum := bodySummary{
				bodyName: outName,
				category: cat,
				depth:    tgt.subdivision,
				rep:      rep,
				field:    ff,
				hasField: hasField,
				prim:     pf,
				timing:   st,
				wallTime: bodyWall,
				objPath:  objPath,
				ok:       ok,
			}
			summaries = append(summaries, sum)
			printRow(sum)
		}
	}

	printPrimitiveTable(summaries)

	mdPath := *reportPath
	if mdPath == "" {
		mdPath = filepath.Join(*outDir, "report.md")
	}
	if !strings.EqualFold(mdPath, "none") && len(summaries) > 0 {
		if err := writeMarkdownReport(mdPath, *algo, summaries); err != nil {
			fmt.Fprintf(os.Stderr, "FAIL writing report %s: %v\n", mdPath, err)
			failed++
		} else {
			fmt.Printf("\nReport written to %s\n", mdPath)
		}
	}

	if failed > 0 {
		fmt.Fprintf(os.Stderr, "\nFAILED: %d body/file check(s) had defects.\n", failed)
		os.Exit(1)
	}
	fmt.Printf("\nOK: all %d exported mesh(es) are watertight, manifold, non-collapsed, and crossing-free.\n", len(summaries))
}

func resolveTargets(
	corpusFlag string,
	posArgs []string,
	subdivision int,
	explicitSubdiv bool,
	bbox string,
	explicitBBox bool,
) ([]runTarget, error) {
	corpusByPath := make(map[string]meshcheck.CorpusEntry)
	for _, e := range meshcheck.EngineeringCorpus() {
		corpusByPath[filepath.Clean(filepath.FromSlash(e.Path))] = e
	}

	var targets []runTarget
	if corpusFlag != "" || len(posArgs) == 0 {
		filter := corpusFlag
		if filter == "" {
			filter = "all"
		}
		entries, unknown := meshcheck.SelectCorpus(filter)
		if len(unknown) > 0 {
			return nil, fmt.Errorf("unknown corpus filter(s): %s (valid categories: all, primitive, repro, engineering)", strings.Join(unknown, ", "))
		}
		for i := range entries {
			e := entries[i]
			d := e.Subdivision
			if explicitSubdiv {
				d = subdivision
			}
			b := e.BBox
			if explicitBBox {
				b = bbox
			}
			entryCopy := e
			targets = append(targets, runTarget{
				name:        e.Name,
				path:        filepath.FromSlash(e.Path),
				subdivision: d,
				bbox:        b,
				entry:       &entryCopy,
			})
		}
	}
	for _, gslPath := range posArgs {
		stem := strings.TrimSuffix(filepath.Base(gslPath), filepath.Ext(gslPath))
		var entryPtr *meshcheck.CorpusEntry
		if e, ok := corpusByPath[filepath.Clean(gslPath)]; ok {
			entryCopy := e
			entryPtr = &entryCopy
		}
		targets = append(targets, runTarget{
			name:        stem,
			path:        gslPath,
			subdivision: subdivision,
			bbox:        bbox,
			entry:       entryPtr,
		})
	}
	if len(targets) == 0 {
		return nil, fmt.Errorf("no targets selected")
	}
	return targets, nil
}

func auditBodyField(e *eval.Evaluator, gslCode, expr string, tris [][3][3]float32) (meshcheck.FieldFidelity, error) {
	ctx := context.Background()
	return meshcheck.AuditField(tris, func(pts [][3]float64) ([]meshcheck.FieldSample, error) {
		groups, err := e.EvalGsl(ctx, nil, gslCode, "", []string{expr}, pts)
		if err != nil {
			return nil, err
		}
		if len(groups) == 0 || len(groups[0].Samples) == 0 {
			return nil, fmt.Errorf("empty EvalGsl result for %q", expr)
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
}

func parseCertifiedMDCTimings(stderr string) []stageTiming {
	matches := phaseLogRe.FindAllStringSubmatch(stderr, -1)
	var out []stageTiming
	var cur stageTiming
	started := false
	for _, m := range matches {
		phase, err1 := strconv.Atoi(m[1])
		dur, err2 := time.ParseDuration(m[2])
		if err1 != nil || err2 != nil {
			continue
		}
		if phase == 1 {
			if started {
				out = append(out, cur)
				cur = stageTiming{}
			}
			cur.stage12 = dur
			cur.hasS12 = true
			started = true
		} else if phase == 2 {
			cur.stage3 = dur
			cur.hasS3 = true
		} else if phase == 3 {
			cur.stl = dur
		}
	}
	if started {
		out = append(out, cur)
	}
	return out
}

func printHeader() {
	fmt.Printf("%-22s %2s %7s | %4s %2s %4s %3s %4s %5s | %6s %6s %6s %6s %5s | %8s %8s %3s %6s %6s | %10s | %6s %6s %6s | %s\n",
		"BODY", "D", "TRIS",
		"HOLE", "NM", "FLIP", "COL", "FOLD", "CROSS",
		"MIN_A", "P01_A", "MAX_AR", "P99_AR", "E_CV",
		"P95_ERR", "MAX_ERR", "INV", "T10%", "T20%",
		"VOL(mm3)", "S12", "S3", "TOTAL", "OBJ")
	fmt.Println(strings.Repeat("-", 188))
}

func formatDurSec(d time.Duration, ok bool) string {
	if !ok {
		return "   —  "
	}
	return fmt.Sprintf("%5.2fs", d.Seconds())
}

func printRow(s bodySummary) {
	p95Str, maxStr, invStr, t10Str, t20Str := "    —   ", "    —   ", "  —", "   —  ", "   —  "
	if s.hasField {
		p95Str = fmt.Sprintf("%8.2e", s.field.SurfErrP95)
		maxStr = fmt.Sprintf("%8.2e", s.field.SurfErrMax)
		invStr = fmt.Sprintf("%3d", s.field.InvertedTris)
		t10Str = fmt.Sprintf("%5.2f%%", s.field.Tilted10Pct)
		t20Str = fmt.Sprintf("%5.2f%%", s.field.Tilted20Pct)
	}
	fmt.Printf("%-22s %2d %7d | %4d %2d %4d %3d %4d %5d | %5.2f° %5.2f° %6.2f %6.2f %5.3f | %s %s %s %s %s | %10.2f | %s %s %5.2fs | %s\n",
		truncate(s.bodyName, 22), s.depth, s.rep.Tris,
		s.rep.OpenEdges, s.rep.NonManifoldEdges, s.rep.FlippedEdges, s.rep.CollapsedTris, s.rep.IsolatedFolds, s.rep.Crossings,
		s.rep.MinAngleDeg, s.rep.P01AngleDeg, s.rep.MaxAspect, s.rep.P99Aspect, s.rep.EdgeLenCV,
		p95Str, maxStr, invStr, t10Str, t20Str,
		s.rep.SignedVolume,
		formatDurSec(s.timing.stage12, s.timing.hasS12),
		formatDurSec(s.timing.stage3, s.timing.hasS3),
		s.wallTime.Seconds(),
		s.objPath,
	)
}

func printPrimitiveTable(summaries []bodySummary) {
	var prims []bodySummary
	for _, s := range summaries {
		if s.prim.Valid {
			prims = append(prims, s)
		}
	}
	if len(prims) == 0 {
		return
	}
	fmt.Printf("\nAnalytical Primitive Geometric Recovery:\n")
	fmt.Printf("%-22s | %6s %6s | %10s | %10s %10s | %10s %10s\n",
		"PRIMITIVE", "OFF10", "OFF20", "CORNER_MAX", "RIM_MED", "RIM_MAX", "APEX_MAX_X", "APEX_BLUNT")
	fmt.Println(strings.Repeat("-", 98))
	for _, s := range prims {
		p := s.prim
		cornerStr, rimMedStr, rimMaxStr, apexXStr, bluntStr := "     —    ", "     —    ", "     —    ", "     —    ", "     —    "
		switch p.Kind {
		case meshcheck.PrimitiveCube:
			cornerStr = fmt.Sprintf("%8.4fmm", p.MaxCornerErr)
		case meshcheck.PrimitiveCylinder:
			if p.RimSamples > 0 {
				rimMedStr = fmt.Sprintf("%8.5fmm", p.RimMedErr)
				rimMaxStr = fmt.Sprintf("%8.5fmm", p.RimMaxErr)
			} else {
				rimMedStr = fmt.Sprintf("%10s", "0 samples")
				rimMaxStr = fmt.Sprintf("%10s", "0 samples")
			}
		case meshcheck.PrimitiveWedge:
			cornerStr = fmt.Sprintf("%8.4fmm", p.MaxCornerErr)
			apexXStr = fmt.Sprintf("%8.4fmm", p.ApexMaxX)
			bluntStr = fmt.Sprintf("%8.4fmm", p.ApexBlunting)
		}
		fmt.Printf("%-22s | %6d %6d | %s | %s %s | %s %s\n",
			truncate(s.bodyName, 22), p.OffPlane10, p.OffPlane20,
			cornerStr, rimMedStr, rimMaxStr, apexXStr, bluntStr)
	}
}

func writeMarkdownReport(path, algo string, summaries []bodySummary) error {
	var b bytes.Buffer
	fmt.Fprintf(&b, "# Meshing Audit Report (`%s`)\n\n", algo)
	fmt.Fprintf(&b, "| Body | Cat | Depth | Tris | Defects (H/NM/F/C/Fd/X) | Min Ang | p01 Ang | Max AR | p99 AR | Edge CV | p95 Err (mm) | Max Err (mm) | Inv | >10° | >20° | Smooth >10° | Smooth >20° | Vol (mm³) | Stage 1+2 | Stage 3 | Total |\n")
	fmt.Fprintf(&b, "|---|---|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n")
	for _, s := range summaries {
		defects := fmt.Sprintf("%d/%d/%d/%d/%d/%d",
			s.rep.OpenEdges, s.rep.NonManifoldEdges, s.rep.FlippedEdges,
			s.rep.CollapsedTris, s.rep.IsolatedFolds, s.rep.Crossings)
		p95, maxE, inv, t10, t20, s10, s20 := "—", "—", "—", "—", "—", "—", "—"
		if s.hasField {
			p95 = fmt.Sprintf("%.2e", s.field.SurfErrP95)
			maxE = fmt.Sprintf("%.2e", s.field.SurfErrMax)
			inv = strconv.Itoa(s.field.InvertedTris)
			t10 = fmt.Sprintf("%d (%.2f%%)", s.field.Tilted10, s.field.Tilted10Pct)
			t20 = fmt.Sprintf("%d (%.2f%%)", s.field.Tilted20, s.field.Tilted20Pct)
			s10 = fmt.Sprintf("%d (%.2f%%)", s.field.SmoothTilted10, s.field.SmoothTilted10Pct)
			s20 = fmt.Sprintf("%d (%.2f%%)", s.field.SmoothTilted20, s.field.SmoothTilted20Pct)
		}
		st12 := "—"
		if s.timing.hasS12 {
			st12 = fmt.Sprintf("%.2fs", s.timing.stage12.Seconds())
		}
		st3 := "—"
		if s.timing.hasS3 {
			st3 = fmt.Sprintf("%.2fs", s.timing.stage3.Seconds())
		}
		fmt.Fprintf(&b, "| `%s` | %s | %d | %d | `%s` | %.2f° | %.2f° | %.2f | %.2f | %.3f | %s | %s | %s | %s | %s | %s | %s | %.2f | %s | %s | %.2fs |\n",
			s.bodyName, s.category, s.depth, s.rep.Tris, defects,
			s.rep.MinAngleDeg, s.rep.P01AngleDeg, s.rep.MaxAspect, s.rep.P99Aspect, s.rep.EdgeLenCV,
			p95, maxE, inv, t10, t20, s10, s20, s.rep.SignedVolume, st12, st3, s.wallTime.Seconds())
	}

	hasPrims := false
	for _, s := range summaries {
		if s.prim.Valid {
			hasPrims = true
			break
		}
	}
	if hasPrims {
		fmt.Fprintf(&b, "\n## Analytical Primitive Fidelity\n\n")
		fmt.Fprintf(&b, "| Primitive | Off-Plane >10° | Off-Plane >20° | Max Corner Err (mm) | Rim Med Err (mm) | Rim Max Err (mm) | Apex Max X (mm) | Apex Blunting (mm) |\n")
		fmt.Fprintf(&b, "|---|---:|---:|---:|---:|---:|---:|---:|\n")
		for _, s := range summaries {
			if !s.prim.Valid {
				continue
			}
			p := s.prim
			corner, rimMed, rimMax, apexX, blunt := "—", "—", "—", "—", "—"
			switch p.Kind {
			case meshcheck.PrimitiveCube:
				corner = fmt.Sprintf("%.4f", p.MaxCornerErr)
			case meshcheck.PrimitiveCylinder:
				if p.RimSamples > 0 {
					rimMed = fmt.Sprintf("%.6f", p.RimMedErr)
					rimMax = fmt.Sprintf("%.6f", p.RimMaxErr)
				} else {
					rimMed = "0 samples"
					rimMax = "0 samples"
				}
			case meshcheck.PrimitiveWedge:
				corner = fmt.Sprintf("%.4f", p.MaxCornerErr)
				apexX = fmt.Sprintf("%.4f", p.ApexMaxX)
				blunt = fmt.Sprintf("%.4f", p.ApexBlunting)
			}
			fmt.Fprintf(&b, "| `%s` | %d | %d | %s | %s | %s | %s | %s |\n",
				s.bodyName, p.OffPlane10, p.OffPlane20, corner, rimMed, rimMax, apexX, blunt)
		}
	}

	return os.WriteFile(path, b.Bytes(), 0o644)
}

func loadCompiledBodies(path, defaultName string) ([]bodyMesh, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	// Multi-body GSL files write a ZIP of <bodyName>.stl in top-level return
	// order; preserve that order so bodies align 1-to-1 with return expressions
	// and per-body stderr phase logs.
	if len(data) >= 4 && data[0] == 'P' && data[1] == 'K' && data[2] == 3 && data[3] == 4 {
		zr, err := zip.NewReader(bytes.NewReader(data), int64(len(data)))
		if err != nil {
			return nil, fmt.Errorf("open zip: %w", err)
		}
		var bodies []bodyMesh
		for _, f := range zr.File {
			if !strings.HasSuffix(strings.ToLower(f.Name), ".stl") {
				continue
			}
			rc, err := f.Open()
			if err != nil {
				return nil, err
			}
			stlBytes, err := io.ReadAll(rc)
			rc.Close()
			if err != nil {
				return nil, err
			}
			tris, err := decodeBinarySTL(stlBytes)
			if err != nil {
				return nil, fmt.Errorf("%s: %w", f.Name, err)
			}
			name := strings.TrimSuffix(filepath.Base(f.Name), filepath.Ext(f.Name))
			bodies = append(bodies, bodyMesh{name: name, stl: stlBytes, tris: tris})
		}
		if len(bodies) == 0 {
			return nil, fmt.Errorf("zip archive contained no .stl entries")
		}
		return bodies, nil
	}

	tris, err := decodeBinarySTL(data)
	if err != nil {
		return nil, err
	}
	return []bodyMesh{{name: defaultName, stl: data, tris: tris}}, nil
}

func decodeBinarySTL(data []byte) ([][3][3]float32, error) {
	if len(data) < 84 {
		return nil, fmt.Errorf("binary STL too short (%d bytes)", len(data))
	}
	n := int(binary.LittleEndian.Uint32(data[80:84]))
	want := 84 + 50*n
	if len(data) < want {
		return nil, fmt.Errorf("binary STL truncated: have %d bytes, want %d for %d triangles", len(data), want, n)
	}
	tris := make([][3][3]float32, n)
	for i := range n {
		base := 84 + 50*i + 12
		for v := range 3 {
			for k := range 3 {
				off := base + 12*v + 4*k
				tris[i][v][k] = math.Float32frombits(binary.LittleEndian.Uint32(data[off : off+4]))
			}
		}
	}
	return tris, nil
}

func normF32Key(v [3]float32) [3]uint32 {
	norm := func(x float32) uint32 {
		if x == 0 {
			return math.Float32bits(0)
		}
		return math.Float32bits(x)
	}
	return [3]uint32{norm(v[0]), norm(v[1]), norm(v[2])}
}

// writeWeldedOBJ welds vertices by exact normalized IEEE-754 float32 bits and
// writes a clean indexed Wavefront OBJ file.
func writeWeldedOBJ(path, objectName string, tris [][3][3]float32) (int, error) {
	vertID := make(map[[3]uint32]int, len(tris)/2)
	verts := make([][3]float32, 0, len(tris)/2)
	faces := make([][3]int, len(tris))

	for i, tri := range tris {
		for k := range 3 {
			key := normF32Key(tri[k])
			id, ok := vertID[key]
			if !ok {
				id = len(verts) + 1 // OBJ indices are 1-based
				vertID[key] = id
				verts = append(verts, tri[k])
			}
			faces[i][k] = id
		}
	}

	f, err := os.Create(path)
	if err != nil {
		return 0, err
	}
	defer f.Close()

	w := bufio.NewWriterSize(f, 1<<20)
	fmt.Fprintf(w, "# Generated by omega-core meshreview\no %s\n", objectName)
	for _, v := range verts {
		w.WriteString("v ")
		w.WriteString(strconv.FormatFloat(float64(v[0]), 'g', -1, 32))
		w.WriteByte(' ')
		w.WriteString(strconv.FormatFloat(float64(v[1]), 'g', -1, 32))
		w.WriteByte(' ')
		w.WriteString(strconv.FormatFloat(float64(v[2]), 'g', -1, 32))
		w.WriteByte('\n')
	}
	for _, fc := range faces {
		fmt.Fprintf(w, "f %d %d %d\n", fc[0], fc[1], fc[2])
	}
	if err := w.Flush(); err != nil {
		return 0, err
	}
	return len(verts), f.Close()
}

func truncate(s string, maxLen int) string {
	if len(s) <= maxLen {
		return s
	}
	return s[:maxLen-1] + "…"
}
