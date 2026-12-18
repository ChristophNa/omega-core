#!/usr/bin/env bash
set -euo pipefail

#
# usage: tool/build-wheel.sh [--programs-only]
#   build the omega-core wheel for this machine: gsl, compile and fix into target/static/bin, compile linked
#   with the render library as a static library (the omega_static tag), so it loads only the system's
#   libraries; check that it does; write the licences of everything they link
#   (tool/third_party_licenses.py); then package them (python/omega-core) into dist/.
#   --programs-only stops before packaging.
#
#   Windows: run from Git Bash with MinGW-w64 (gcc, g++, cmake, ninja, binutils) first on PATH, Rust's
#   x86_64-pc-windows-gnu as the default toolchain (cgo links only GNU-ABI archives), CMAKE_GENERATOR=Ninja,
#   and Python named python3. compile.exe links libstdc++, libgcc and winpthreads in; the check below is that
#   it imports only Windows' own DLLs.
#
#   musl Linux (the musllinux_1_2 images): Alpine has no libstdc++ unless it is installed, so compile links
#   libstdc++ in as well and loads only musl's libc, which the check below holds it to.
#
#   env: OMEGA_CORE_TAG    the wheel's platform tag (CI: manylinux_2_28_<arch>, musllinux_1_2_<arch>, win_amd64);
#                         default this machine's
#        OMEGA_CORE_GLIBC  the newest glibc symbol version compile may need (default 2.28), Linux only;
#                         libstdc++'s are capped as manylinux_2_28 caps them (GLIBCXX 3.4.25, CXXABI 1.3.11)
#
# The development build (tool/build.sh, target/release) is not touched: this builds in target/static.
#

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# pwd -W (Git Bash) is the Windows spelling of the path, D:/a/..., which the native tools below read; elsewhere pwd.
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && { pwd -W 2>/dev/null || pwd; })"
OUT="${ROOT_DIR}/target/static/bin"
EXE=""
PROGRAMS_ONLY=false
MUSL=false
[ "${1:-}" = "--programs-only" ] && PROGRAMS_ONLY=true

fail() { echo "build-wheel: $*" >&2; exit 1; }

CPP_DEPS_DIR="${OMEGA_CPP_DEPS_DIR:-${ROOT_DIR}/third_party/cpp}"
for sub in openvdb tbb imath blosc zlib manifold; do
  [ -f "${CPP_DEPS_DIR}/${sub}/CMakeLists.txt" ] ||
    fail "${CPP_DEPS_DIR}/${sub} is empty: set OMEGA_CPP_DEPS_DIR or run (cd ${ROOT_DIR} && git submodule update --init --recursive)"
done

case "$(uname -s)" in
  Darwin) export MACOSX_DEPLOYMENT_TARGET=11.0 ;;
  Linux)
    # musl's ldd names itself on --version (and exits 1); glibc's does not.
    if { ldd --version 2>&1 || true; } | grep -qi musl; then
      MUSL=true
      # A folder holding only libstdc++.a, searched before the system's, so -lstdc++ (internal/fidget and
      # backend/mesh/manifold link_static.go) finds the static library rather than libstdc++.so.
      static_cxx="${ROOT_DIR}/target/static/musl-libstdcxx"
      mkdir -p "${static_cxx}"
      ln -sf "$(g++ -print-file-name=libstdc++.a)" "${static_cxx}/libstdc++.a"
      [ -e "${static_cxx}/libstdc++.a" ] || fail "no libstdc++.a here: install the static C++ library"
      export CGO_LDFLAGS="${CGO_LDFLAGS:-} -L${static_cxx}"
    fi
    ;;
  MINGW*|MSYS*) EXE=".exe" ;;
  *) fail "no wheel build for $(uname -s) yet" ;;
esac

cd "${ROOT_DIR}"
echo "==> render as a static library (target/static)"
cargo rustc -p render --release --crate-type staticlib --target-dir "${ROOT_DIR}/target/static" \
  -- --print native-static-libs
echo "==> manifold glue as a static library (target/static)"
cargo rustc -p manifold_glue --release --crate-type staticlib --target-dir "${ROOT_DIR}/target/static" \
  -- --print native-static-libs

mkdir -p "${OUT}"
"${SCRIPT_DIR}/build-stdlib.sh"
echo "==> compile (omega_static), gsl and fix"
# netgo: Go's own name resolver, not the C library's, which on Linux would load libresolv; compile serves
# `gsl viewer` on a local address and never needs DNS.
go build -tags "omega_static netgo" -trimpath -ldflags "-s -w" -o "${OUT}/compile${EXE}" ./cmd/compile
CGO_ENABLED=0 go build -trimpath -ldflags "-s -w" -o "${OUT}/gsl${EXE}" ./cmd/gsl
# fix is what `gsl fix` runs; gsl finds it beside itself.
CGO_ENABLED=0 go build -trimpath -ldflags "-s -w" -o "${OUT}/fix${EXE}" ./cmd/fix

echo "==> what compile loads"
case "$(uname -s)" in
  Darwin)
    otool -L "${OUT}/compile"
    foreign="$(otool -L "${OUT}/compile" | tail -n +2 | grep -vE '^[[:space:]]+/(usr/lib|System/Library)/' || true)"
    [ -z "${foreign}" ] || fail "compile loads libraries a Mac does not have: ${foreign}"
    minos="$(otool -l "${OUT}/compile" | awk '/LC_BUILD_VERSION/{f=1} f&&/minos/{print $2; exit}')"
    echo "minimum macOS: ${minos}"
    [ "${minos%%.*}" -le 11 ] || fail "compile needs macOS ${minos}, the wheel says 11.0"
    ;;
  Linux)
    readelf -d "${OUT}/compile" | grep NEEDED
    if ${MUSL}; then
      foreign="$(readelf -d "${OUT}/compile" | awk '/NEEDED/{print $NF}' | tr -d '[]' |
        grep -vE '^(libc\.musl-[a-z0-9_]+\.so\.1|ld-musl-[a-z0-9_]+\.so\.1)$' || true)"
      [ -z "${foreign}" ] || fail "compile loads libraries besides musl's libc: ${foreign}"
    else
      foreign="$(readelf -d "${OUT}/compile" | awk '/NEEDED/{print $NF}' | tr -d '[]' |
        grep -vE '^(libc|libm|libdl|libpthread|librt|libstdc\+\+|ld-linux[-a-z0-9_]*)\.so' || true)"
      [ -z "${foreign}" ] || fail "compile loads libraries outside glibc and libstdc++: ${foreign}"
      # The newest version of each symbol family compile needs, against manylinux_2_28's.
      for family_limit in "GLIBC ${OMEGA_CORE_GLIBC:-2.28}" "GLIBCXX 3.4.25" "CXXABI 1.3.11"; do
        set -- ${family_limit}
        newest="$(objdump -T "${OUT}/compile" | grep -o "$1_[0-9][0-9.]*" | sed "s/^$1_//" | sort -V | tail -1)"
        echo "newest $1 symbol: ${newest:-none} (limit $2)"
        [ -z "${newest}" ] || [ "$(printf '%s\n%s\n' "${newest}" "$2" | sort -V | tail -1)" = "$2" ] ||
          fail "compile needs $1 ${newest}, newer than $2"
      done
    fi
    ;;
  MINGW*|MSYS*)
    objdump -p "${OUT}/compile.exe" | grep "DLL Name"
    foreign="$(objdump -p "${OUT}/compile.exe" | awk '/DLL Name:/{print $NF}' |
      grep -viE '^(kernel32|ntdll|msvcrt|ucrtbase|ws2_32|bcrypt|bcryptprimitives|userenv|advapi32|shell32|ole32|oleaut32|user32|gdi32|crypt32|secur32|iphlpapi|shlwapi|dbghelp|winmm|api-ms-win-[a-z0-9-]+)\.dll$' || true)"
    [ -z "${foreign}" ] || fail "compile.exe loads libraries a Windows machine does not have: ${foreign}"
    ;;
esac
"${OUT}/gsl${EXE}" --version
"${OUT}/compile${EXE}" --version
"${OUT}/fix${EXE}" --version

echo "==> the licences of everything they link"
python3 "${SCRIPT_DIR}/third_party_licenses.py" "${OUT}/THIRD_PARTY_LICENSES.txt"

${PROGRAMS_ONLY} && exit 0

echo "==> the wheel"
OMEGA_CORE_BIN="${OUT}" python3 -m build --wheel --outdir "${ROOT_DIR}/dist" "${ROOT_DIR}/python/omega-core"
ls -l "${ROOT_DIR}/dist"
