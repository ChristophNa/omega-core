package meshcheck

import (
	"fmt"
	"math"
	"sort"
)

// Report summarizes hard topology invariants and FEA triangle quality metrics
// for a single triangle mesh (float32 STL coordinates).
type Report struct {
	Tris             int
	Verts            int
	OpenEdges        int
	NonManifoldEdges int
	FlippedEdges     int
	CollapsedTris    int
	IsolatedFolds    int
	Crossings        int
	SignedVolume     float64
	MinEdge          float64
	MinAngleDeg      float64
	P01AngleDeg      float64
	MaxAspect        float64 // max_edge / min_altitude (2/sqrt(3) ≈ 1.155 for equilateral)
	P99Aspect        float64
	EdgeLenCV        float64 // stddev / mean of unique welded edge lengths
}

// TopologyOK reports whether every hard topology invariant passes:
// non-empty, 0 open/non-manifold/flipped edges, 0 collapsed triangles,
// 0 isolated folds, 0 exact crossings, and positive outward signed volume.
func (r Report) TopologyOK() bool {
	return r.Tris > 0 &&
		r.OpenEdges == 0 &&
		r.NonManifoldEdges == 0 &&
		r.FlippedEdges == 0 &&
		r.CollapsedTris == 0 &&
		r.IsolatedFolds == 0 &&
		r.Crossings == 0 &&
		r.SignedVolume > 0
}

// FieldSample is the SDF value and gradient evaluated at a world-space point.
type FieldSample struct {
	Value float64
	Dx    float64
	Dy    float64
	Dz    float64
}

// FieldEvalFunc evaluates f(p) and ∇f(p) for a batch of world-space points.
type FieldEvalFunc func(pts [][3]float64) ([]FieldSample, error)

// FieldFidelity summarizes surface accuracy and face-normal alignment against
// the analytical implicit field f(x), ∇f(x).
type FieldFidelity struct {
	VertSamples       int
	SurfErrP95        float64 // 95th percentile |f(v)| / |∇f(v)| in mm
	SurfErrMax        float64 // max |f(v)| / |∇f(v)| in mm
	CentroidSamples   int
	InvertedTris      int     // triangles with n_tri · ∇f(centroid) <= 0
	Tilted10          int     // all triangles with angle(n_tri, ∇f(centroid)) > 10°
	Tilted10Pct       float64 // percentage of valid centroid samples
	Tilted20          int     // all triangles with angle(n_tri, ∇f(centroid)) > 20°
	Tilted20Pct       float64 // percentage of valid centroid samples
	SmoothTilted10    int     // smooth-region (non-crease) triangles tilted > 10°
	SmoothTilted10Pct float64
	SmoothTilted20    int // smooth-region (non-crease) triangles tilted > 20°
	SmoothTilted20Pct float64
	SmoothTilted60    int // smooth-region triangles tilted > 60° (dents/bumps)
}

// PrimitiveKind identifies an analytical primitive geometry for exact
// plane/edge/corner/rim recovery auditing.
type PrimitiveKind int

const (
	PrimitiveNone PrimitiveKind = iota
	PrimitiveCube
	PrimitiveCylinder
	PrimitiveWedge
)

// PrimitiveSpec defines the exact analytical geometry of a primitive fixture.
// RotEuler is [rx, ry, rz] matching GSL's rotateZ(rotateY(rotateX(shape, rx), ry), rz).
type PrimitiveSpec struct {
	Kind       PrimitiveKind
	RotEuler   [3]float64
	HalfSize   float64 // PrimitiveCube: half side length
	Radius     float64 // PrimitiveCylinder: cylinder radius
	HalfHeight float64 // PrimitiveCylinder: half height along local Z
	AngleDeg   float64 // PrimitiveWedge: full wedge angle in degrees
	ApexX      float64 // PrimitiveWedge: local x of knife-edge apex
	BackX      float64 // PrimitiveWedge: local x of back face
	HalfZ      float64 // PrimitiveWedge: half extent along local Z
}

// PrimitiveFidelity summarizes exact analytical plane, edge, corner, and rim
// recovery metrics on a primitive fixture.
type PrimitiveFidelity struct {
	Valid        bool
	Kind         PrimitiveKind
	OffPlane10   int     // triangles tilted > 10° off every analytical surface normal
	OffPlane20   int     // triangles tilted > 20° off every analytical surface normal
	MaxCornerErr float64 // worst distance (mm) from any analytical corner to nearest mesh vertex
	RimMedErr    float64 // cylinder: median distance (mm) of sharp-rim crease vertices to exact circle
	RimMaxErr    float64 // cylinder: max distance (mm) of sharp-rim crease vertices to exact circle
	RimSamples   int     // cylinder: number of sampled sharp-rim crease vertices
	ApexMaxX     float64 // wedge: maximum local x reached by any mesh vertex
	ApexBlunting float64 // wedge: max(0, ApexX - ApexMaxX) knife-edge shortfall in mm
}

type vKey = [3]uint32

func normF32Key(v [3]float32) vKey {
	norm := func(x float32) uint32 {
		if x == 0 {
			return math.Float32bits(0)
		}
		return math.Float32bits(x)
	}
	return vKey{norm(v[0]), norm(v[1]), norm(v[2])}
}

func lessKey(a, b vKey) bool {
	if a[0] != b[0] {
		return a[0] < b[0]
	}
	if a[1] != b[1] {
		return a[1] < b[1]
	}
	return a[2] < b[2]
}

// Audit computes topology invariants, exact crossings, isolated folds, signed
// volume, and FEA element quality metrics for a triangle soup.
func Audit(tris [][3][3]float32) Report {
	type edgeKey struct{ a, b vKey }
	type edgeStat struct{ uses, net int }

	vertSeen := make(map[vKey]struct{}, len(tris)/2)
	edges := make(map[edgeKey]edgeStat, len(tris)*3/2)
	edgeLens := make([]float64, 0, len(tris)*3/2)
	minAngles := make([]float64, 0, len(tris))
	aspects := make([]float64, 0, len(tris))

	rep := Report{
		Tris:        len(tris),
		MinEdge:     math.Inf(1),
		MinAngleDeg: 180.0,
	}

	for _, tri := range tris {
		a, b, c := tri[0], tri[1], tri[2]
		ka, kb, kc := normF32Key(a), normF32Key(b), normF32Key(c)
		vertSeen[ka] = struct{}{}
		vertSeen[kb] = struct{}{}
		vertSeen[kc] = struct{}{}

		ab := [3]float32{b[0] - a[0], b[1] - a[1], b[2] - a[2]}
		ac := [3]float32{c[0] - a[0], c[1] - a[1], c[2] - a[2]}
		cx32 := ab[1]*ac[2] - ab[2]*ac[1]
		cy32 := ab[2]*ac[0] - ab[0]*ac[2]
		cz32 := ab[0]*ac[1] - ab[1]*ac[0]
		crossNorm2 := cx32*cx32 + cy32*cy32 + cz32*cz32
		if ka == kb || kb == kc || ka == kc || !(crossNorm2 > 0) || math.IsInf(float64(crossNorm2), 0) {
			rep.CollapsedTris++
		}

		var p [3][3]float64
		for v := range 3 {
			for k := range 3 {
				p[v][k] = float64(tri[v][k])
			}
		}
		rep.SignedVolume += (p[0][0]*(p[1][1]*p[2][2]-p[1][2]*p[2][1]) -
			p[0][1]*(p[1][0]*p[2][2]-p[1][2]*p[2][0]) +
			p[0][2]*(p[1][0]*p[2][1]-p[1][1]*p[2][0])) / 6.0

		// Edge lengths: edge e connects vertex e and (e+1)%3.
		var el [3]float64
		for e := range 3 {
			u, w := p[e], p[(e+1)%3]
			dx, dy, dz := u[0]-w[0], u[1]-w[1], u[2]-w[2]
			el[e] = math.Sqrt(dx*dx + dy*dy + dz*dz)
			if el[e] < rep.MinEdge {
				rep.MinEdge = el[e]
			}
		}

		keys := [3]vKey{ka, kb, kc}
		for e := range 3 {
			u, w := keys[e], keys[(e+1)%3]
			if u == w {
				continue
			}
			dir := 1
			if lessKey(w, u) {
				u, w = w, u
				dir = -1
			}
			k := edgeKey{u, w}
			st, exists := edges[k]
			if !exists {
				edgeLens = append(edgeLens, el[e])
			}
			st.uses++
			st.net += dir
			edges[k] = st
		}

		// Opposite side lengths l[v] is opposite vertex v.
		l := [3]float64{el[1], el[2], el[0]}
		ux, uy, uz := p[1][0]-p[0][0], p[1][1]-p[0][1], p[1][2]-p[0][2]
		vx, vy, vz := p[2][0]-p[0][0], p[2][1]-p[0][1], p[2][2]-p[0][2]
		cx, cy, cz := uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx
		area2 := math.Sqrt(cx*cx + cy*cy + cz*cz)
		maxL := math.Max(l[0], math.Max(l[1], l[2]))
		if area2 > 0 && !math.IsInf(area2, 0) && !math.IsNaN(area2) {
			alt := area2 / maxL
			aspect := maxL / alt
			aspects = append(aspects, aspect)
			if aspect > rep.MaxAspect {
				rep.MaxAspect = aspect
			}
			triMinAng := 180.0
			for v := range 3 {
				ea, eb, ec := l[(v+1)%3], l[(v+2)%3], l[v]
				if ea > 0 && eb > 0 {
					cosA := (ea*ea + eb*eb - ec*ec) / (2 * ea * eb)
					cosA = math.Max(-1, math.Min(1, cosA))
					ang := math.Acos(cosA) * 180 / math.Pi
					if ang < triMinAng {
						triMinAng = ang
					}
				}
			}
			minAngles = append(minAngles, triMinAng)
			if triMinAng < rep.MinAngleDeg {
				rep.MinAngleDeg = triMinAng
			}
		} else {
			minAngles = append(minAngles, 0.0)
			aspects = append(aspects, math.Inf(1))
			rep.MinAngleDeg = 0
			rep.MaxAspect = math.Inf(1)
		}
	}

	rep.Verts = len(vertSeen)
	for _, st := range edges {
		switch {
		case st.uses == 1:
			rep.OpenEdges++
		case st.uses != 2:
			rep.NonManifoldEdges++
		case st.net != 0:
			rep.FlippedEdges++
		}
	}

	if len(minAngles) > 0 {
		sort.Float64s(minAngles)
		rep.MinAngleDeg = minAngles[0]
		rep.P01AngleDeg = minAngles[(len(minAngles)-1)/100]
	} else {
		rep.MinEdge = 0
		rep.MinAngleDeg = 0
	}
	if len(aspects) > 0 {
		sort.Float64s(aspects)
		rep.MaxAspect = aspects[len(aspects)-1]
		rep.P99Aspect = aspects[int(float64(len(aspects)-1)*0.99)]
	}
	if len(edgeLens) > 0 {
		sum := 0.0
		for _, l := range edgeLens {
			sum += l
		}
		mean := sum / float64(len(edgeLens))
		if mean > 1e-12 {
			varSum := 0.0
			for _, l := range edgeLens {
				d := l - mean
				varSum += d * d
			}
			rep.EdgeLenCV = math.Sqrt(varSum/float64(len(edgeLens))) / mean
		}
	}

	rep.IsolatedFolds = len(IsolatedFolds(tris, DefaultFoldAngleDeg))
	rep.Crossings = len(Crossings(tris))
	return rep
}

// AuditField evaluates vertex surface error |f(v)| / |∇f(v)| and face-normal
// alignment against ∇f(centroid) for every triangle in tris using evalFn.
func AuditField(tris [][3][3]float32, evalFn FieldEvalFunc) (FieldFidelity, error) {
	var out FieldFidelity
	if len(tris) == 0 || evalFn == nil {
		return out, nil
	}

	vertMap := make(map[vKey]int, len(tris)/2)
	vPts := make([][3]float64, 0, len(tris)/2)
	triVIdx := make([][3]int, len(tris))
	cPts := make([][3]float64, len(tris))
	for i, tri := range tris {
		for k := range 3 {
			vk := normF32Key(tri[k])
			id, ok := vertMap[vk]
			if !ok {
				id = len(vPts)
				vertMap[vk] = id
				vPts = append(vPts, [3]float64{float64(tri[k][0]), float64(tri[k][1]), float64(tri[k][2])})
			}
			triVIdx[i][k] = id
		}
		cPts[i] = [3]float64{
			(float64(tri[0][0]) + float64(tri[1][0]) + float64(tri[2][0])) / 3.0,
			(float64(tri[0][1]) + float64(tri[1][1]) + float64(tri[2][1])) / 3.0,
			(float64(tri[0][2]) + float64(tri[1][2]) + float64(tri[2][2])) / 3.0,
		}
	}

	nV := len(vPts)
	allPts := make([][3]float64, nV+len(cPts))
	copy(allPts, vPts)
	copy(allPts[nV:], cPts)

	samples, err := evalFn(allPts)
	if err != nil {
		return out, err
	}
	if len(samples) != len(allPts) {
		return out, fmt.Errorf("AuditField: got %d samples, want %d", len(samples), len(allPts))
	}
	vSamples := samples[:nV]
	cSamples := samples[nV:]

	// 1. Vertex surface error |f(v)| / |∇f(v)| and vertex unit gradients.
	errs := make([]float64, 0, nV)
	vUnitGrads := make([][3]float64, nV)
	vGradValid := make([]bool, nV)
	for vi, s := range vSamples {
		gn := math.Sqrt(s.Dx*s.Dx + s.Dy*s.Dy + s.Dz*s.Dz)
		if gn > 1e-6 && !math.IsNaN(gn) && !math.IsInf(gn, 0) {
			vUnitGrads[vi] = [3]float64{s.Dx / gn, s.Dy / gn, s.Dz / gn}
			vGradValid[vi] = true
			if !math.IsNaN(s.Value) && !math.IsInf(s.Value, 0) {
				de := math.Abs(s.Value) / gn
				errs = append(errs, de)
				if de > out.SurfErrMax {
					out.SurfErrMax = de
				}
			}
		}
	}
	out.VertSamples = len(errs)
	if len(errs) > 0 {
		sort.Float64s(errs)
		out.SurfErrP95 = errs[int(float64(len(errs)-1)*0.95)]
	}

	// 2. Face-normal alignment vs ∇f(centroid).
	cos10 := math.Cos(10.0 * math.Pi / 180.0)
	cos20 := math.Cos(20.0 * math.Pi / 180.0)
	cos60 := 0.5
	cos40 := math.Cos(40.0 * math.Pi / 180.0)

	cUnitGrads := make([][3]float64, len(tris))
	cGradValid := make([]bool, len(tris))
	triDot := make([]float64, len(tris))
	var tilted10Idx []int

	for i, s := range cSamples {
		gn := math.Sqrt(s.Dx*s.Dx + s.Dy*s.Dy + s.Dz*s.Dz)
		if gn <= 1e-6 || math.IsNaN(gn) || math.IsInf(gn, 0) {
			continue
		}
		gu := [3]float64{s.Dx / gn, s.Dy / gn, s.Dz / gn}
		cUnitGrads[i] = gu
		cGradValid[i] = true
		out.CentroidSamples++

		tri := tris[i]
		ab := [3]float64{float64(tri[1][0] - tri[0][0]), float64(tri[1][1] - tri[0][1]), float64(tri[1][2] - tri[0][2])}
		ac := [3]float64{float64(tri[2][0] - tri[0][0]), float64(tri[2][1] - tri[0][1]), float64(tri[2][2] - tri[0][2])}
		nx := ab[1]*ac[2] - ab[2]*ac[1]
		ny := ab[2]*ac[0] - ab[0]*ac[2]
		nz := ab[0]*ac[1] - ab[1]*ac[0]
		nl := math.Sqrt(nx*nx + ny*ny + nz*nz)
		dotUnit := 0.0
		if nl > 0 && !math.IsNaN(nl) && !math.IsInf(nl, 0) {
			dotUnit = (nx*gu[0] + ny*gu[1] + nz*gu[2]) / nl
		}
		triDot[i] = dotUnit

		if dotUnit <= 0 {
			out.InvertedTris++
		}
		if dotUnit < cos10 {
			out.Tilted10++
			tilted10Idx = append(tilted10Idx, i)
		}
		if dotUnit < cos20 {
			out.Tilted20++
		}
	}

	if out.CentroidSamples > 0 {
		denom := float64(out.CentroidSamples)
		out.Tilted10Pct = 100.0 * float64(out.Tilted10) / denom
		out.Tilted20Pct = 100.0 * float64(out.Tilted20) / denom
	}

	// 3. Smooth-region filter: a tilted triangle lies in a smooth region (not on
	// a sharp crease) when its centroid gradient, all three vertex gradients,
	// and all 1-ring incident triangle centroid gradients agree within 40°.
	if len(tilted10Idx) > 0 {
		vertTris := make([][]int, nV)
		for ti, tv := range triVIdx {
			vertTris[tv[0]] = append(vertTris[tv[0]], ti)
			vertTris[tv[1]] = append(vertTris[tv[1]], ti)
			vertTris[tv[2]] = append(vertTris[tv[2]], ti)
		}
		for _, ti := range tilted10Idx {
			gc := cUnitGrads[ti]
			tv := triVIdx[ti]
			if !vGradValid[tv[0]] || !vGradValid[tv[1]] || !vGradValid[tv[2]] {
				continue
			}
			gs := [4][3]float64{gc, vUnitGrads[tv[0]], vUnitGrads[tv[1]], vUnitGrads[tv[2]]}
			smooth := true
			for a := 0; a < 4 && smooth; a++ {
				for b := a + 1; b < 4; b++ {
					if gs[a][0]*gs[b][0]+gs[a][1]*gs[b][1]+gs[a][2]*gs[b][2] < cos40 {
						smooth = false
						break
					}
				}
			}
			for k := 0; k < 3 && smooth; k++ {
				for _, nb := range vertTris[tv[k]] {
					if nb == ti || !cGradValid[nb] {
						continue
					}
					gnb := cUnitGrads[nb]
					if gc[0]*gnb[0]+gc[1]*gnb[1]+gc[2]*gnb[2] < cos40 {
						smooth = false
						break
					}
				}
			}
			if !smooth {
				continue
			}
			out.SmoothTilted10++
			if triDot[ti] < cos20 {
				out.SmoothTilted20++
			}
			if triDot[ti] > 0 && triDot[ti] < cos60 {
				out.SmoothTilted60++
			}
		}
		if out.CentroidSamples > 0 {
			denom := float64(out.CentroidSamples)
			out.SmoothTilted10Pct = 100.0 * float64(out.SmoothTilted10) / denom
			out.SmoothTilted20Pct = 100.0 * float64(out.SmoothTilted20) / denom
		}
	}

	return out, nil
}

// worldToLocal applies the inverse of GSL's rotateZ(rotateY(rotateX(shape, rx), ry), rz):
// p_local = Rx(-rx) * Ry(-ry) * Rz(-rz) * p.
func worldToLocal(p [3]float64, rot [3]float64) [3]float64 {
	x, y, z := p[0], p[1], p[2]
	if rot[2] != 0 {
		c, s := math.Cos(-rot[2]), math.Sin(-rot[2])
		x, y = c*x-s*y, s*x+c*y
	}
	if rot[1] != 0 {
		c, s := math.Cos(-rot[1]), math.Sin(-rot[1])
		x, z = c*x+s*z, -s*x+c*z
	}
	if rot[0] != 0 {
		c, s := math.Cos(-rot[0]), math.Sin(-rot[0])
		y, z = c*y-s*z, s*y+c*z
	}
	return [3]float64{x, y, z}
}

// AuditPrimitive evaluates exact analytical plane, corner, rim, and knife-edge
// recovery metrics on a primitive fixture mesh.
func AuditPrimitive(tris [][3][3]float32, spec PrimitiveSpec) PrimitiveFidelity {
	if spec.Kind == PrimitiveNone || len(tris) == 0 {
		return PrimitiveFidelity{}
	}
	out := PrimitiveFidelity{Valid: true, Kind: spec.Kind}

	// Weld vertices in local primitive frame.
	vertMap := make(map[vKey]int, len(tris)/2)
	vertsLocal := make([][3]float64, 0, len(tris)/2)
	triVIdx := make([][3]int, len(tris))
	triNormLocal := make([][3]float64, len(tris))
	triCentLocal := make([][3]float64, len(tris))
	triValidN := make([]bool, len(tris))

	for i, tri := range tris {
		var pL [3][3]float64
		for k := range 3 {
			vk := normF32Key(tri[k])
			id, ok := vertMap[vk]
			if !ok {
				id = len(vertsLocal)
				vertMap[vk] = id
				vertsLocal = append(vertsLocal, worldToLocal(
					[3]float64{float64(tri[k][0]), float64(tri[k][1]), float64(tri[k][2])},
					spec.RotEuler,
				))
			}
			triVIdx[i][k] = id
			pL[k] = vertsLocal[id]
		}
		triCentLocal[i] = [3]float64{
			(pL[0][0] + pL[1][0] + pL[2][0]) / 3.0,
			(pL[0][1] + pL[1][1] + pL[2][1]) / 3.0,
			(pL[0][2] + pL[1][2] + pL[2][2]) / 3.0,
		}
		ab := [3]float64{pL[1][0] - pL[0][0], pL[1][1] - pL[0][1], pL[1][2] - pL[0][2]}
		ac := [3]float64{pL[2][0] - pL[0][0], pL[2][1] - pL[0][1], pL[2][2] - pL[0][2]}
		nx := ab[1]*ac[2] - ab[2]*ac[1]
		ny := ab[2]*ac[0] - ab[0]*ac[2]
		nz := ab[0]*ac[1] - ab[1]*ac[0]
		nl := math.Sqrt(nx*nx + ny*ny + nz*nz)
		if nl > 0 && !math.IsNaN(nl) && !math.IsInf(nl, 0) {
			triNormLocal[i] = [3]float64{nx / nl, ny / nl, nz / nl}
			triValidN[i] = true
		}
	}

	cos10 := math.Cos(10.0 * math.Pi / 180.0)
	cos20 := math.Cos(20.0 * math.Pi / 180.0)

	countOffPlanes := func(normals [][3]float64) (int, int) {
		off10, off20 := 0, 0
		for i, valid := range triValidN {
			if !valid {
				continue
			}
			n := triNormLocal[i]
			best := -2.0
			for _, pn := range normals {
				if d := n[0]*pn[0] + n[1]*pn[1] + n[2]*pn[2]; d > best {
					best = d
				}
			}
			if best < cos10 {
				off10++
			}
			if best < cos20 {
				off20++
			}
		}
		return off10, off20
	}

	maxCornerDist := func(corners [][3]float64) float64 {
		worst := 0.0
		for _, c := range corners {
			best := math.Inf(1)
			for _, v := range vertsLocal {
				dx, dy, dz := v[0]-c[0], v[1]-c[1], v[2]-c[2]
				if d := math.Sqrt(dx*dx + dy*dy + dz*dz); d < best {
					best = d
				}
			}
			if best > worst {
				worst = best
			}
		}
		return worst
	}

	switch spec.Kind {
	case PrimitiveCube:
		planes := [][3]float64{
			{1, 0, 0}, {-1, 0, 0},
			{0, 1, 0}, {0, -1, 0},
			{0, 0, 1}, {0, 0, -1},
		}
		out.OffPlane10, out.OffPlane20 = countOffPlanes(planes)
		h := spec.HalfSize
		corners := make([][3]float64, 0, 8)
		for _, sx := range []float64{-h, h} {
			for _, sy := range []float64{-h, h} {
				for _, sz := range []float64{-h, h} {
					corners = append(corners, [3]float64{sx, sy, sz})
				}
			}
		}
		out.MaxCornerErr = maxCornerDist(corners)

	case PrimitiveCylinder:
		// Compare each triangle's normal against the analytical surface normals
		// (top cap +Z, bottom cap -Z, radial wall at centroid).
		for i, valid := range triValidN {
			if !valid {
				continue
			}
			n := triNormLocal[i]
			c := triCentLocal[i]
			best := math.Max(n[2], -n[2]) // dot with +Z and -Z caps
			if r := math.Hypot(c[0], c[1]); r > 1e-9 {
				dr := (n[0]*c[0] + n[1]*c[1]) / r
				if dr > best {
					best = dr
				}
			}
			if best < cos10 {
				out.OffPlane10++
			}
			if best < cos20 {
				out.OffPlane20++
			}
		}

		// Sharp circular rim deviation: collect vertices on crease edges (dihedral >= 45°).
		type eIdx struct{ a, b int }
		edgeNorms := make(map[eIdx][][3]float64, len(tris)*3/2)
		for i, valid := range triValidN {
			if !valid {
				continue
			}
			tv := triVIdx[i]
			for e := range 3 {
				u, w := tv[e], tv[(e+1)%3]
				if u > w {
					u, w = w, u
				}
				edgeNorms[eIdx{u, w}] = append(edgeNorms[eIdx{u, w}], triNormLocal[i])
			}
		}
		cos45 := math.Cos(45.0 * math.Pi / 180.0)
		rimVert := make(map[int]struct{})
		for ek, ns := range edgeNorms {
			if len(ns) != 2 {
				continue
			}
			if ns[0][0]*ns[1][0]+ns[0][1]*ns[1][1]+ns[0][2]*ns[1][2] <= cos45 {
				rimVert[ek.a] = struct{}{}
				rimVert[ek.b] = struct{}{}
			}
		}
		devs := make([]float64, 0, len(rimVert))
		for vi := range rimVert {
			v := vertsLocal[vi]
			dr := math.Hypot(v[0], v[1]) - spec.Radius
			dz := math.Abs(v[2]) - spec.HalfHeight
			d := math.Hypot(dr, dz)
			devs = append(devs, d)
			if d > out.RimMaxErr {
				out.RimMaxErr = d
			}
		}
		out.RimSamples = len(devs)
		if len(devs) > 0 {
			sort.Float64s(devs)
			out.RimMedErr = devs[len(devs)/2]
		}

	case PrimitiveWedge:
		half := 0.5 * spec.AngleDeg * math.Pi / 180.0
		s, c := math.Sin(half), math.Cos(half)
		planes := [][3]float64{
			{s, c, 0},
			{s, -c, 0},
			{-1, 0, 0},
			{0, 0, 1},
			{0, 0, -1},
		}
		out.OffPlane10, out.OffPlane20 = countOffPlanes(planes)

		backY := (spec.ApexX - spec.BackX) * math.Tan(half)
		corners := [][3]float64{
			{spec.ApexX, 0, -spec.HalfZ},
			{spec.ApexX, 0, spec.HalfZ},
			{spec.BackX, -backY, -spec.HalfZ},
			{spec.BackX, backY, -spec.HalfZ},
			{spec.BackX, -backY, spec.HalfZ},
			{spec.BackX, backY, spec.HalfZ},
		}
		out.MaxCornerErr = maxCornerDist(corners)

		maxX := math.Inf(-1)
		for _, v := range vertsLocal {
			if v[0] > maxX {
				maxX = v[0]
			}
		}
		out.ApexMaxX = maxX
		if spec.ApexX > maxX {
			out.ApexBlunting = spec.ApexX - maxX
		}
	}

	return out
}
