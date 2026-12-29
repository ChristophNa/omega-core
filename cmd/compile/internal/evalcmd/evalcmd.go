// Package evalcmd is `compile eval`, which `gsl eval` runs: questions asked of a GSL document's field -- its values
// and gradients at points, an extremum, a sound proof over a region, its bounds, points on its surface, its volume,
// a picture of it -- as JSON requests, each answered by the eval package.
//
// One request is read from a file or stdin and answered on stdout; or, with --stdio, a session answers one request
// per line for as long as stdin is open, keeping one evaluator (and its query cache) for each set of source paths.
package evalcmd

import (
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/Gradient-Control-Laboratories/omega-core/assembler"
	"github.com/Gradient-Control-Laboratories/omega-core/eval"
	"github.com/Gradient-Control-Laboratories/omega-core/parser"
)

// Exit codes of one request: answered (a disproven claim is an answer), the query failed, the request is malformed.
const (
	exitAnswered  = 0
	exitFailed    = 1
	exitMalformed = 2
)

// sessionCache is how many prepared queries a session's evaluator keeps (eval.Evaluator.CacheQueries).
const sessionCache = 64

const usage = `Usage of compile eval (gsl eval):
  gsl eval [-I DIR]... REQUEST.json    answer one JSON request (- reads it from stdin)
  gsl eval [-I DIR]... --stdio         a session: one JSON request per line in, one JSON response per line out

Flags:
  -I, --source-path string
        Root directory for package resolution (may be specified multiple times; default: the document's folder)
      --stdio
        Answer requests line by line until stdin closes
  -h, --help
        Display usage instructions

A request names its op and its document, by path ("source") or text ("code"):
  {"id": 1, "op": "eval", "source": "part.gsl", "exprs": ["body", "body.dp"], "points": [[0, 0, 5]]}

  op         fields beyond id, source|code, defs
  eval       exprs, points                            values and gradients at each point
  extremum   expr, region, mode, tolerance, lipschitz  min and/or max; the bound assumes the Lipschitz constant
  certify    expr, region, threshold, tolerance,      a sound proof that expr >= threshold over the region
             params | overSliders | overTolerances    (and over the parameter ranges, or every x.tolerance)
  bounds     expr, region, resolution                 a box proven to hold all of expr < 0 ("proven"); else a
                                                      fit on a grid that can miss thin walls, and "reason"
  surface    expr, points, maxIters, tolerance        each point moved onto expr = 0
  volume     expr, region, relativeTolerance,         the volume where expr < 0, bracketed; "converged" says the
             timeLimit                                bracket met the tolerance, "reason" why it did not; it
                                                      stops after timeLimit seconds, 10 unless named
  describe                                            the sliders, top-level names and returns
  render     out, expr, views | camera, width, height,  a PNG at out, as compile -t png draws it; expr defaults
             light, extent, time, device, colors,      to the returns, each in its own colour; and with buffers,
             noMaterials, environment,                 its linear images as raw files beside it
             environmentTurn, glassSamples, buffers
  mesh       out, region, subdivision, algorithm,      a .glb at out: a node per return, a normal per vertex from
             remeshIterations, creaseAngleDeg,         the field's gradient; and each body's counts and volume
             targetEdgeLength, remeshAdaptive, time,
             coatings, relief
  shader     target, outDir                            the field as a library a host's shader calls, in "wgsl" or
                                                       "glsl-es300": gsl_field and gsl_march, a uniform block
                                                       for time and the sliders, and its textures as files

"defs" are GSL statements in the document's scope; one naming a declared name replaces it ("skin = 1.6;").
"condition" is the state of the surfaces eval, extremum, certify, bounds, surface, volume and mesh read: "as-built"
(the default: the field as the document builds it), "nominal" (each surface moved out by its materials' coatings) or
"as-made" (by their coatings and their relief, as render draws it) or "max-material" (coatings on, relief at its peaks:
as nominal until spreads exist); mesh then meshes as with "coatings" and "relief". "min-material" is refused: shift
the claim's band by the surface's material.reliefDepth.
"expr" defaults to the union of the document's returns, and eval's "exprs" to each of them.
"region" is [x0, y0, z0, x1, y1, z1] in mm.
render's "views" is compile's --views ("iso,top,-1,1,0.6"), its size 640 by 480 unless named. Or "camera" places
one view: {"pos", "right", "up", "fwd": [x, y, z], "tanFov": [x, y], "ortho"}, in world Z-up coordinates; tanFov
is the tangent of each half-angle, or each half-size in mm when ortho; it draws the box of half-size "extent" about
the origin, which it then needs. "device" is compile's --device: "trace" (the default) or "fidget". "colors" are
the bodies' colours, [r, g, b] in 0..1 as a colour field's, in place of the palette where the document authors none
(the list repeats for more bodies); "noMaterials" draws without the materials.
"environment" is a viewer lighting preset ("Viewer", "Softbox", "Overcast", "Horizon"), turned "environmentTurn"
degrees; "glassSamples" is how many rays a rough glass interface takes (0: 4).
render's "buffers" ("depth", "body", "glass", "rgb", "radiance") are written beside the PNG as raw little-endian
files, rows from the top, x fastest, named for out ("cut.depth.raw"; "cut.2.depth.raw" for the second view): depth,
float32 mm along the camera's forward axis; body, int32, the index of the body hit ("bodies"), 0 for none; glass,
uint8, 1 where the hit transmits; rgb, 3 float32, the colour tone-mapped in linear light (the PNG is its sRGB
encoding); radiance, 3 float32, before tone mapping, 0 where glass. Where nothing is hit, each is 0. The response's
"buffers" give each file's view, name, path, format, components and size.
mesh's "region" defaults to the box the field fills (compile's --bbox auto), "subdivision" to 9 and "algorithm"
to "certified-mdc" (or "simplex", "mdc-repair", "mdc", "marching-cubes"); for "certified-mdc", "remeshIterations"
(optional int >= 0, default 5; 0 disables Stage 3 for raw Stage 1+2 output), "creaseAngleDeg" (optional float in
(0, 180], default 30), "targetEdgeLength" (optional float >= 0 in mm, 0 = auto), and "remeshAdaptive" (optional bool,
default false) configure Stage 3 remeshing; "simplifyTolerance" (optional float in mm, 0 disables decimation) configures
simplex post-decimation; the response's "region" is the box that was meshed. "coatings" and "relief" mesh each
surface moved by its materials' coatings and relief, as compile's --coatings and --relief; a region worked out for the
part is then grown 3 mm, and the normals are the facets' average.
shader's "code" has no entry point: a host adds its own, binds a buffer of "blockBytes" to "uniformBlock" and
writes each of "uniforms" and "sliders" at its "offset", and loads each of "textures" from its "path" (raw texels,
written under "outDir"). "region" is the box to march: the @scene box, or the box the field fills.
Each response is {"id", "ok": true, ...} or {"id", "ok": false, "error"}. A value that is not finite is null.
Exit codes (one request): 0 answered, 1 the query failed, 2 a malformed request.
`

// Run is `compile eval ARGS`; it returns the process's exit code.
func Run(ctx context.Context, args []string, stdin io.Reader, stdout, stderr io.Writer) int {
	var paths sourcePaths
	flags := flag.NewFlagSet("eval", flag.ContinueOnError)
	flags.SetOutput(io.Discard)
	flags.Var(&paths, "I", "")
	flags.Var(&paths, "source-path", "")
	stdio := flags.Bool("stdio", false, "")
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			fmt.Fprint(stdout, usage)
			return exitAnswered
		}
		fmt.Fprintf(stderr, "eval: %v\n\n%s", err, usage)
		return exitMalformed
	}
	s := &server{paths: paths, cache: *stdio, evaluators: map[string]*eval.Evaluator{}}
	if *stdio {
		if flags.NArg() != 0 {
			fmt.Fprintf(stderr, "eval: --stdio reads its requests from stdin, not %q\n", flags.Arg(0))
			return exitMalformed
		}
		return s.session(ctx, stdin, stdout, stderr)
	}
	if flags.NArg() != 1 {
		fmt.Fprintf(stderr, "eval: name one request file, or - to read it from stdin\n\n%s", usage)
		return exitMalformed
	}
	var data []byte
	var err error
	if flags.Arg(0) == "-" {
		data, err = io.ReadAll(stdin)
	} else {
		data, err = os.ReadFile(flags.Arg(0))
	}
	if err != nil {
		fmt.Fprintf(stderr, "eval: %v\n", err)
		return exitMalformed
	}
	response, code := s.answer(ctx, data)
	writeLine(stdout, response)
	return code
}

type sourcePaths []string

func (p *sourcePaths) String() string { return strings.Join(*p, ",") }

func (p *sourcePaths) Set(value string) error {
	*p = append(*p, value)
	return nil
}

// server answers requests with one evaluator per set of source paths and mesh folder.
type server struct {
	paths      []string
	cache      bool
	evaluators map[string]*eval.Evaluator
}

// evaluator is the evaluator for documents whose packages resolve against paths and whose importMesh files sit in
// docDir: a mesh is read from docDir, else from under a source path.
func (s *server) evaluator(paths []string, docDir string) *eval.Evaluator {
	key := strings.Join(append([]string{docDir}, paths...), "\x00")
	if e, ok := s.evaluators[key]; ok {
		return e
	}
	var opts []assembler.Option
	if len(paths) > 0 {
		opts = append(opts, assembler.WithSourcePaths(paths...))
	}
	e := eval.New(nil, nil, opts...)
	meshDirs := []string{docDir}
	for _, p := range paths {
		if filepath.Clean(p) != filepath.Clean(docDir) {
			meshDirs = append(meshDirs, p)
		}
	}
	e.LoadMeshesFrom(meshDirs...)
	if s.cache {
		e.CacheQueries(sessionCache)
	}
	s.evaluators[key] = e
	return e
}

// session answers each line of in on out until in closes. A request that fails is answered, never fatal.
func (s *server) session(ctx context.Context, in io.Reader, out, stderr io.Writer) int {
	reader := bufio.NewReaderSize(in, 1<<20)
	writer := bufio.NewWriter(out)
	for {
		line, err := reader.ReadBytes('\n')
		if len(bytes.TrimSpace(line)) > 0 {
			response, _ := s.answer(ctx, line)
			writeLine(writer, response)
			if flushErr := writer.Flush(); flushErr != nil {
				fmt.Fprintf(stderr, "eval: %v\n", flushErr)
				return exitFailed
			}
		}
		if err == io.EOF {
			return exitAnswered
		}
		if err != nil {
			fmt.Fprintf(stderr, "eval: reading requests: %v\n", err)
			return exitFailed
		}
	}
}

// request is every field any op reads; an op ignores the ones it does not use.
type request struct {
	ID                json.RawMessage       `json:"id"`
	Op                string                `json:"op"`
	Source            string                `json:"source"`
	Code              *string               `json:"code"`
	Defs              string                `json:"defs"`
	Expr              string                `json:"expr"`
	Exprs             []string              `json:"exprs"`
	Points            [][3]float64          `json:"points"`
	Region            *[6]float64           `json:"region"`
	Mode              string                `json:"mode"`
	Tolerance         float64               `json:"tolerance"`
	Lipschitz         float64               `json:"lipschitz"`
	Threshold         *float64              `json:"threshold"`
	Params            map[string][2]float64 `json:"params"`
	OverSliders       bool                  `json:"overSliders"`
	OverTolerances    bool                  `json:"overTolerances"`
	Resolution        int                   `json:"resolution"`
	MaxIters          int                   `json:"maxIters"`
	RelativeTolerance float64               `json:"relativeTolerance"`
	TimeLimit         float64               `json:"timeLimit"`
	Out               string                `json:"out"`
	Views             string                `json:"views"`
	Width             int                   `json:"width"`
	Height            int                   `json:"height"`
	Light             bool                  `json:"light"`
	Extent            float64               `json:"extent"`
	Time              float64               `json:"time"`
	Subdivision       int                   `json:"subdivision"`
	Algorithm         string                `json:"algorithm"`
	SimplifyTolerance *float64              `json:"simplifyTolerance"`
	RemeshIterations  *int                  `json:"remeshIterations"`
	CreaseAngleDeg    *float64              `json:"creaseAngleDeg"`
	TargetEdgeLength  *float64              `json:"targetEdgeLength"`
	RemeshAdaptive    *bool                 `json:"remeshAdaptive"`
	Coatings          bool                  `json:"coatings"`
	Relief            bool                  `json:"relief"`
	Condition         string                `json:"condition"`
	Target            string                `json:"target"`
	OutDir            string                `json:"outDir"`
	Device            string                `json:"device"`
	Camera            *camera               `json:"camera"`
	Colors            [][3]float64          `json:"colors"`
	NoMaterials       bool                  `json:"noMaterials"`
	Environment       string                `json:"environment"`
	EnvironmentTurn   float64               `json:"environmentTurn"`
	GlassSamples      int                   `json:"glassSamples"`
	Buffers           []string              `json:"buffers"`
}

// camera is render's explicit camera (eval.LitCamera), in world Z-up coordinates.
type camera struct {
	Pos    [3]float64 `json:"pos"`
	Right  [3]float64 `json:"right"`
	Up     [3]float64 `json:"up"`
	Fwd    [3]float64 `json:"fwd"`
	TanFov [2]float64 `json:"tanFov"`
	Ortho  bool       `json:"ortho"`
}

// malformed is a request the command cannot read or that lacks what its op needs: exit 2, not a query that failed.
type malformed struct{ msg string }

func (m malformed) Error() string { return m.msg }

func malformedf(format string, args ...any) error { return malformed{fmt.Sprintf(format, args...)} }

// answer is the response to one request and the exit code it earns.
func (s *server) answer(ctx context.Context, data []byte) (map[string]any, int) {
	var req request
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	err := decoder.Decode(&req)
	if err == nil && decoder.More() {
		err = errors.New("one JSON object per request")
	}
	if err != nil {
		var id struct {
			ID json.RawMessage `json:"id"`
		}
		_ = json.Unmarshal(data, &id)
		return failure(id.ID, fmt.Sprintf("a malformed request: %v", err)), exitMalformed
	}
	fields, err := s.dispatch(ctx, &req)
	if err != nil {
		code := exitFailed
		var bad malformed
		if errors.As(err, &bad) {
			code = exitMalformed
		}
		return failure(req.ID, err.Error()), code
	}
	response := map[string]any{"id": req.ID, "ok": true}
	for k, v := range fields {
		response[k] = v
	}
	return response, exitAnswered
}

func failure(id json.RawMessage, msg string) map[string]any {
	return map[string]any{"id": id, "ok": false, "error": msg}
}

func (s *server) dispatch(ctx context.Context, req *request) (map[string]any, error) {
	switch req.Op {
	case "eval", "extremum", "certify", "bounds", "surface", "volume", "describe", "render", "mesh", "shader":
	case "":
		return nil, malformedf("name an op: eval, extremum, certify, bounds, surface, volume, describe, render, mesh or shader")
	default:
		return nil, malformedf("op %q: one of eval, extremum, certify, bounds, surface, volume, describe, render, mesh or shader", req.Op)
	}
	if req.Op != "eval" && len(req.Exprs) > 0 {
		return nil, malformedf("exprs is eval's; %s takes one expr", req.Op)
	}
	condition, err := eval.ParseCondition(req.Condition)
	if err != nil {
		return nil, malformed{err.Error()}
	}
	if condition != eval.AsBuilt && (req.Op == "describe" || req.Op == "render" || req.Op == "shader") {
		return nil, malformedf("condition is for the field queries; %s does not take it", req.Op)
	}
	code, paths, docDir, err := s.document(req)
	if err != nil {
		return nil, err
	}
	e := s.evaluator(paths, docDir)
	// A session's evaluator serves every request on its paths, so each request sets its own condition.
	if err := e.SetCondition(condition); err != nil {
		return nil, malformed{err.Error()}
	}
	switch req.Op {
	case "eval":
		return evalPoints(ctx, e, code, req)
	case "extremum":
		return extremum(ctx, e, code, req)
	case "certify":
		return certify(ctx, e, code, req)
	case "bounds":
		return bounds(ctx, e, code, req)
	case "surface":
		return surface(ctx, e, code, req)
	case "volume":
		return volume(ctx, e, code, req)
	case "render":
		return render(ctx, e, code, req)
	case "mesh":
		return meshFile(ctx, e, code, req)
	case "shader":
		return shaderLibrary(ctx, e, code, req)
	default:
		return describe(code)
	}
}

// document is the request's GSL text, the source paths its imports resolve against (-I when given, else the folder
// of the file it names) and the folder its importMesh files sit in (the file's, or the working directory for code).
func (s *server) document(req *request) (string, []string, string, error) {
	var code string
	paths := s.paths
	docDir := "."
	switch {
	case req.Source != "" && req.Code != nil:
		return "", nil, "", malformedf("name the document once: source or code, not both")
	case req.Code != nil:
		code = *req.Code
	case req.Source != "":
		data, err := os.ReadFile(req.Source)
		if err != nil {
			return "", nil, "", fmt.Errorf("reading %s: %w", req.Source, err)
		}
		code = string(data)
		docDir = filepath.Dir(req.Source)
		if len(paths) == 0 {
			paths = []string{docDir}
		}
	default:
		return "", nil, "", malformedf("name the document: source (a .gsl path) or code (its text)")
	}
	return code, paths, docDir, nil
}

// expr is the request's expression, or the union of the document's returns.
func expr(req *request, code string) (string, error) {
	if req.Expr != "" {
		return req.Expr, nil
	}
	returns := eval.TopLevelReturnExprs(code)
	switch len(returns) {
	case 0:
		return "", errors.New("the document returns nothing: name an expr")
	case 1:
		return returns[0], nil
	default:
		return "min(" + strings.Join(returns, ", ") + ")", nil
	}
}

// region is the request's region, which must be given and have extent on every axis.
func region(req *request) ([6]float64, error) {
	if req.Region == nil {
		return [6]float64{}, malformedf("%s names its region, [x0, y0, z0, x1, y1, z1] in mm: it is part of the answer", req.Op)
	}
	return checkRegion(*req.Region)
}

func checkRegion(r [6]float64) ([6]float64, error) {
	for k := 0; k < 3; k++ {
		if !(r[k+3] > r[k]) {
			return r, malformedf("region %v: its max must exceed its min on every axis", r)
		}
	}
	return r, nil
}

func nonNegative(name string, v float64) error {
	if v < 0 || math.IsNaN(v) {
		return malformedf("%s %g: zero for the default, or more", name, v)
	}
	return nil
}

func evalPoints(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	if req.Expr != "" {
		return nil, malformedf("eval takes exprs, a list, not expr")
	}
	exprs := req.Exprs
	if len(exprs) == 0 {
		// As expr defaults to the returns for the other ops; here each is its own group.
		if exprs = eval.TopLevelReturnExprs(code); len(exprs) == 0 {
			return nil, errors.New("the document returns nothing: name its exprs")
		}
	}
	if len(req.Points) == 0 {
		return nil, malformedf("eval names its points, [[x, y, z], ...] in mm")
	}
	groups, err := e.EvalGsl(ctx, nil, code, req.Defs, exprs, req.Points)
	if err != nil {
		return nil, err
	}
	out := make([]map[string]any, 0, len(groups))
	for i, g := range groups {
		values := make([][]f32, len(g.Samples))
		gradients := make([][][3]f32, len(g.Samples))
		for c, component := range g.Samples {
			for _, sample := range component {
				values[c] = append(values[c], f32(sample.Value))
				gradients[c] = append(gradients[c], [3]f32{f32(sample.Dx), f32(sample.Dy), f32(sample.Dz)})
			}
		}
		group := map[string]any{"type": g.TypeName, "values": values, "gradients": gradients}
		// A call returning several values gives several groups for one expr: then a group is known by its place only.
		if len(groups) == len(exprs) {
			group["expr"] = exprs[i]
		}
		out = append(out, group)
	}
	return map[string]any{"groups": out}, nil
}

func extremum(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	switch req.Mode {
	case "", "min", "max", "both":
	default:
		return nil, malformedf("mode %q: min, max or both", req.Mode)
	}
	if err := errors.Join(nonNegative("tolerance", req.Tolerance), nonNegative("lipschitz", req.Lipschitz)); err != nil {
		return nil, err
	}
	box, err := region(req)
	if err != nil {
		return nil, err
	}
	x, err := expr(req, code)
	if err != nil {
		return nil, err
	}
	r, err := e.Extremum(ctx, nil, code, req.Defs, x, box, req.Mode, req.Tolerance, req.Lipschitz)
	if err != nil {
		return nil, err
	}
	out := map[string]any{
		"expr": x, "mode": r.Mode, "tolerance": f64(r.Tolerance), "evals": r.Evals,
		// The bound holds only if |grad expr| <= lipschitz everywhere in the region; the sample is a true value.
		"assumes": map[string]any{"lipschitz": f64(r.Lipschitz)},
	}
	if r.Mode == "min" || r.Mode == "both" {
		out["min"], out["minAt"], out["minLower"], out["minConverged"] = f64(r.Min), vec(r.MinAt[:]), f64(r.MinLower), r.MinConverged
	}
	if r.Mode == "max" || r.Mode == "both" {
		out["max"], out["maxAt"], out["maxUpper"], out["maxConverged"] = f64(r.Max), vec(r.MaxAt[:]), f64(r.MaxUpper), r.MaxConverged
	}
	return out, nil
}

func certify(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	if req.Threshold == nil {
		return nil, malformedf("certify names its threshold: it proves expr >= threshold")
	}
	if req.OverSliders && len(req.Params) > 0 {
		return nil, malformedf("certify over the document's sliders (overSliders) or over params, not both")
	}
	if req.OverTolerances && (req.OverSliders || len(req.Params) > 0) {
		return nil, malformedf("certify over the document's tolerances (overTolerances) alone, not with overSliders or params")
	}
	if err := nonNegative("tolerance", req.Tolerance); err != nil {
		return nil, err
	}
	box, err := region(req)
	if err != nil {
		return nil, err
	}
	x, err := expr(req, code)
	if err != nil {
		return nil, err
	}
	var r *eval.CertifyResult
	switch {
	case req.OverTolerances:
		r, err = e.CertifyOverTolerances(ctx, nil, code, req.Defs, x, box, *req.Threshold, req.Tolerance)
	case req.OverSliders:
		r, err = e.CertifyOverSliders(ctx, nil, code, req.Defs, x, box, *req.Threshold, req.Tolerance)
	case len(req.Params) > 0:
		r, err = e.CertifyParams(ctx, nil, code, req.Defs, x, box, *req.Threshold, req.Tolerance, req.Params)
	default:
		r, err = e.Certify(ctx, nil, code, req.Defs, x, box, *req.Threshold, req.Tolerance)
	}
	if err != nil {
		return nil, err
	}
	out := map[string]any{
		"expr": x, "threshold": f64(r.Threshold), "tolerance": f64(r.Tolerance), "evals": r.Evals,
		"regionLower": f64(r.RegionLower), "regionUpper": f64(r.RegionUpper),
	}
	if r.Params != nil {
		out["params"] = ranges(r.Params)
	}
	switch {
	case r.Proven:
		out["verdict"] = "proven"
	case r.Disproven:
		out["verdict"] = "disproven"
		out["counterBox"], out["counterUpper"] = vec(r.CounterBox[:]), f64(r.CounterUpper)
		if r.CounterParams != nil {
			out["counterParams"] = ranges(r.CounterParams)
		}
	default:
		out["verdict"], out["reason"] = "indeterminate", r.Reason
		out["worstBox"], out["worstLower"] = vec(r.WorstBox[:]), f64(r.WorstLower)
		if r.WorstParams != nil {
			out["worstParams"] = ranges(r.WorstParams)
		}
	}
	return out, nil
}

func bounds(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	var box [6]float64 // zero: the evaluator's default search region
	if req.Region != nil {
		var err error
		if box, err = checkRegion(*req.Region); err != nil {
			return nil, err
		}
	}
	if req.Resolution < 0 {
		return nil, malformedf("resolution %d: zero for the default, or more", req.Resolution)
	}
	x, err := expr(req, code)
	if err != nil {
		return nil, err
	}
	r, err := e.Enclose(ctx, nil, code, req.Defs, x, box, req.Resolution)
	if err != nil {
		return nil, err
	}
	out := map[string]any{
		"expr": x, "found": r.Found, "bboxMin": vec(r.BboxMin[:]), "bboxMax": vec(r.BboxMax[:]),
		"cellSize": vec(r.CellSize[:]), "resolution": r.Resolution, "minValue": f32(r.MinValue), "minAt": vec(r.MinAt[:]),
		"proven": r.Proven, "evals": r.Evals,
	}
	if !r.Proven {
		out["reason"] = r.Reason
	}
	return out, nil
}

func surface(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	if len(req.Points) == 0 {
		return nil, malformedf("surface names its points, [[x, y, z], ...] in mm")
	}
	if req.MaxIters < 0 {
		return nil, malformedf("maxIters %d: zero for the default, or more", req.MaxIters)
	}
	if err := nonNegative("tolerance", req.Tolerance); err != nil {
		return nil, err
	}
	x, err := expr(req, code)
	if err != nil {
		return nil, err
	}
	samples, err := e.SurfacePoint(ctx, nil, code, req.Defs, x, req.Points, req.MaxIters, req.Tolerance)
	if err != nil {
		return nil, err
	}
	out := make([]map[string]any, len(samples))
	for i, sample := range samples {
		out[i] = map[string]any{"point": vec(sample.Point[:]), "normal": vec(sample.Normal[:]),
			"value": f64(sample.Value), "converged": sample.Converged}
	}
	return map[string]any{"expr": x, "samples": out}, nil
}

func volume(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	if err := nonNegative("relativeTolerance", req.RelativeTolerance); err != nil {
		return nil, err
	}
	if err := nonNegative("timeLimit", req.TimeLimit); err != nil {
		return nil, err
	}
	box, err := region(req)
	if err != nil {
		return nil, err
	}
	x, err := expr(req, code)
	if err != nil {
		return nil, err
	}
	limit := time.Duration(req.TimeLimit * float64(time.Second))
	if req.TimeLimit > 0 && limit <= 0 {
		limit = 1 // a limit too short for a nanosecond is the shortest one, not the default
	}
	r, err := e.VolumeWithin(ctx, nil, code, req.Defs, x, box, req.RelativeTolerance, limit)
	if err != nil {
		return nil, err
	}
	out := map[string]any{"expr": x, "lowerMm3": f64(r.Lower), "upperMm3": f64(r.Upper), "evals": r.Evals,
		"converged": r.Converged}
	if !r.Converged {
		out["reason"] = r.Reason
	}
	return out, nil
}

// The panel size render draws when the request names none: compile -t png's.
const (
	renderWidth  = 640
	renderHeight = 480
)

// render draws expr, or the document's returns each in its own colour, into the PNG at req.Out: compile -t png's
// picture, with defs and expr.
func render(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	if req.Out == "" {
		return nil, malformedf("render names out, the PNG to write")
	}
	if req.Camera != nil && req.Views != "" {
		return nil, malformedf("render takes views or a camera, not both")
	}
	if req.Camera != nil && req.Extent <= 0 {
		return nil, malformedf("a camera needs extent, the half-size in mm of the box about the origin it draws")
	}
	if req.GlassSamples < 0 {
		return nil, malformedf("glassSamples %d: zero for the default, or more", req.GlassSamples)
	}
	if err := checkBuffers(req.Buffers); err != nil {
		return nil, err
	}
	var cameras []eval.LitView
	if req.Camera == nil {
		views := req.Views
		if views == "" {
			views = "iso"
		}
		var err error
		if cameras, err = eval.ParseViews(views); err != nil {
			return nil, malformedf("views: %v", err)
		}
	} else {
		cameras = []eval.LitView{{}}
	}
	width, height := req.Width, req.Height
	if width == 0 {
		width = renderWidth
	}
	if height == 0 {
		height = renderHeight
	}
	if width < 1 || height < 1 {
		return nil, malformedf("a panel of %dx%d pixels: each side is at least 1", width, height)
	}
	if err := nonNegative("extent", req.Extent); err != nil {
		return nil, err
	}
	panels := make([]eval.LitOptions, len(cameras))
	for i, v := range cameras {
		v.Light = req.Light
		v.Environment, v.EnvironmentTurn, v.GlassSamples = req.Environment, req.EnvironmentTurn, req.GlassSamples
		opts := v.Options(width, height, req.Extent, req.Time)
		opts.Device, opts.Colors, opts.NoMaterials = req.Device, req.Colors, req.NoMaterials
		if c := req.Camera; c != nil {
			opts.Camera = &eval.LitCamera{Pos: c.Pos, Right: c.Right, Up: c.Up, Fwd: c.Fwd, TanFov: c.TanFov, Ortho: c.Ortho}
		}
		panels[i] = opts
	}
	var data []byte
	var lins []*eval.LitLinear
	var err error
	if len(req.Buffers) > 0 {
		data, lins, err = e.RenderPanelsWithLinear(ctx, nil, code, req.Defs, req.Expr, panels)
	} else {
		data, err = e.RenderPanels(ctx, nil, code, req.Defs, req.Expr, panels)
	}
	if err != nil {
		return nil, err
	}
	out, err := filepath.Abs(req.Out)
	if err != nil {
		return nil, err
	}
	if err := os.MkdirAll(filepath.Dir(out), 0o755); err != nil {
		return nil, err
	}
	if err := os.WriteFile(out, data, 0o644); err != nil {
		return nil, err
	}
	sheetWidth, sheetHeight := pngSize(data)
	response := map[string]any{"out": out, "width": sheetWidth, "height": sheetHeight, "bytes": len(data)}
	if len(req.Buffers) > 0 {
		written, err := writeBuffers(out, req.Buffers, lins)
		if err != nil {
			return nil, err
		}
		exprs := []string{req.Expr}
		if req.Expr == "" {
			exprs = eval.TopLevelReturnExprs(code)
		}
		bodies := make([]map[string]any, len(exprs))
		for i, x := range exprs {
			bodies[i] = map[string]any{"name": x, "index": i + 1}
		}
		response["buffers"], response["bodies"] = written, bodies
	}
	return response, nil
}

// renderBuffer is one of LitLinear's images as render writes it: its element type and how many it has a pixel.
type renderBuffer struct {
	format     string
	components int
	write      func(lin *eval.LitLinear, w io.Writer) error
}

// renderBuffers are the linear images render can write, each pixel's elements little-endian, rows from the top,
// x fastest. Where nothing is hit, every one is 0.
var renderBuffers = map[string]renderBuffer{
	// depth: the hit's distance along the camera's forward axis, in mm.
	"depth": {"float32", 1, func(l *eval.LitLinear, w io.Writer) error { return binary.Write(w, binary.LittleEndian, l.Depth) }},
	// body: the index, from 1, of the body hit (bodies), 0 for the background.
	"body": {"int32", 1, func(l *eval.LitLinear, w io.Writer) error { return binary.Write(w, binary.LittleEndian, l.Shape) }},
	// glass: 1 where the hit transmits and is shaded by its refracted ray.
	"glass": {"uint8", 1, func(l *eval.LitLinear, w io.Writer) error {
		b := make([]byte, len(l.Glass))
		for i, g := range l.Glass {
			if g {
				b[i] = 1
			}
		}
		_, err := w.Write(b)
		return err
	}},
	// rgb: the colour tone-mapped, in linear light, before the sRGB encoding the PNG has.
	"rgb": {"float32", 3, func(l *eval.LitLinear, w io.Writer) error { return binary.Write(w, binary.LittleEndian, l.RGB) }},
	// radiance: the light reaching the camera before tone mapping; 0 where glass.
	"radiance": {"float32", 3, func(l *eval.LitLinear, w io.Writer) error { return binary.Write(w, binary.LittleEndian, l.Radiance) }},
}

// checkBuffers refuses a buffer render cannot write, or one named twice.
func checkBuffers(names []string) error {
	seen := map[string]bool{}
	for _, name := range names {
		if _, ok := renderBuffers[name]; !ok {
			known := make([]string, 0, len(renderBuffers))
			for k := range renderBuffers {
				known = append(known, k)
			}
			sort.Strings(known)
			return malformedf("buffer %q: one of %s", name, strings.Join(known, ", "))
		}
		if seen[name] {
			return malformedf("buffer %q is named twice", name)
		}
		seen[name] = true
	}
	return nil
}

// writeBuffers writes each named buffer of each panel beside the PNG at out: out's name without .png, then the
// panel's number when there are several, the buffer's name and .raw ("cut.depth.raw", "cut.2.depth.raw").
func writeBuffers(out string, names []string, lins []*eval.LitLinear) ([]map[string]any, error) {
	stem := strings.TrimSuffix(out, filepath.Ext(out))
	written := make([]map[string]any, 0, len(names)*len(lins))
	for v, lin := range lins {
		for _, name := range names {
			b := renderBuffers[name]
			path := stem + "." + name + ".raw"
			if len(lins) > 1 {
				path = fmt.Sprintf("%s.%d.%s.raw", stem, v+1, name)
			}
			var buf bytes.Buffer
			if err := b.write(lin, &buf); err != nil {
				return nil, err
			}
			if err := os.WriteFile(path, buf.Bytes(), 0o644); err != nil {
				return nil, err
			}
			written = append(written, map[string]any{"view": v + 1, "name": name, "path": path, "format": b.format,
				"components": b.components, "size": [2]int{lin.Width, lin.Height}})
		}
	}
	return written, nil
}

// meshFile writes the document, with defs, as a .glb at req.Out, and answers with the box meshed and what each
// body's triangles say of it. The file is written only once the whole mesh is made.
func meshFile(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	if req.Out == "" {
		return nil, malformedf("mesh names out, the .glb to write")
	}
	if req.Expr != "" {
		return nil, malformedf("mesh takes no expr: it meshes the document's returns, each a body")
	}
	if req.Subdivision < 0 {
		return nil, malformedf("subdivision %d: zero for the default, or more", req.Subdivision)
	}
	switch req.Algorithm {
	case "", "certified-mdc", "simplex", "mdc-repair", "mdc", "marching-cubes":
	default:
		return nil, malformedf("algorithm %q: certified-mdc, simplex, mdc-repair, mdc or marching-cubes", req.Algorithm)
	}
	if req.SimplifyTolerance != nil {
		tol := *req.SimplifyTolerance
		if math.IsNaN(tol) || math.IsInf(tol, 0) || tol < 0 {
			return nil, malformedf("simplifyTolerance %g: expected finite value >= 0 (0 disables decimation)", tol)
		}
	}
	if req.RemeshIterations != nil && *req.RemeshIterations < 0 {
		return nil, malformedf("remeshIterations %d: expected >= 0 (0 disables Stage 3)", *req.RemeshIterations)
	}
	if req.CreaseAngleDeg != nil {
		deg := *req.CreaseAngleDeg
		if math.IsNaN(deg) || math.IsInf(deg, 0) || deg <= 0 || deg > 180 {
			return nil, malformedf("creaseAngleDeg %g: expected finite value in (0, 180] degrees", deg)
		}
	}
	if req.TargetEdgeLength != nil {
		l := *req.TargetEdgeLength
		if math.IsNaN(l) || math.IsInf(l, 0) || l < 0 {
			return nil, malformedf("targetEdgeLength %g: expected finite value >= 0 (0 selects auto)", l)
		}
	}
	opt := eval.MeshOptions{Subdivision: req.Subdivision, Algorithm: req.Algorithm,
		SimplifyTolerance: req.SimplifyTolerance, RemeshIterations: req.RemeshIterations,
		CreaseAngleDeg: req.CreaseAngleDeg, TargetEdgeLength: req.TargetEdgeLength,
		RemeshAdaptive: req.RemeshAdaptive, Time: req.Time,
		Coatings: req.Coatings, Relief: req.Relief}
	if req.Region != nil {
		box, err := checkRegion(*req.Region)
		if err != nil {
			return nil, err
		}
		opt.Region = &box
	}
	var buf bytes.Buffer
	r, err := e.Mesh(ctx, nil, code, req.Defs, &buf, opt)
	if err != nil {
		return nil, err
	}
	out, err := filepath.Abs(req.Out)
	if err != nil {
		return nil, err
	}
	if err := os.MkdirAll(filepath.Dir(out), 0o755); err != nil {
		return nil, err
	}
	if err := os.WriteFile(out, buf.Bytes(), 0o644); err != nil {
		return nil, err
	}
	bodies := make([]map[string]any, len(r.Bodies))
	for i, b := range r.Bodies {
		bodies[i] = map[string]any{"name": b.Name, "index": b.Index, "vertices": b.Vertices, "triangles": b.Triangles,
			"openEdges": b.OpenEdges, "nonManifoldEdges": b.NonManifoldEdges, "volumeMm3": f64(b.VolumeMm3)}
	}
	region := make([]any, len(r.Region))
	for k, v := range r.Region {
		region[k] = f64(v)
	}
	return map[string]any{"out": out, "bytes": buf.Len(), "region": region, "bodies": bodies}, nil
}

// shaderLibrary answers with the document's field, with defs, as a library in req.Target's language, its textures
// written under req.OutDir.
func shaderLibrary(ctx context.Context, e *eval.Evaluator, code string, req *request) (map[string]any, error) {
	if req.Target != eval.ShaderWGSL && req.Target != eval.ShaderGLSLES300 {
		return nil, malformedf("shader names a target: %q or %q, got %q", eval.ShaderWGSL, eval.ShaderGLSLES300, req.Target)
	}
	if req.Expr != "" {
		return nil, malformedf("shader takes no expr: it is the document's returns, each a body")
	}
	outDir := req.OutDir
	if outDir != "" {
		abs, err := filepath.Abs(outDir)
		if err != nil {
			return nil, err
		}
		outDir = abs
	}
	r, err := e.Shader(ctx, nil, code, req.Defs, eval.ShaderOptions{Target: req.Target, OutDir: outDir})
	if err != nil {
		return nil, err
	}
	numbers := func(values []float64) []any {
		out := make([]any, len(values))
		for k, v := range values {
			out[k] = f64(v)
		}
		return out
	}
	uniforms := make([]map[string]any, len(r.Uniforms))
	for i, u := range r.Uniforms {
		uniforms[i] = map[string]any{"name": u.Name, "type": u.Type, "offset": u.Offset, "value": numbers(u.Value)}
	}
	sliders := make([]map[string]any, len(r.Sliders))
	for i, s := range r.Sliders {
		sliders[i] = map[string]any{"name": s.Name, "uniform": s.Uniform, "type": s.Type, "offset": s.Offset,
			"value": f64(s.Value), "min": f64(s.Min), "max": f64(s.Max)}
	}
	textures := make([]map[string]any, len(r.Textures))
	for i, t := range r.Textures {
		tex := map[string]any{"uniform": t.Uniform, "kind": t.Kind, "format": t.Format, "filter": t.Filter,
			"size": t.Size, "path": t.Path}
		// WGSL binds by number, and a texture read through a sampler has the sampler's too; GLSL binds by name.
		if req.Target == eval.ShaderWGSL {
			tex["binding"] = t.Binding
			if t.SamplerUniform != "" {
				tex["samplerUniform"], tex["samplerBinding"] = t.SamplerUniform, t.SamplerBinding
			}
		}
		textures[i] = tex
	}
	bodies := make([]map[string]any, len(r.Bodies))
	for i, b := range r.Bodies {
		bodies[i] = map[string]any{"name": b.Name, "index": b.Index}
	}
	return map[string]any{
		"target": r.Target, "code": r.Code, "entry": map[string]any{"field": r.FieldFn, "march": r.MarchFn},
		"uniformBlock": r.UniformBlock, "blockBytes": r.BlockSize, "uniforms": uniforms, "sliders": sliders,
		"textures": textures, "bodies": bodies, "region": numbers(r.Region[:]),
	}, nil
}

// pngSize is a PNG's width and height, read from its header.
func pngSize(data []byte) (int, int) {
	if len(data) < 24 {
		return 0, 0
	}
	return int(binary.BigEndian.Uint32(data[16:20])), int(binary.BigEndian.Uint32(data[20:24]))
}

func describe(code string) (map[string]any, error) {
	sliders, err := eval.SliderRanges(code)
	if err != nil {
		// SliderRanges refuses a document that declares none (it serves certify over the sliders); here that is
		// an answer, and only a document that does not parse is an error.
		if _, parseErr := parser.ParsePackage([]string{code}); parseErr != nil {
			return nil, err
		}
		sliders = map[string][2]float64{}
	}
	names := make([]string, 0)
	for name := range eval.TopLevelNames(code) {
		names = append(names, name)
	}
	sort.Strings(names)
	returns := eval.TopLevelReturnExprs(code)
	if returns == nil {
		returns = []string{}
	}
	return map[string]any{"sliders": ranges(sliders), "names": names, "returns": returns}, nil
}

// f32 and f64 write a number, or null when it is not finite (encoding/json refuses NaN and infinities).
type (
	f32 float32
	f64 float64
)

func (v f32) MarshalJSON() ([]byte, error) { return number(float64(v), 32), nil }
func (v f64) MarshalJSON() ([]byte, error) { return number(float64(v), 64), nil }

func number(v float64, bits int) []byte {
	if math.IsNaN(v) || math.IsInf(v, 0) {
		return []byte("null")
	}
	return strconv.AppendFloat(nil, v, 'g', -1, bits)
}

func vec(xs []float64) []f64 {
	out := make([]f64, len(xs))
	for i, x := range xs {
		out[i] = f64(x)
	}
	return out
}

func ranges(m map[string][2]float64) map[string][2]f64 {
	out := make(map[string][2]f64, len(m))
	for name, r := range m {
		out[name] = [2]f64{f64(r[0]), f64(r[1])}
	}
	return out
}

func writeLine(w io.Writer, response map[string]any) {
	var buf bytes.Buffer
	encoder := json.NewEncoder(&buf)
	encoder.SetEscapeHTML(false)
	if err := encoder.Encode(response); err != nil {
		buf.Reset()
		_ = json.NewEncoder(&buf).Encode(failure(nil, fmt.Sprintf("writing the response: %v", err)))
	}
	_, _ = w.Write(buf.Bytes())
}
