"""The installed omega-core wheel: its programs are there, report the package's version, load only the system's
libraries, mesh a model right, draw it and answer questions of its field (gsl eval, omega_core.Session). Standard
library and pytest only, so it runs against a bare install."""

from __future__ import annotations

import json
import shutil
import struct
import subprocess
import sys
import urllib.parse
import urllib.request
import zlib
from collections import Counter
from pathlib import Path

import pytest

import omega_core

BOX = "@scene(40, 5)\nblk = box([0, 0, 0], [10, 20, 30]);\nreturn blk;\n"


def run(*args: str, cwd: Path | None = None) -> str:
    done = subprocess.run(list(args), capture_output=True, text=True, cwd=cwd, timeout=300)
    assert done.returncode == 0, done.stdout + done.stderr
    return done.stdout.strip()


@pytest.mark.parametrize("name", ["gsl", "compile", "fix"])
def test_each_program_is_there_and_reports_the_package_version(name: str) -> None:
    path = omega_core.executable(name)
    assert path.is_file()
    assert run(str(path), "--version") == f"{name} {omega_core.version()}"


def test_the_gsl_command_runs_the_bundled_program() -> None:
    assert run(sys.executable, "-m", "omega_core", "--version") == f"gsl {omega_core.version()}"


def test_the_licences_of_what_it_links_are_shipped() -> None:
    licences = Path(omega_core.__file__).parent / "licenses"
    third_party = (licences / "THIRD_PARTY_LICENSES.txt").read_text(encoding="utf-8")
    for component in ("Go standard library", "Rust standard library", "fidget-core", "openvdb", "tbb",
                      "imath", "blosc", "zlib"):
        assert component in third_party, component
    assert (licences / "LICENSE").is_file()


def test_another_name_is_refused() -> None:
    with pytest.raises(ValueError):
        omega_core.executable("serve")


# The DLLs a Windows program may import and every Windows has (tool/build-wheel.sh checks the same list).
WINDOWS_DLLS = {"kernel32.dll", "ntdll.dll", "msvcrt.dll", "ucrtbase.dll", "ws2_32.dll", "bcrypt.dll", "bcryptprimitives.dll", "userenv.dll",
                "advapi32.dll", "shell32.dll", "ole32.dll", "oleaut32.dll", "user32.dll", "gdi32.dll", "crypt32.dll",
                "secur32.dll", "iphlpapi.dll", "shlwapi.dll", "dbghelp.dll", "winmm.dll"}


def pe_imports(path: Path) -> list[str]:
    """The names of the DLLs a Windows program imports, read from its PE import table."""
    data = path.read_bytes()
    (header,) = struct.unpack_from("<I", data, 0x3C)
    assert data[header:header + 4] == b"PE\0\0", "a PE file"
    (sections,) = struct.unpack_from("<H", data, header + 6)
    (optional_size,) = struct.unpack_from("<H", data, header + 20)
    optional = header + 24
    (magic,) = struct.unpack_from("<H", data, optional)
    directories = optional + (112 if magic == 0x20B else 96)  # PE32+ or PE32
    (imports,) = struct.unpack_from("<I", data, directories + 8)  # data directory 1: the import table's RVA
    table = [struct.unpack_from("<8sIIII", data, optional + optional_size + 40 * i)[1:] for i in range(sections)]

    def offset(rva: int) -> int:
        for size, address, raw_size, raw in table:
            if address <= rva < address + max(size, raw_size):
                return rva - address + raw
        raise AssertionError(f"RVA {rva:#x} is in no section")

    names, at = [], offset(imports)
    while any(data[at:at + 20]):  # the table ends with an all-zero descriptor
        (name,) = struct.unpack_from("<I", data, at + 12)
        start = offset(name)
        names.append(data[start:data.index(b"\0", start)].decode("ascii"))
        at += 20
    return names


def test_compile_loads_only_the_system_libraries() -> None:
    compile_ = str(omega_core.executable("compile"))
    if sys.platform == "win32":
        foreign = [dll for dll in pe_imports(Path(compile_))
                   if dll.lower() not in WINDOWS_DLLS and not dll.lower().startswith("api-ms-win-")]
    elif sys.platform == "darwin":
        libraries = run("otool", "-L", compile_).splitlines()[1:]
        foreign = [line.strip() for line in libraries if not line.strip().startswith(("/usr/lib/", "/System/"))]
    elif shutil.which("ldd"):
        libraries = run("ldd", compile_).splitlines()
        foreign = [line.strip() for line in libraries if "not found" in line or "render" in line]
    else:
        pytest.skip("no otool or ldd here")
    assert not foreign, foreign


def read_stl(path: Path) -> list[tuple[tuple[float, float, float], ...]]:
    data = path.read_bytes()
    (count,) = struct.unpack_from("<I", data, 80)
    assert len(data) == 84 + 50 * count, "a binary STL"
    return [tuple(struct.unpack_from("<3f", data, 84 + 50 * i + 12 + 12 * k) for k in range(3)) for i in range(count)]


def test_a_sharp_box_meshes_watertight_to_its_volume(tmp_path: Path) -> None:
    (tmp_path / "box.gsl").write_text(BOX)
    run(str(omega_core.executable()), "compile", "-t", "stl", "--algo", "mdc", "--subdivision", "8", "--bbox", "auto",
        "--no-meta", "-o", "box.stl", "box.gsl", cwd=tmp_path)
    triangles = read_stl(tmp_path / "box.stl")
    assert triangles
    volume = sum(a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                 + a[2] * (b[0] * c[1] - b[1] * c[0]) for a, b, c in triangles) / 6
    assert volume == pytest.approx(6000, rel=1e-4)
    # Watertight: every edge is shared by exactly two triangles.
    key = lambda point: tuple(round(value, 4) for value in point)  # noqa: E731
    edges = Counter(tuple(sorted((key(p), key(q)))) for t in triangles for p, q in zip(t, t[1:] + t[:1]))
    assert set(edges.values()) == {2}


def test_marching_cubes_meshes_a_box_facing_outward(tmp_path: Path) -> None:
    # Every triangle faces out of the solid: the signed volume is the box's, positive, as dual contouring's is.
    (tmp_path / "box.gsl").write_text(BOX)
    run(str(omega_core.executable()), "compile", "-t", "stl", "--algo", "marching-cubes", "--subdivision", "7",
        "--bbox", "auto", "--no-meta", "-o", "box.stl", "box.gsl", cwd=tmp_path)
    triangles = read_stl(tmp_path / "box.stl")
    volume = sum(a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                 + a[2] * (b[0] * c[1] - b[1] * c[0]) for a, b, c in triangles) / 6
    assert volume == pytest.approx(6000, rel=0.02)


def read_png(path: Path) -> tuple[int, int, list[bytes]]:
    """An 8-bit RGB PNG's width, height and rows of pixels, its filters undone."""
    data = path.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "a PNG"
    at, idat = 8, b""
    while at < len(data):
        (length,) = struct.unpack_from(">I", data, at)
        kind, body = data[at + 4:at + 8], data[at + 8:at + 8 + length]
        if kind == b"IHDR":
            width, height, depth, colour = struct.unpack_from(">IIBB", body)
            assert (depth, colour) == (8, 2), "8-bit RGB"
        elif kind == b"IDAT":
            idat += body
        at += 12 + length
    raw, stride, rows, previous = zlib.decompress(idat), 3 * width, [], bytes(3 * width)
    for y in range(height):
        kind, line = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for x in range(stride):
            left = line[x - 3] if x >= 3 else 0
            up, corner = previous[x], previous[x - 3] if x >= 3 else 0
            if kind == 1:
                line[x] = (line[x] + left) & 255
            elif kind == 2:
                line[x] = (line[x] + up) & 255
            elif kind == 3:
                line[x] = (line[x] + (left + up) // 2) & 255
            elif kind == 4:
                p = left + up - corner
                guess = min((abs(p - left), 0, left), (abs(p - up), 1, up), (abs(p - corner), 2, corner))[2]
                line[x] = (line[x] + guess) & 255
        rows.append(previous := bytes(line))
    return width, height, rows


def test_a_model_is_drawn_from_each_view_tiled_two_across(tmp_path: Path) -> None:
    (tmp_path / "box.gsl").write_text(BOX)
    run(str(omega_core.executable()), "compile", "-t", "png", "--views", "iso,top", "--size", "160x120", "--light",
        "--no-meta", "-o", "box.png", "box.gsl", cwd=tmp_path)
    width, height, rows = read_png(tmp_path / "box.png")
    assert (width, height) == (2 * 160 + 4, 120)  # two views and omega's 4-pixel gap
    # The box is drawn, its faces shaded: an empty scene's iso view holds the ground and the axes, 4 colours.
    colours = {rows[y][3 * x:3 * x + 3] for y in range(height) for x in range(160)}
    assert len(colours) >= 20, len(colours)


# A sphere of radius r about the origin; r is a slider, the first name declared.
BALL = "@scene(40)\n@range(5, 15) r = 10.0;\nball = length(p) - r;\nreturn ball;\n"


@pytest.fixture
def ball(tmp_path: Path):
    (tmp_path / "ball.gsl").write_text(BALL)
    with omega_core.Session() as gsl:
        yield gsl.document(tmp_path / "ball.gsl")


def test_a_session_answers_values_gradients_and_derivatives(ball) -> None:
    fields = ball.eval(["ball", "ball.dp", "ball.d(r)"], points=[(20, 0, 0), (0, 0, 4)])
    assert fields["ball"].type == "num"
    assert fields["ball"].values == pytest.approx((10, -6))
    assert fields["ball"].gradients[1] == pytest.approx((0, 0, 1))
    assert fields["ball.dp"].values[0] == pytest.approx((1, 0, 0))  # a vec3 at each point
    assert fields["ball.d(r)"].values == pytest.approx((-1, -1))
    # defs naming a slider set it for that question only.
    assert ball.eval("ball", points=[(20, 0, 0)], defs="r = 12.0;")["ball"].values == pytest.approx((8,))
    assert ball.eval("ball", points=[(20, 0, 0)])[0].values == pytest.approx((10,))


def test_a_proof_over_the_sliders_names_where_it_fails(ball) -> None:
    outside = (12, -2, -2, 16, 2, 2)
    assert ball.certify(region=outside, threshold=0).proven
    over = ball.certify(region=outside, threshold=0, over_sliders=True)
    assert over.verdict == "disproven"
    assert over.params == {"r": (5, 15)}
    assert over.counter_params["r"][0] >= 12
    assert ball.certify(region=outside, threshold=0, params={"r": (5, 11)}).proven


def test_an_extremum_says_the_lipschitz_constant_its_bound_assumes(ball) -> None:
    found = ball.extremum(region=(-20, -20, -20, 20, 20, 20))
    assert found.assumed_lipschitz == 1
    assert found.min == pytest.approx(-10, abs=0.1)
    assert found.min_conditional_bound <= found.min
    assert found.max is None


def test_a_question_that_fails_raises_in_gsls_words_and_the_session_goes_on(ball) -> None:
    with pytest.raises(omega_core.EvalError, match="undefined identifier: nope"):
        ball.eval("nope", points=[(0, 0, 0)])
    assert ball.describe().sliders == {"r": (5, 15)}


def test_gsl_eval_answers_one_request_with_its_exit_code(tmp_path: Path) -> None:
    (tmp_path / "ball.gsl").write_text(BALL)
    gsl = str(omega_core.executable())
    request = '{"op": "eval", "source": "ball.gsl", "exprs": ["ball"], "points": [[20, 0, 0]]}'
    done = subprocess.run([gsl, "eval", "-"], input=request, capture_output=True, text=True, cwd=tmp_path, timeout=60)
    assert done.returncode == 0, done.stdout + done.stderr
    assert '"ok":true' in done.stdout
    done = subprocess.run([gsl, "eval", "-"], input='{"op": "spin"}', capture_output=True, text=True, cwd=tmp_path,
                          timeout=60)
    assert done.returncode == 2
    assert '"ok":false' in done.stdout


def test_a_session_draws_what_gsl_compile_draws_with_a_slider_set(ball, tmp_path: Path) -> None:
    picture = ball.render(tmp_path / "pics" / "ball.png", views="iso,top", width=160, height=120, light=True,
                          extent=20, defs="r = 6.0;")
    assert (picture.width, picture.height) == (2 * 160 + 4, 120)
    width, height, rows = read_png(Path(picture.path))
    assert (width, height) == (324, 120)
    assert len({rows[y][3 * x:3 * x + 3] for y in range(height) for x in range(160)}) >= 20
    whole = ball.render(tmp_path / "whole.png", views=["iso", "top"], width=160, height=120, light=True, extent=20)
    assert Path(whole.path).read_bytes() != Path(picture.path).read_bytes()  # at one extent, r = 6 draws smaller


def fetch(url: str, body: bytes | None = None) -> bytes:
    with urllib.request.urlopen(urllib.request.Request(url, data=body), timeout=120) as answer:
        assert answer.status == 200, url
        return answer.read()


@pytest.mark.parametrize("opened", ["a file", "the examples"])
def test_gsl_viewer_serves_the_installed_viewer_and_compiles_there(opened: str, tmp_path: Path) -> None:
    """``gsl viewer`` finds the viewer and the examples the wheel installs beside its programs, serves a file's
    folder or the examples, and compiles with the bundled program; --no-open keeps it from a browser."""
    (tmp_path / "part.gsl").write_text(BOX)
    args, start = ([str(tmp_path / "part.gsl")], "part.gsl") if opened == "a file" else ([], "mechanical/gears.gsl")
    viewer = subprocess.Popen([str(omega_core.executable()), "viewer", "--no-open", "-a", "127.0.0.1:0", *args],
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        line = viewer.stdout.readline()
        assert line.startswith("gsl viewer: http://"), line + viewer.stdout.read()
        page = line.split(": ", 1)[1].strip()
        base = page.split("?")[0]
        assert page == (base + "?file=part.gsl" if opened == "a file" else base)
        assert b"importmap" in fetch(page)
        assert len(fetch(base + "render/noise_tile.bin")) == 64 ** 3 * 4
        names = [e["name"] for e in json.loads(fetch(base + "api/examples"))["examples"]]
        assert (names == ["part.gsl"]) if opened == "a file" else (len(names) > 20 and start in names)
        source = json.loads(fetch(base + "api/example?name=" + urllib.parse.quote(start)))["source"]
        assert source.strip()
        compiled = json.loads(fetch(base + "api/compile", json.dumps({"source": source}).encode()))
        assert not compiled.get("errors") and compiled["wgsl"], compiled.get("errors")
    finally:
        viewer.terminate()
        viewer.wait(timeout=30)
