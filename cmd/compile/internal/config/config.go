package config

import (
	"flag"
	"fmt"
	"io"
	"math"
	"path/filepath"
	"strconv"
	"strings"
)

// Target specifies the compilation output artifact format.
type Target string

const (
	TargetWGSL  Target = "wgsl"
	TargetSTL   Target = "stl"
	Target3MF   Target = "3mf"
	TargetGLB   Target = "glb"
	TargetTape  Target = "tape"
	TargetAudio Target = "audio"
	TargetAST   Target = "ast"
	TargetPNG   Target = "png"
	// TargetField is the field bundle a viewer draws: the WGSL and its shapes, parts, sliders, UI controls,
	// @scene and mesh grids, or the document's errors, as one JSON (internal/compile), the same as
	// gsl serve's /api/compile answers.
	TargetField Target = "field"
)

// multiStringFlag collects multiple instances of a flag into a string slice.
type multiStringFlag []string

func (m *multiStringFlag) String() string {
	return strings.Join(*m, ", ")
}

func (m *multiStringFlag) Set(val string) error {
	*m = append(*m, val)
	return nil
}

// Config encapsulates parsed CLI flags and configuration for compile.
type Config struct {
	Target      Target
	OutputPath  string
	MetaPath    string
	NoMeta      bool
	SourcePaths []string
	Subdivision int
	Bbox        [6]float32
	HasBbox     bool
	// AutoBbox: --bbox auto, the box the field fills, worked out from the program (a mesh target's).
	AutoBbox bool
	// Views, Width, Height, Extent, Light and Device are the png target's: the cameras, one panel's size in pixels,
	// the scene's half-size (0 frames the geometry), the light studio ground and what finds the hits, "trace" or
	// "fidget" (eval.LitOptions.Device).
	Views               string
	Width               int
	Height              int
	Extent              float64
	Light               bool
	Device              string
	Algo                string
	SimplifyTol         float64
	HasSimplifyTol      bool
	RemeshIterations    int
	HasRemeshIterations bool
	CreaseAngle         float64
	HasCreaseAngle      bool
	TargetEdgeLength    float64
	HasTargetEdgeLength bool
	RemeshAdaptive      bool
	HasRemeshAdaptive   bool
	Coatings            bool // the mesh targets': each surface moved by its materials' coatings
	Relief              bool // and by their relief
	Time                float64
	OptLevel            int
	Standalone          bool
	Verbose             bool
	Help                bool
	Version             bool
	Sources             []string
	IsStdin             bool
}

// defaultExt returns the file extension corresponding to the configured target.
func (c *Config) defaultExt() string {
	switch c.Target {
	case TargetWGSL:
		return ".wgsl"
	case TargetSTL:
		return ".stl"
	case Target3MF:
		return ".3mf"
	case TargetGLB:
		return ".glb"
	case TargetTape:
		return ".tape"
	case TargetAudio:
		return ".js"
	case TargetAST:
		return ".ast.json"
	case TargetPNG:
		return ".png"
	case TargetField:
		return ".field.json"
	default:
		return ".out"
	}
}

// ResolveOutputPath determines the final destination path for the compiled artifact.
func (c *Config) ResolveOutputPath() string {
	if c.OutputPath == "-" {
		return "-"
	}
	if c.OutputPath != "" {
		return c.OutputPath
	}
	if c.IsStdin {
		return "-"
	}
	ext := c.defaultExt()
	base := strings.TrimSuffix(c.Sources[0], filepath.Ext(c.Sources[0]))
	return base + ext
}

// ResolveMetaPath determines the companion JSON metadata destination path.
func (c *Config) ResolveMetaPath() string {
	if c.NoMeta {
		return ""
	}
	if c.MetaPath != "" {
		return c.MetaPath
	}
	out := c.ResolveOutputPath()
	if out == "-" {
		return ""
	}
	base := strings.TrimSuffix(out, filepath.Ext(out))
	if strings.HasSuffix(out, ".ast.json") {
		base = strings.TrimSuffix(out, ".ast.json")
	}
	return base + ".json"
}

// ParseFlags parses CLI arguments into a validated Config.
func ParseFlags(args []string) (*Config, error) {
	fs := flag.NewFlagSet("compile", flag.ContinueOnError)
	fs.SetOutput(io.Discard)

	var (
		targetStr        string
		outputStr        string
		metaStr          string
		noMeta           bool
		sourcePaths      multiStringFlag
		subdivision      int
		bboxStr          string
		algo             string
		simplifyTol      float64
		remeshIterations int
		creaseAngle      float64
		targetEdgeLength float64
		remeshAdaptive   bool
		coatings         bool
		relief           bool
		timeSec          float64
		optLevel         int
		standalone       bool
		verbose          bool
		help             bool
		showVersion      bool
		views            string
		sizeStr          string
		extent           float64
		light            bool
		device           string
	)

	// Target flag (-t, --target)
	fs.StringVar(&targetStr, "t", "wgsl", "Compilation output target (wgsl, stl, 3mf, glb, tape, audio, ast, png, field)")
	fs.StringVar(&targetStr, "target", "wgsl", "Compilation output target (wgsl, stl, 3mf, glb, tape, audio, ast, png, field)")

	// Output flag (-o, --output)
	fs.StringVar(&outputStr, "o", "", "Output destination path ('-' for stdout)")
	fs.StringVar(&outputStr, "output", "", "Output destination path ('-' for stdout)")

	// Meta flag (-m, --meta, --no-meta)
	fs.StringVar(&metaStr, "m", "", "Companion JSON metadata destination path")
	fs.StringVar(&metaStr, "meta", "", "Companion JSON metadata destination path")
	fs.BoolVar(&noMeta, "no-meta", false, "Suppress emission of companion metadata JSON")

	// Source paths (-I, --source-path)
	fs.Var(&sourcePaths, "I", "Root directory for package resolution (may be specified multiple times)")
	fs.Var(&sourcePaths, "source-path", "Root directory for package resolution (may be specified multiple times)")

	// Meshing flags
	fs.IntVar(&subdivision, "subdivision", 9, "Octree subdivision depth for mesh polygonization")
	fs.StringVar(&bboxStr, "bbox", "", "Bounding box as minX,minY,minZ,maxX,maxY,maxZ, or auto: the box the field fills (default: the @scene box, or auto without one)")
	fs.StringVar(&algo, "algo", "certified-mdc", "Meshing algorithm (certified-mdc, simplex, mdc-repair, mdc, or marching-cubes)")
	fs.Float64Var(&simplifyTol, "simplify-tol", -1, "Post-meshing QEM decimation tolerance in mm for simplex (default: auto cell-scaled; 0 disables decimation)")
	fs.IntVar(&remeshIterations, "remesh-iterations", 5, "Stage 3 isotropic remeshing iterations for certified-mdc (0 disables Stage 3 for raw Stage 1+2 output)")
	fs.Float64Var(&creaseAngle, "crease-angle", 30.0, "Sharp crease dihedral angle threshold in degrees for certified-mdc remeshing")
	fs.Float64Var(&targetEdgeLength, "target-edge-length", 0.0, "Target edge length in mm for certified-mdc remeshing (0 derives it automatically)")
	fs.BoolVar(&remeshAdaptive, "remesh-adaptive", false, "Use curvature-adaptive edge sizing for certified-mdc Stage 3 remeshing (default: uniform)")
	fs.BoolVar(&coatings, "coatings", false, "Mesh each surface moved out by its materials' coatings")
	fs.BoolVar(&relief, "relief", false, "Mesh each surface moved by its materials' relief")
	fs.Float64Var(&timeSec, "time", 0.0, "Animation time in seconds")
	fs.StringVar(&views, "views", "iso", "Cameras for the png target: presets or x,y,z directions, comma-separated")
	fs.StringVar(&sizeStr, "size", "640x480", "One png panel's size as WxH pixels")
	fs.Float64Var(&extent, "extent", 0, "The png scene's half-size in mm; 0 frames the geometry")
	fs.BoolVar(&light, "light", false, "A light studio ground for the png target instead of the dark canvas")
	fs.StringVar(&device, "device", "trace", "What finds the png target's hits: trace (the sphere tracer) or fidget (fidget's voxel render)")

	// Optimization & diagnostics
	fs.IntVar(&optLevel, "O", 1, "Optimization level (0 = debug, 1 = standard)")
	fs.IntVar(&optLevel, "opt-level", 1, "Optimization level (0 = debug, 1 = standard)")
	fs.BoolVar(&standalone, "standalone", false, "Append complete WebGPU raymarching runner harness to WGSL")
	fs.BoolVar(&verbose, "v", false, "Verbose diagnostic logging")
	fs.BoolVar(&verbose, "verbose", false, "Verbose diagnostic logging")

	// Help
	fs.BoolVar(&help, "h", false, "Display usage instructions")
	fs.BoolVar(&help, "help", false, "Display usage instructions")
	fs.BoolVar(&showVersion, "version", false, "Print the version and exit")

	if err := fs.Parse(args); err != nil {
		return nil, err
	}

	target := Target(strings.ToLower(strings.TrimSpace(targetStr)))
	switch target {
	case TargetWGSL, TargetSTL, Target3MF, TargetGLB, TargetTape, TargetAudio, TargetAST, TargetPNG, TargetField:
	default:
		return nil, fmt.Errorf("unsupported target %q; must be one of wgsl, stl, 3mf, glb, tape, audio, ast, png, field", targetStr)
	}

	var width, height int
	if _, err := fmt.Sscanf(sizeStr, "%dx%d", &width, &height); err != nil || width < 1 || height < 1 {
		return nil, fmt.Errorf("invalid --size %q; expected WxH in pixels, such as 640x480", sizeStr)
	}
	if extent < 0 {
		return nil, fmt.Errorf("invalid --extent %g; expected 0 (frame the geometry) or a half-size in mm", extent)
	}

	if subdivision < 1 {
		return nil, fmt.Errorf("subdivision depth must be >= 1, got %d", subdivision)
	}

	algo = strings.ToLower(strings.TrimSpace(algo))
	switch algo {
	case "certified-mdc", "simplex", "mdc-repair", "mdc", "marching-cubes":
	default:
		return nil, fmt.Errorf("unsupported --algo %q; must be one of certified-mdc, simplex, mdc-repair, mdc, marching-cubes", algo)
	}

	var (
		hasSimplifyTol      bool
		hasRemeshIterations bool
		hasCreaseAngle      bool
		hasTargetEdgeLength bool
		hasRemeshAdaptive   bool
	)
	fs.Visit(func(f *flag.Flag) {
		switch f.Name {
		case "simplify-tol":
			hasSimplifyTol = true
		case "remesh-iterations":
			hasRemeshIterations = true
		case "crease-angle":
			hasCreaseAngle = true
		case "target-edge-length":
			hasTargetEdgeLength = true
		case "remesh-adaptive":
			hasRemeshAdaptive = true
		}
	})
	if hasSimplifyTol && (math.IsNaN(simplifyTol) || math.IsInf(simplifyTol, 0) || simplifyTol < 0) {
		return nil, fmt.Errorf("invalid --simplify-tol %g; expected finite value >= 0 (0 disables decimation)", simplifyTol)
	}
	if remeshIterations < 0 {
		return nil, fmt.Errorf("invalid --remesh-iterations %d; expected >= 0 (0 disables Stage 3)", remeshIterations)
	}
	if math.IsNaN(creaseAngle) || math.IsInf(creaseAngle, 0) || creaseAngle <= 0 || creaseAngle > 180 {
		return nil, fmt.Errorf("invalid --crease-angle %g; expected finite value in (0, 180] degrees", creaseAngle)
	}
	if math.IsNaN(targetEdgeLength) || math.IsInf(targetEdgeLength, 0) || targetEdgeLength < 0 {
		return nil, fmt.Errorf("invalid --target-edge-length %g; expected finite value >= 0 (0 selects auto)", targetEdgeLength)
	}

	var (
		bbox     [6]float32
		hasBbox  bool
		autoBbox bool
	)
	if strings.EqualFold(strings.TrimSpace(bboxStr), "auto") {
		autoBbox = true
	} else if bboxStr != "" {
		parts := strings.Split(bboxStr, ",")
		if len(parts) != 6 {
			return nil, fmt.Errorf("invalid --bbox %q; expected 6 comma-separated floats (minX,minY,minZ,maxX,maxY,maxZ)", bboxStr)
		}
		for i, part := range parts {
			val, err := strconv.ParseFloat(strings.TrimSpace(part), 32)
			if err != nil {
				return nil, fmt.Errorf("invalid float in --bbox %q: %w", part, err)
			}
			bbox[i] = float32(val)
		}
		if bbox[0] > bbox[3] || bbox[1] > bbox[4] || bbox[2] > bbox[5] {
			return nil, fmt.Errorf("invalid --bbox; min bounds must not exceed max bounds: %v", bbox)
		}
		hasBbox = true
	}

	sources := fs.Args()
	isStdin := len(sources) == 0

	return &Config{
		Target:              target,
		OutputPath:          outputStr,
		MetaPath:            metaStr,
		NoMeta:              noMeta,
		SourcePaths:         sourcePaths,
		Subdivision:         subdivision,
		Bbox:                bbox,
		HasBbox:             hasBbox,
		AutoBbox:            autoBbox,
		Views:               views,
		Width:               width,
		Height:              height,
		Extent:              extent,
		Light:               light,
		Device:              device,
		Algo:                algo,
		SimplifyTol:         simplifyTol,
		HasSimplifyTol:      hasSimplifyTol,
		RemeshIterations:    remeshIterations,
		HasRemeshIterations: hasRemeshIterations,
		CreaseAngle:         creaseAngle,
		HasCreaseAngle:      hasCreaseAngle,
		TargetEdgeLength:    targetEdgeLength,
		HasTargetEdgeLength: hasTargetEdgeLength,
		RemeshAdaptive:      remeshAdaptive,
		HasRemeshAdaptive:   hasRemeshAdaptive,
		Coatings:            coatings,
		Relief:              relief,
		Time:                timeSec,
		OptLevel:            optLevel,
		Standalone:          standalone,
		Verbose:             verbose,
		Help:                help,
		Version:             showVersion,
		Sources:             sources,
		IsStdin:             isStdin,
	}, nil
}
