//go:build omega_static

package fidget

/*
// Release binaries (the omega-core wheel, tool/build-wheel.sh) link the rust
// wrapper as a static library, so a program that uses it is one file that
// loads only the system's libraries. tool/build-wheel.sh builds it with
//   cargo rustc -p render --release --crate-type staticlib --target-dir target/static
// which bundles OpenVDB, TBB, Imath, blosc and zlib into librender.a. What
// else it needs is the system's: rustc --print native-static-libs. The C++
// runtime is the system's (libc++ on macOS, libstdc++ on Linux, where the
// manylinux image's toolchain keeps compile within manylinux_2_28's symbol
// versions, which tool/build-wheel.sh checks); libgcc is linked in. On musl Linux (the musllinux images)
// tool/build-wheel.sh has -lstdc++ find libstdc++.a, so compile loads only musl's libc. On Windows the
// programs are built with MinGW-w64 and Rust's GNU target, and -static links libstdc++, libgcc and
// winpthreads in, so compile.exe imports only Windows' own DLLs (tool/build-wheel.sh checks that too); the
// rest are the import libraries of what rustc --print native-static-libs names.
#cgo LDFLAGS: ${SRCDIR}/../../target/static/release/librender.a
#cgo darwin LDFLAGS: -lc++ -liconv
#cgo linux LDFLAGS: -static-libgcc -lstdc++ -ldl -lpthread -lm
#cgo windows LDFLAGS: -static -lstdc++ -lpthread -lws2_32 -luserenv -lbcrypt -lntdll -ladvapi32 -ldbghelp -lsynchronization -lkernel32
*/
import "C"
