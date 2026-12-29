// Command meshreview compiles one or more GSL files to welded Wavefront OBJ
// meshes and audits each body for watertightness, manifoldness, exact
// triangle-triangle self-intersections (internal/meshcheck), and FE triangle
// quality (shortest edge, minimum angle, worst aspect ratio, signed volume).
//
// Usage:
//
//	go run ./tool/meshreview [flags] <file1.gsl> [file2.gsl ...]
package main

import (
	"archive/zip"
	"bufio"
	"bytes"
	"encoding/binary"
	"flag"
	"fmt"
	"io"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/meshcheck"
)

type bodyMesh struct {
	name string
	stl  []byte
	tris [][3][3]float32
}

type qualityReport struct {
	tris             int
	verts            int
	openEdges        int
	nonManifoldEdges int
	flippedEdges     int
	collapsedTris    int
	isolatedFolds    int
	crossings        int
	minEdge          float64
	minAngleDeg      float64
	maxAspect        float64
	signedVolume     float64
}

func main() {
	outDir := flag.String("out", "tmp/meshreview", "Output directory for .obj meshes")
	subdivision := flag.Int("subdivision", 6, "Octree subdivision depth")
	algo := flag.String("algo", "certified-mdc", "Meshing algorithm (certified-mdc, simplex, mdc-repair, mdc, marching-cubes)")
	simplifyTol := flag.Float64("simplify-tol", -1, "Simplex simplification tolerance in mm (<0 = auto, 0 = raw undecimated)")
	remeshIterations := flag.Int("remesh-iterations", -1, "certified-mdc Stage 3 remesh iterations (<0 = CLI default, 0 = raw Stage 1+2)")
	creaseAngle := flag.Float64("crease-angle", 0, "certified-mdc Stage 3 sharp crease angle threshold in degrees (<=0 = CLI default)")
	targetEdgeLength := flag.Float64("target-edge-length", 0, "certified-mdc Stage 3 target edge length in mm (<=0 = auto)")
	remeshAdaptive := flag.String("remesh-adaptive", "", "certified-mdc Stage 3 adaptive sizing ('true', 'false', or '' for CLI default)")
	bbox := flag.String("bbox", "", "Optional bounding box (e.g. auto or x0,y0,z0,x1,y1,z1)")
	gslBin := flag.String("gsl", "./bin/gsl", "Path to the compiled gsl binary")
	keepSTL := flag.Bool("keep-stl", false, "Also copy the generated .stl files alongside .obj")
	flag.Usage = func() {
		fmt.Fprintf(os.Stderr, "Usage: go run ./tool/meshreview [flags] <file1.gsl> [file2.gsl ...]\n\nFlags:\n")
		flag.PrintDefaults()
	}
	flag.Parse()

	if flag.NArg() == 0 {
		flag.Usage()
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

	fmt.Printf("%-28s %8s %7s | %4s %3s %4s %3s %4s %5s | %8s %6s %7s | %10s | %6s | %s\n",
		"BODY", "TRIS", "VERTS", "HOLE", "NM", "FLIP", "COL", "FOLD", "CROSS",
		"MIN_E", "MIN_A", "MAX_AR", "VOL(mm3)", "TIME", "OBJ")
	fmt.Println(strings.Repeat("-", 153))

	failed := 0
	for idx, gslPath := range flag.Args() {
		stem := strings.TrimSuffix(filepath.Base(gslPath), filepath.Ext(gslPath))
		tmpOut := filepath.Join(tmpDir, fmt.Sprintf("%03d_%s.out", idx, stem))

		args := []string{
			"compile",
			"-t", "stl",
			"--algo", *algo,
			"--subdivision", strconv.Itoa(*subdivision),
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
		if *bbox != "" {
			args = append(args, "--bbox="+*bbox)
		}
		args = append(args, gslPath)

		t0 := time.Now()
		cmd := exec.Command(*gslBin, args...)
		var stderr bytes.Buffer
		cmd.Stderr = &stderr
		if err := cmd.Run(); err != nil {
			fmt.Fprintf(os.Stderr, "FAIL %s: gsl compile failed: %v\n%s\n", gslPath, err, stderr.String())
			failed++
			continue
		}
		elapsed := time.Since(t0)

		bodies, err := loadCompiledBodies(tmpOut, stem)
		if err != nil {
			fmt.Fprintf(os.Stderr, "FAIL %s: reading compiled STL: %v\n", gslPath, err)
			failed++
			continue
		}

		for _, b := range bodies {
			outName := b.name
			if len(bodies) > 1 {
				outName = stem + "_" + b.name
			}
			objPath := filepath.Join(*outDir, outName+".obj")
			nVerts, err := writeWeldedOBJ(objPath, outName, b.tris)
			if err != nil {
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

			rep := analyzeMesh(b.tris, nVerts)
			ok := rep.openEdges == 0 && rep.nonManifoldEdges == 0 &&
				rep.flippedEdges == 0 && rep.collapsedTris == 0 &&
				rep.isolatedFolds == 0 &&
				rep.crossings == 0 && rep.signedVolume > 0
			if !ok {
				failed++
			}
			fmt.Printf("%-28s %8d %7d | %4d %3d %4d %3d %4d %5d | %8.2e %5.2f° %7.1f | %10.2f | %5.2fs | %s\n",
				truncate(outName, 28), rep.tris, rep.verts,
				rep.openEdges, rep.nonManifoldEdges, rep.flippedEdges, rep.collapsedTris, rep.isolatedFolds, rep.crossings,
				rep.minEdge, rep.minAngleDeg, rep.maxAspect, rep.signedVolume,
				elapsed.Seconds(), objPath)
		}
	}

	if failed > 0 {
		fmt.Fprintf(os.Stderr, "\nFAILED: %d body/file check(s) had defects.\n", failed)
		os.Exit(1)
	}
	fmt.Printf("\nOK: all exported meshes are watertight, manifold, non-collapsed, and crossing-free.\n")
}

func loadCompiledBodies(path, defaultName string) ([]bodyMesh, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	// Multi-body GSL files write a ZIP of <bodyName>.stl; detect by ZIP magic.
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
		sort.Slice(bodies, func(i, j int) bool { return bodies[i].name < bodies[j].name })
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

func lessKey(a, b [3]uint32) bool {
	if a[0] != b[0] {
		return a[0] < b[0]
	}
	if a[1] != b[1] {
		return a[1] < b[1]
	}
	return a[2] < b[2]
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

func analyzeMesh(tris [][3][3]float32, nVerts int) qualityReport {
	type edgeKey struct{ a, b [3]uint32 }
	type edgeStat struct{ uses, net int }
	edges := make(map[edgeKey]edgeStat, len(tris)*3/2)

	rep := qualityReport{
		tris:        len(tris),
		verts:       nVerts,
		minEdge:     math.Inf(1),
		minAngleDeg: 180.0,
	}

	for _, tri := range tris {
		a, b, c := tri[0], tri[1], tri[2]
		ka, kb, kc := normF32Key(a), normF32Key(b), normF32Key(c)

		ab := [3]float32{b[0] - a[0], b[1] - a[1], b[2] - a[2]}
		ac := [3]float32{c[0] - a[0], c[1] - a[1], c[2] - a[2]}
		cx32 := ab[1]*ac[2] - ab[2]*ac[1]
		cy32 := ab[2]*ac[0] - ab[0]*ac[2]
		cz32 := ab[0]*ac[1] - ab[1]*ac[0]
		crossNorm2 := cx32*cx32 + cy32*cy32 + cz32*cz32
		if ka == kb || kb == kc || ka == kc || !(crossNorm2 > 0) || math.IsInf(float64(crossNorm2), 0) {
			rep.collapsedTris++
		}

		keys := [3][3]uint32{ka, kb, kc}
		for v := range 3 {
			u, w := keys[v], keys[(v+1)%3]
			if u == w {
				continue
			}
			dir := 1
			if lessKey(w, u) {
				u, w = w, u
				dir = -1
			}
			k := edgeKey{u, w}
			st := edges[k]
			st.uses++
			st.net += dir
			edges[k] = st
		}

		var p [3][3]float64
		for v := range 3 {
			for k := range 3 {
				p[v][k] = float64(tri[v][k])
			}
		}
		rep.signedVolume += (p[0][0]*(p[1][1]*p[2][2]-p[1][2]*p[2][1]) -
			p[0][1]*(p[1][0]*p[2][2]-p[1][2]*p[2][0]) +
			p[0][2]*(p[1][0]*p[2][1]-p[1][1]*p[2][0])) / 6.0

		var l [3]float64
		for v := range 3 {
			u := p[(v+1)%3]
			w := p[(v+2)%3]
			dx, dy, dz := u[0]-w[0], u[1]-w[1], u[2]-w[2]
			l[v] = math.Sqrt(dx*dx + dy*dy + dz*dz)
			if l[v] < rep.minEdge {
				rep.minEdge = l[v]
			}
		}
		ux, uy, uz := p[1][0]-p[0][0], p[1][1]-p[0][1], p[1][2]-p[0][2]
		vx, vy, vz := p[2][0]-p[0][0], p[2][1]-p[0][1], p[2][2]-p[0][2]
		cx, cy, cz := uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx
		area2 := math.Sqrt(cx*cx + cy*cy + cz*cz)
		maxL := math.Max(l[0], math.Max(l[1], l[2]))
		if area2 > 0 {
			alt := area2 / maxL
			aspect := maxL / alt
			if aspect > rep.maxAspect {
				rep.maxAspect = aspect
			}
			for v := range 3 {
				ea, eb, ec := l[(v+1)%3], l[(v+2)%3], l[v]
				if ea > 0 && eb > 0 {
					cosA := (ea*ea + eb*eb - ec*ec) / (2 * ea * eb)
					cosA = math.Max(-1, math.Min(1, cosA))
					ang := math.Acos(cosA) * 180 / math.Pi
					if ang < rep.minAngleDeg {
						rep.minAngleDeg = ang
					}
				}
			}
		} else {
			rep.minAngleDeg = 0
			rep.maxAspect = math.Inf(1)
		}
	}

	for _, st := range edges {
		switch {
		case st.uses == 1:
			rep.openEdges++
		case st.uses != 2:
			rep.nonManifoldEdges++
		case st.net != 0:
			rep.flippedEdges++
		}
	}

	rep.isolatedFolds = len(meshcheck.IsolatedFolds(tris, meshcheck.DefaultFoldAngleDeg))
	rep.crossings = len(meshcheck.Crossings(tris))
	return rep
}

func truncate(s string, maxLen int) string {
	if len(s) <= maxLen {
		return s
	}
	return s[:maxLen-1] + "…"
}
