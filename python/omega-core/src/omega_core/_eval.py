"""Questions asked of a GSL document's field, answered by ``gsl eval --stdio``: one program per :class:`Session`, kept
for as many questions as are asked, so a question asked again of an unchanged document is not assembled again.

    with omega_core.Session() as gsl:
        part = gsl.document("part.gsl")
        part.eval(["body", "body.dp"], points=[(0, 0, 5)])["body"].values[0]

Values are float32, as the evaluator computes them. A value that is not finite is None.

``condition`` on a field question (eval, extremum, certify, bounds, surface, volume, mesh) is the state of the surfaces
it reads: ``"as-built"`` (the default: the field as the document builds it), ``"nominal"`` (each surface moved out by
its materials' coatings), ``"as-made"`` (by their coatings and their relief, as render draws it) or ``"max-material"``
(coatings on, relief at its peaks). ``"min-material"`` is refused: shift the claim's band by the surface's
``material.reliefDepth`` instead.
"""

from __future__ import annotations

import array
import json
import math
import os
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from typing import Any, Dict, Iterable, Iterator, List, Mapping, Optional, Sequence, Tuple, Union

__all__ = ["Bounds", "Camera", "Certificate", "Description", "Document", "EvalError", "Extremum", "Field", "Fields",
           "Mesh", "MeshBody", "Picture", "RenderBuffer", "Session", "Shader", "ShaderSlider", "ShaderTexture",
           "ShaderUniform", "SurfaceSample", "Volume"]

Vec3 = Tuple[float, float, float]
Region = Sequence[float]


class EvalError(RuntimeError):
    """A question gsl eval could not answer, in its words (a GSL error reads as the compiler's)."""


def _vec(v: Optional[Sequence[Any]]) -> Optional[Tuple[Any, ...]]:
    return None if v is None else tuple(v)


def _ranges(m: Optional[Mapping[str, Sequence[float]]]) -> Optional[Dict[str, Tuple[float, float]]]:
    return None if m is None else {name: (r[0], r[1]) for name, r in m.items()}


@dataclass(frozen=True)
class Field:
    """One expression evaluated at each point. ``values[i]`` and ``gradients[i]`` are its value and spatial gradient
    ``(dx, dy, dz)`` at point ``i``: a float and a 3-tuple for a scalar, a tuple of them per component for a vector or
    matrix (``type`` is the GSL type, ``"num"`` for a scalar)."""

    expr: Optional[str]
    type: str
    values: Tuple[Any, ...]
    gradients: Tuple[Any, ...]

    @classmethod
    def _of(cls, group: Mapping[str, Any]) -> "Field":
        values = group["values"]  # [component][point] on the wire
        gradients = group["gradients"]
        points = len(values[0]) if values else 0
        if len(values) == 1:
            by_point = tuple(values[0])
            grads = tuple(tuple(g) for g in gradients[0])
        else:
            by_point = tuple(tuple(component[i] for component in values) for i in range(points))
            grads = tuple(tuple(tuple(component[i]) for component in gradients) for i in range(points))
        return cls(group.get("expr"), group["type"], by_point, grads)


class Fields(Sequence[Field]):
    """The fields an eval asked for, in order, also found by their expression (``fields["body"]``). A call that returns
    several values gives several fields for one expression: then they are found by their place only."""

    def __init__(self, fields: Sequence[Field]):
        self._fields = tuple(fields)

    def __getitem__(self, key: Union[int, str, slice]) -> Any:
        if isinstance(key, str):
            for f in self._fields:
                if f.expr == key:
                    return f
            if any(f.expr is None for f in self._fields):
                raise KeyError(f"{key!r}: an expression returned several values, so the fields are found by place")
            raise KeyError(key)
        return self._fields[key]

    def __len__(self) -> int:
        return len(self._fields)

    def __iter__(self) -> Iterator[Field]:
        return iter(self._fields)

    def __repr__(self) -> str:
        return f"Fields({list(self._fields)!r})"


@dataclass(frozen=True)
class Extremum:
    """A global minimum and/or maximum. ``min``/``max`` are true field values at ``min_at``/``max_at``. The
    ``conditional_bound`` (lower for a minimum, upper for a maximum) holds only if ``|grad expr|`` never exceeds
    ``assumed_lipschitz`` in the region: to claim a bound, certify it."""

    expr: str
    mode: str
    assumed_lipschitz: float
    tolerance: float
    evals: int
    min: Optional[float] = None
    min_at: Optional[Vec3] = None
    min_conditional_bound: Optional[float] = None
    min_converged: Optional[bool] = None
    max: Optional[float] = None
    max_at: Optional[Vec3] = None
    max_conditional_bound: Optional[float] = None
    max_converged: Optional[bool] = None


@dataclass(frozen=True)
class Certificate:
    """A sound proof, by interval arithmetic, of ``expr >= threshold`` over the region (and every value of the
    parameters in ``params``). ``verdict`` is ``"proven"``, ``"disproven"`` (``counter_box``, and the parameter values
    where it fails for every value, ``counter_params``) or ``"indeterminate"`` (``reason``; ``worst_box``)."""

    expr: str
    verdict: str
    threshold: float
    tolerance: float
    evals: int
    region_lower: Optional[float]
    region_upper: Optional[float]
    params: Optional[Dict[str, Tuple[float, float]]] = None
    reason: Optional[str] = None
    counter_box: Optional[Tuple[float, ...]] = None
    counter_upper: Optional[float] = None
    counter_params: Optional[Dict[str, Tuple[float, float]]] = None
    worst_box: Optional[Tuple[float, ...]] = None
    worst_lower: Optional[float] = None
    worst_params: Optional[Dict[str, Tuple[float, float]]] = None

    @property
    def proven(self) -> bool:
        return self.verdict == "proven"


@dataclass(frozen=True)
class Bounds:
    """A box around where ``expr`` is below zero. When ``proven``, interval arithmetic shows nothing of the part lies
    outside it, and ``cell_size`` is how far it can stand off the part on each axis; ``found`` is then false only where
    the region is proven empty. When not ``proven`` (``reason`` says why: the field's intervals are ``unbounded``, too
    ``loose`` to bring the box near the part, or too loose for the ``budget``), it is a fit on a grid of ``resolution`` cells a side that can miss a wall thinner
    than a cell and fall short of the surface by up to one (``cell_size``): do not read a size from it. ``min_value``
    at ``min_at`` is the grid's least sample, reported even when nothing was found. ``evals`` is how many evaluations
    it took."""

    expr: str
    found: bool
    bbox_min: Vec3
    bbox_max: Vec3
    cell_size: Vec3
    resolution: int
    min_value: Optional[float]
    min_at: Vec3
    proven: bool = False
    reason: Optional[str] = None
    evals: int = 0


@dataclass(frozen=True)
class SurfaceSample:
    """A seed point moved onto ``expr = 0``: the ``point`` reached, the surface ``normal`` there, the field's ``value``
    left at it (about 0 when ``converged``), and whether the walk converged within its iterations."""

    point: Vec3
    normal: Vec3
    value: Optional[float]
    converged: bool


@dataclass(frozen=True)
class Volume:
    """The volume where ``expr`` is below zero inside the region, bracketed, in cubic millimetres. The bracket always
    holds; ``converged`` says it is as narrow as the tolerance asked, and ``reason`` what ended the search where it is
    not (``time``, ``budget`` or ``depth``)."""

    expr: str
    lower_mm3: float
    upper_mm3: float
    evals: int
    converged: bool = True
    reason: Optional[str] = None


def _unit(v: Sequence[float]) -> Vec3:
    n = math.sqrt(sum(c * c for c in v))
    if n == 0:
        raise ValueError(f"a direction of zero length: {tuple(v)!r}")
    return (v[0] / n, v[1] / n, v[2] / n)


def _cross(a: Sequence[float], b: Sequence[float]) -> Vec3:
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


@dataclass(frozen=True)
class Camera:
    """A camera for :meth:`Document.render`, in world Z-up coordinates: at ``eye``, looking along ``forward``, with
    ``right`` and ``up`` the image's axes (unit vectors, at right angles). ``tan_fov`` is the tangent of the half-angle
    across and up the image; with ``ortho``, the rays are parallel and it is the image's half-width and half-height
    in mm. :meth:`look_at` makes one."""

    eye: Vec3
    right: Vec3
    up: Vec3
    forward: Vec3
    tan_fov: Tuple[float, float]
    ortho: bool = False

    @classmethod
    def look_at(cls, eye: Sequence[float], target: Sequence[float], *, up: Sequence[float] = (0, 0, 1),
                fov: float = 50.0, aspect: float = 640 / 480, half_height: Optional[float] = None) -> "Camera":
        """A camera at ``eye`` looking at ``target``, ``up`` toward the image's top, with a vertical field of view of
        ``fov`` degrees (the viewer's 50 unless given) and ``aspect`` the image's width over its height. With
        ``half_height`` (mm), it is orthographic instead, showing that much above and below the centre."""
        fwd = _unit([t - e for t, e in zip(target, eye)])
        right = _unit(_cross(fwd, up))
        top = _cross(right, fwd)
        if half_height is not None:
            return cls(tuple(float(c) for c in eye), right, top, fwd,  # type: ignore[arg-type]
                       (half_height * aspect, float(half_height)), True)
        t = math.tan(math.radians(fov) / 2)
        return cls(tuple(float(c) for c in eye), right, top, fwd, (t * aspect, t))  # type: ignore[arg-type]

    def _wire(self) -> Dict[str, Any]:
        return {"pos": list(self.eye), "right": list(self.right), "up": list(self.up), "fwd": list(self.forward),
                "tanFov": list(self.tan_fov), "ortho": self.ortho}


_TYPECODES = {"float32": "f", "int32": "i", "uint8": "B"}
_DTYPES = {"float32": "<f4", "int32": "<i4", "uint8": "u1"}


@dataclass(frozen=True)
class RenderBuffer:
    """One of a render's linear images, written at ``path`` beside its PNG for view ``view`` (from 1): ``name`` is
    ``"depth"`` (float32 mm along the camera's forward axis), ``"body"`` (int32, the index of the body hit, as
    :attr:`Picture.bodies` numbers them, 0 for none), ``"glass"`` (uint8, 1 where the hit transmits), ``"rgb"`` (3
    float32, the colour tone-mapped in linear light, the PNG being its sRGB encoding) or ``"radiance"`` (3 float32,
    before tone mapping, 0 where glass). Where nothing is hit, each is 0. ``components`` values of ``format`` a
    pixel, little-endian, ``size`` ``(width, height)``, rows from the top, x fastest: with numpy,
    ``numpy.fromfile(b.path, b.dtype).reshape(height, width, components)``."""

    view: int
    name: str
    path: str
    format: str
    components: int
    size: Tuple[int, int]

    @property
    def dtype(self) -> str:
        """The element type as numpy spells it (``"<f4"``, ``"<i4"`` or ``"u1"``)."""
        return _DTYPES[self.format]

    def read(self) -> "array.array[Any]":
        """The file's values, a flat array of ``width * height * components`` in its order, without numpy."""
        values = array.array(_TYPECODES[self.format])
        with open(self.path, "rb") as f:
            values.frombytes(f.read())
        if sys.byteorder != "little" and values.itemsize > 1:
            values.byteswap()
        return values


@dataclass(frozen=True)
class Picture:
    """A PNG written at ``path``: the whole sheet's ``width`` and ``height`` in pixels (views tiled two across), and
    the file's size in ``bytes``. With ``buffers`` asked for, ``buffers`` are the linear images written beside it and
    ``bodies`` maps each index the ``"body"`` buffer holds to its body's name."""

    path: str
    width: int
    height: int
    bytes: int = 0
    buffers: Tuple[RenderBuffer, ...] = ()
    bodies: Mapping[int, str] = field(default_factory=dict)


@dataclass(frozen=True)
class MeshBody:
    """One body of a mesh, a top-level return: its ``name`` and ``index`` (from 1), and what its triangles say of it.
    ``open_edges`` and ``non_manifold_edges`` are both 0 for a closed surface; ``volume_mm3`` is the volume the
    triangles enclose (negative if they face inward), the mesh's own and not the field's."""

    name: str
    index: int
    vertices: int
    triangles: int
    open_edges: int
    non_manifold_edges: int
    volume_mm3: Optional[float]


@dataclass(frozen=True)
class Mesh:
    """A ``.glb`` written at ``path``: the ``region`` it was meshed over, as ``(x0, y0, z0, x1, y1, z1)`` in mm, its
    ``bodies``, and the file's size in ``bytes``."""

    path: str
    region: Tuple[float, ...]
    bodies: Tuple[MeshBody, ...]
    bytes: int = 0


@dataclass(frozen=True)
class ShaderUniform:
    """A member of a shader's uniform block that is not a slider: ``time``, or a value the document fixes, such as
    the box a mesh's distance grid covers. ``value`` goes at ``offset`` bytes into the block, a float per
    component."""

    name: str
    type: str
    offset: int
    value: Tuple[float, ...]


@dataclass(frozen=True)
class ShaderSlider:
    """A slider and the member of the uniform block that carries it: write a float at ``offset`` to move it, without
    asking for the shader again. ``name`` is the document's; ``uniform`` is the block member's."""

    name: str
    uniform: str
    type: str
    offset: int
    value: float
    min: float
    max: float


@dataclass(frozen=True)
class ShaderTexture:
    """A texture the field reads, written at ``path`` as raw texels: ``size`` of ``format`` (``"rgba8unorm"`` or
    ``"r16float"``), x fastest. ``uniform`` is what to bind: the texture in WGSL, at ``binding`` (with its sampler,
    if any, at ``sampler_binding``), the sampler by name in GLSL. Read it ``filter`` (``"nearest"`` or
    ``"linear"``), clamped to the edge."""

    uniform: str
    kind: str
    format: str
    filter: str
    size: Tuple[int, int, int]
    path: str
    binding: Optional[int] = None
    sampler_uniform: Optional[str] = None
    sampler_binding: Optional[int] = None


@dataclass(frozen=True)
class Shader:
    """A document's field as a library a host's shader calls, in ``target``'s language. ``code`` declares the uniform
    block and the textures and defines ``field`` (``gsl_field(p)``: distance and body) and ``march`` (``gsl_march``:
    the first surface along a ray). It has no entry point: the host adds its own, binds a buffer of ``block_bytes``
    to ``uniform_block``, writes ``uniforms`` and ``sliders`` into it, and loads ``textures``. ``bodies`` are
    ``(name, index)`` for each return; ``region`` is the box to march."""

    target: str
    code: str
    field: str
    march: str
    uniform_block: str
    block_bytes: int
    uniforms: Tuple[ShaderUniform, ...]
    sliders: Tuple[ShaderSlider, ...]
    textures: Tuple[ShaderTexture, ...]
    bodies: Tuple[Tuple[str, int], ...]
    region: Tuple[float, ...]


@dataclass(frozen=True)
class Description:
    """What a document declares: its ``sliders``, each name's ``(min, max)``; its top-level ``names``; and the
    expressions it ``returns``, in order."""

    sliders: Dict[str, Tuple[float, float]]
    names: Tuple[str, ...]
    returns: Tuple[str, ...]


class Session:
    """One ``gsl eval --stdio`` program, asked questions until :meth:`close` (or the ``with`` block ends).
    ``source_paths`` are its ``-I`` roots for package resolution (default: each document's folder); ``program`` is
    the ``gsl`` to run (default: this package's)."""

    def __init__(self, source_paths: Iterable[Union[str, "os.PathLike[str]"]] = (),
                 program: Optional[Union[str, "os.PathLike[str]"]] = None):
        if program is None:
            from omega_core import executable

            program = executable()
        args = [os.fspath(program), "eval", "--stdio"]
        for path in source_paths:
            args += ["-I", os.fspath(path)]
        self._said = tempfile.TemporaryFile()  # stderr, read when the program stops; a pipe could fill and stall it
        self._process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self._said,
                                         text=True, encoding="utf-8", bufsize=1)
        self._next = 0

    def __enter__(self) -> "Session":
        return self

    def __exit__(self, *_exc: Any) -> None:
        self.close()

    def close(self) -> None:
        """Stop the program: its stdin is closed and it exits (killed if it has not within 10 s)."""
        if self._process.poll() is None:
            assert self._process.stdin is not None
            self._process.stdin.close()
            try:
                self._process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self._process.kill()
                self._process.wait()
        if self._process.stdout is not None:
            self._process.stdout.close()
        self._said.close()

    def document(self, path: Union[str, "os.PathLike[str]"]) -> "Document":
        """The document at ``path``, read again for each question, so an edit between questions is seen."""
        return Document(self, {"source": os.path.abspath(os.fspath(path))})

    def code(self, text: str) -> "Document":
        """A document given as its text."""
        return Document(self, {"code": text})

    def request(self, request: Mapping[str, Any]) -> Dict[str, Any]:
        """Send one request as is and return its response, raising :class:`EvalError` for one that failed."""
        self._next += 1
        ident = self._next
        line = json.dumps({**request, "id": ident}, allow_nan=False)
        stdin, stdout = self._process.stdin, self._process.stdout
        assert stdin is not None and stdout is not None
        try:
            stdin.write(line + "\n")
            stdin.flush()
            answer = stdout.readline()
        except (BrokenPipeError, OSError):
            answer = ""
        if not answer:
            raise EvalError(f"gsl eval stopped: {self._stderr() or 'it said nothing'}")
        response = json.loads(answer)
        if response.get("id") != ident:
            raise EvalError(f"gsl eval answered request {response.get('id')!r}, not {ident}")
        if not response.get("ok"):
            raise EvalError(response.get("error", "gsl eval failed"))
        return response

    def _stderr(self) -> str:
        try:
            self._process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            pass
        self._said.seek(0)
        return self._said.read().decode("utf-8", "replace").strip()


def _region(region: Region) -> List[float]:
    box = [float(v) for v in region]
    if len(box) != 6:
        raise ValueError(f"a region is [x0, y0, z0, x1, y1, z1], not {region!r}")
    return box


def _points(points: Iterable[Sequence[float]]) -> List[List[float]]:
    out = [[float(c) for c in point] for point in points]
    if any(len(point) != 3 for point in out):
        raise ValueError("each point is (x, y, z)")
    return out


class Document:
    """A GSL document in a :class:`Session`. ``defs`` on any question are GSL statements in the document's scope;
    one naming a declared name replaces it for that question (``defs="skin = 1.6;"``). ``expr`` defaults to the union
    of the document's returns. ``condition`` on a field question is the state of the surfaces it reads (see the
    module's help; default ``"as-built"``). Lengths are millimetres."""

    def __init__(self, session: Session, which: Mapping[str, str]):
        self._session = session
        self._which = dict(which)

    def _ask(self, op: str, **fields: Any) -> Dict[str, Any]:
        request = {"op": op, **self._which}
        request.update({k: v for k, v in fields.items() if v is not None and v != ""})
        return self._session.request(request)

    def describe(self) -> Description:
        """The document's sliders and their ranges, its top-level names and its returns."""
        r = self._ask("describe")
        return Description(_ranges(r["sliders"]) or {}, tuple(r["names"]), tuple(r["returns"]))

    def eval(self, exprs: Union[str, Sequence[str], None], points: Iterable[Sequence[float]], *,
             defs: str = "", condition: str = "") -> Fields:
        """Each expression's value and gradient at each point (``.dp``, ``.dtime`` and ``.d(var)`` are expressions
        too); ``exprs`` None is the document's returns. Send many points at once: each question costs a round trip."""
        exprs = None if exprs is None else [exprs] if isinstance(exprs, str) else list(exprs)
        r = self._ask("eval", exprs=exprs, points=_points(points), defs=defs, condition=condition)
        return Fields([Field._of(group) for group in r["groups"]])

    def extremum(self, expr: Optional[str] = None, *, region: Region, mode: str = "min", tolerance: float = 0.0,
                 lipschitz: float = 0.0, defs: str = "", condition: str = "") -> Extremum:
        """The global min and/or max (``mode``) over the region. ``lipschitz`` 0 assumes 1, right for a distance
        field and min/max of them, not for a sum of two, a TPMS lattice or a blend that overstates distance."""
        r = self._ask("extremum", expr=expr, region=_region(region), mode=mode, tolerance=tolerance or None,
                      lipschitz=lipschitz or None, defs=defs, condition=condition)
        return Extremum(r["expr"], r["mode"], r["assumes"]["lipschitz"], r["tolerance"], r["evals"],
                        r.get("min"), _vec(r.get("minAt")), r.get("minLower"), r.get("minConverged"),
                        r.get("max"), _vec(r.get("maxAt")), r.get("maxUpper"), r.get("maxConverged"))

    def certify(self, expr: Optional[str] = None, *, region: Region, threshold: float, tolerance: float = 0.0,
                params: Optional[Mapping[str, Sequence[float]]] = None, over_sliders: bool = False,
                over_tolerances: bool = False, defs: str = "", condition: str = "") -> Certificate:
        """Prove ``expr >= threshold`` over the region, and over each parameter's range in ``params``, every
        slider's declared range (``over_sliders``), or every ``x.tolerance`` the document declares
        (``over_tolerances``, alone: not with ``params`` or ``over_sliders``)."""
        r = self._ask("certify", expr=expr, region=_region(region), threshold=float(threshold),
                      tolerance=tolerance or None, defs=defs, overSliders=over_sliders or None,
                      overTolerances=over_tolerances or None, condition=condition,
                      params={k: [float(v[0]), float(v[1])] for k, v in params.items()} if params else None)
        return Certificate(r["expr"], r["verdict"], r["threshold"], r["tolerance"], r["evals"], r.get("regionLower"),
                           r.get("regionUpper"), _ranges(r.get("params")), r.get("reason"), _vec(r.get("counterBox")),
                           r.get("counterUpper"), _ranges(r.get("counterParams")), _vec(r.get("worstBox")),
                           r.get("worstLower"), _ranges(r.get("worstParams")))

    def bounds(self, expr: Optional[str] = None, *, region: Optional[Region] = None, resolution: int = 0,
               defs: str = "", condition: str = "") -> Bounds:
        """A box that holds where ``expr`` is below zero, within ``region`` (default: 1024 mm about the origin):
        proven where the field's intervals allow, else fitted on a grid of ``resolution`` cells a side (0: 32, at
        most 64). Read ``proven`` before reading a size from it: see :class:`Bounds`."""
        r = self._ask("bounds", expr=expr, region=_region(region) if region is not None else None,
                      resolution=resolution or None, defs=defs, condition=condition)
        return Bounds(r["expr"], r["found"], _vec(r["bboxMin"]), _vec(r["bboxMax"]), _vec(r["cellSize"]),
                      r["resolution"], r.get("minValue"), _vec(r["minAt"]),  # type: ignore[arg-type]
                      bool(r.get("proven", False)), r.get("reason"), r.get("evals", 0))

    def surface(self, points: Iterable[Sequence[float]], expr: Optional[str] = None, *, max_iters: int = 0,
                tolerance: float = 0.0, defs: str = "", condition: str = "") -> Tuple[SurfaceSample, ...]:
        """Each point moved onto ``expr = 0`` along the gradient, with the surface normal there."""
        r = self._ask("surface", expr=expr, points=_points(points), maxIters=max_iters or None,
                      tolerance=tolerance or None, defs=defs, condition=condition)
        return tuple(SurfaceSample(_vec(s["point"]), _vec(s["normal"]), s.get("value"), s["converged"])  # type: ignore[arg-type]
                     for s in r["samples"])

    def render(self, out: Union[str, "os.PathLike[str]"], expr: Optional[str] = None, *,
               views: Union[str, Sequence[str], None] = None, width: int = 640, height: int = 480,
               light: bool = False, extent: float = 0.0, time: float = 0.0, defs: str = "",
               camera: Optional[Camera] = None, device: str = "",
               colors: Optional[Sequence[Sequence[float]]] = None, materials: bool = True,
               environment: str = "", environment_turn: float = 0.0, glass_samples: int = 0,
               buffers: Union[str, Sequence[str]] = ()) -> Picture:
        """Draw ``expr`` -- or the document's returns, each in its own colour -- into the PNG ``out``, as ``gsl compile
        -t png`` draws it: from ``views`` (presets such as ``"iso"``, the default, ``"top"``, or ``"x,y,z"``
        directions; several tile two across), each ``width`` by ``height``, on the light ground if ``light``, over a scene of half-size
        ``extent`` mm (0 frames the geometry) at animation ``time``. ``defs`` set sliders for this picture alone, and
        ``expr`` can cut it open (``"max(body, p.y)"``).

        ``camera`` (:class:`Camera`) places one view instead of ``views``; it draws the box of half-size ``extent``
        about the origin, so it needs one. ``device`` is ``"trace"`` (the default, the sphere tracer) or ``"fidget"``
        (fidget's voxel render), as ``gsl compile --device``. ``colors`` are the bodies' ``(r, g, b)`` in 0..1 where
        the document authors no colour; with ``materials`` false, it draws without its materials. ``environment`` is a viewer
        lighting preset (``"Viewer"``, ``"Softbox"``, ``"Overcast"``, ``"Horizon"``) turned ``environment_turn``
        degrees; ``glass_samples`` is how many rays a rough glass interface takes (0: 4).

        ``buffers`` (``"depth"``, ``"body"``, ``"glass"``, ``"rgb"``, ``"radiance"``) also writes those linear images
        of each view beside the PNG, from the same render: see :class:`RenderBuffer`."""
        wanted = [buffers] if isinstance(buffers, str) else list(buffers)
        if camera is not None and views is not None:
            raise ValueError("render takes views or a camera, not both")
        if camera is not None:
            cameras = None
        else:
            cameras = "iso" if views is None else views if isinstance(views, str) else ",".join(views)
        r = self._ask("render", out=os.path.abspath(os.fspath(out)), expr=expr, views=cameras, width=int(width),
                      height=int(height), light=light or None, extent=extent or None, time=time or None, defs=defs,
                      camera=camera._wire() if camera is not None else None, device=device,
                      colors=[[float(c) for c in rgb] for rgb in colors] if colors else None,
                      noMaterials=(not materials) or None, environment=environment,
                      environmentTurn=environment_turn or None, glassSamples=int(glass_samples) or None,
                      buffers=wanted or None)
        written = tuple(RenderBuffer(b["view"], b["name"], b["path"], b["format"], b["components"], tuple(b["size"]))
                        for b in r.get("buffers", ()))
        bodies = {b["index"]: b["name"] for b in r.get("bodies", ())}
        return Picture(r["out"], r["width"], r["height"], r.get("bytes", 0), written, bodies)  # type: ignore[arg-type]

    def mesh(self, out: Union[str, "os.PathLike[str]"], *, region: Optional[Region] = None, subdivision: int = 0,
             algorithm: str = "", time: float = 0.0, coatings: bool = False, relief: bool = False, defs: str = "",
             condition: str = "") -> Mesh:
        """Mesh the document's returns, each a body, into the ``.glb`` ``out``, with a normal per vertex taken from
        the field's gradient. ``region`` defaults to the box the field fills, ``subdivision`` to 9 and ``algorithm``
        to ``"certified-mdc"`` (or ``"simplex"``, ``"mdc-repair"``, ``"mdc"``, ``"marching-cubes"``), as ``gsl compile`` has them. ``coatings`` and
        ``relief`` mesh each surface moved by its materials' coatings and relief, as ``gsl compile --coatings
        --relief`` (a ``condition`` other than as-built turns them on too); a region worked out for the part is
        then grown 3 mm, and the normals are the facets' average. Meshing is the slow question: ask it when a file
        is wanted."""
        r = self._ask("mesh", out=os.path.abspath(os.fspath(out)), region=_region(region) if region is not None else None,
                      subdivision=int(subdivision) or None, algorithm=algorithm, time=time or None,
                      coatings=coatings or None, relief=relief or None, defs=defs, condition=condition)
        bodies = tuple(MeshBody(b["name"], b["index"], b["vertices"], b["triangles"], b["openEdges"],
                                b["nonManifoldEdges"], b["volumeMm3"]) for b in r["bodies"])
        return Mesh(r["out"], tuple(r["region"]), bodies, r.get("bytes", 0))

    def shader(self, target: str, *, out_dir: Optional[Union[str, "os.PathLike[str]"]] = None,
               defs: str = "") -> Shader:
        """The document's field as a library for a host's own shader, in ``target``: ``"wgsl"`` for WebGPU or
        ``"glsl-es300"`` for WebGL2. Textures the field reads are written under ``out_dir``, which only a document
        that reads one needs. Asking is quick next to :meth:`mesh`: nothing is meshed."""
        r = self._ask("shader", target=target, outDir=os.path.abspath(os.fspath(out_dir)) if out_dir is not None else None,
                      defs=defs)
        uniforms = tuple(ShaderUniform(u["name"], u["type"], u["offset"], tuple(u["value"])) for u in r["uniforms"])
        sliders = tuple(ShaderSlider(s["name"], s["uniform"], s["type"], s["offset"], s["value"], s["min"], s["max"])
                        for s in r["sliders"])
        textures = tuple(ShaderTexture(t["uniform"], t["kind"], t["format"], t["filter"], tuple(t["size"]), t["path"],
                                       t.get("binding"), t.get("samplerUniform"), t.get("samplerBinding"))
                         for t in r["textures"])
        return Shader(r["target"], r["code"], r["entry"]["field"], r["entry"]["march"], r["uniformBlock"],
                      r["blockBytes"], uniforms, sliders, textures,
                      tuple((b["name"], b["index"]) for b in r["bodies"]), tuple(r["region"]))

    def volume(self, expr: Optional[str] = None, *, region: Region, relative_tolerance: float = 0.0,
               defs: str = "", time_limit: float = 0.0, condition: str = "") -> Volume:
        """The volume inside the region, bracketed (``relative_tolerance`` 0 takes the default 0.05, which is quick
        on a plain part; 0.01 takes seconds). The search stops after ``time_limit`` seconds (0 takes the default,
        10), with the bracket it has."""
        r = self._ask("volume", expr=expr, region=_region(region), relativeTolerance=relative_tolerance or None,
                      defs=defs, timeLimit=time_limit or None, condition=condition)
        return Volume(r["expr"], r["lowerMm3"], r["upperMm3"], r["evals"], bool(r.get("converged", True)),
                      r.get("reason"))
