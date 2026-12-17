use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=OMEGA_CPP_DEPS_DIR");
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest
        .ancestors()
        .nth(3)
        .expect("workspace root above internal/rust/render");
    let vendor = match std::env::var_os("OMEGA_CPP_DEPS_DIR") {
        Some(dir) if !dir.is_empty() => {
            let p = PathBuf::from(dir);
            if !p.is_absolute() {
                panic!(
                    "OMEGA_CPP_DEPS_DIR must be an absolute path, got: {}",
                    p.display()
                );
            }
            p
        }
        _ => workspace_root.join("third_party/cpp"),
    };

    if !vendor.join("openvdb").join("CMakeLists.txt").exists() {
        panic!(
            "C++ dependencies not found in {}. Set OMEGA_CPP_DEPS_DIR or run:\n  \
             git submodule update --init --recursive\n  \
             from {}",
            vendor.display(),
            workspace_root.display()
        );
    }

    // The Windows wheel is built with MinGW-w64 (the GNU target): cgo links only GNU-ABI archives.
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");

    let zlib_install = build_zlib(&vendor, windows);
    let blosc_install = build_blosc(&vendor, &zlib_install, windows);
    let tbb_install = build_tbb(&vendor);
    let imath_install = build_imath(&vendor);
    let openvdb_install = build_openvdb(
        &vendor,
        &zlib_install,
        &blosc_install,
        &tbb_install,
        &imath_install,
        windows,
    );

    let mut glue = cxx_build::bridge("src/openvdb_ffi.rs");
    glue.file("src/cpp/openvdb_glue.cpp")
        .include("src/cpp")
        .include(openvdb_install.join("include"))
        .include(imath_install.join("include").join("Imath"))
        .include(imath_install.join("include"))
        .include(tbb_install.join("include"))
        .std("c++17");
    if windows {
        // What openvdb_static defines for its dependents; the glue includes OpenVDB's headers without that target.
        glue.define("OPENVDB_STATICLIB", None)
            .define("_USE_MATH_DEFINES", None)
            .flag("-Wa,-mbig-obj");
    }
    glue.compile("openvdb_glue");

    emit_static_link(&openvdb_install, &["openvdb"]);
    emit_static_link(&imath_install, &["Imath-3_2"]);
    // oneTBB's CMake names its Windows library tbb12 (tbb<binary version>), static or not.
    emit_static_link(&tbb_install, &[if windows { "tbb12" } else { "tbb" }]);
    emit_static_link(&blosc_install, &["blosc"]);
    emit_static_link(&zlib_install, &["z"]);
    let cpp = if cfg!(target_os = "macos") { "c++" } else { "stdc++" };
    println!("cargo:rustc-link-lib={cpp}");

    // The omega tape's protobuf types are generated in tape-core.

    println!("cargo:rerun-if-changed=src/openvdb_ffi.rs");
    println!("cargo:rerun-if-changed=src/cpp/openvdb_glue.cpp");
    println!("cargo:rerun-if-changed=src/cpp/openvdb_glue.h");
    println!("cargo:rerun-if-changed=build.rs");
}

fn build_zlib(vendor: &Path, windows: bool) -> PathBuf {
    let mut config = cmake::Config::new(vendor.join("zlib"));
    config
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("ZLIB_BUILD_EXAMPLES", "OFF")
        .define("CMAKE_POLICY_VERSION_MINIMUM", "3.5")
        .define("CMAKE_BUILD_TYPE", "Release");
    if windows {
        // The shared library is not wanted at all: its import library would win a -lz over the static one.
        config.define("ZLIB_BUILD_SHARED", "OFF");
    }
    let install = config.build();
    if windows {
        // zlib's CMake names the static library libzs.a on Windows (libz.a elsewhere): the name the other
        // libraries' find modules and the link below look for.
        let lib_dir = install.join("lib");
        std::fs::copy(lib_dir.join("libzs.a"), lib_dir.join("libz.a")).expect("zlib's static library libzs.a");
    }
    // zlib's CMakeLists builds both static and shared targets even with
    // BUILD_SHARED_LIBS=OFF (it sets up `zlib` and `zlibstatic` targets
    // unconditionally). Delete the dylibs so the macOS linker can't
    // accidentally prefer them over libz.a — without this librender.dylib
    // ends up with @rpath/libz.1.dylib in its load commands.
    let lib_dir = install.join("lib");
    if let Ok(entries) = std::fs::read_dir(&lib_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("libz") && (name_str.ends_with(".dylib") || name_str.ends_with(".so")) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    install
}

fn build_openvdb(
    vendor: &Path,
    zlib_install: &Path,
    blosc_install: &Path,
    tbb_install: &Path,
    imath_install: &Path,
    windows: bool,
) -> PathBuf {
    let prefix_path = format!(
        "{};{};{};{}",
        zlib_install.display(),
        blosc_install.display(),
        tbb_install.display(),
        imath_install.display()
    );
    let mut config = cmake::Config::new(vendor.join("openvdb"));
    config
        .define("OPENVDB_CORE_STATIC", "ON")
        .define("OPENVDB_CORE_SHARED", "OFF")
        .define("USE_BLOSC", "ON")
        .define("USE_ZLIB", "ON")
        .define("USE_EXPLICIT_INSTANTIATION", "OFF")
        .define("OPENVDB_USE_DELAYED_LOADING", "OFF")
        .define("OPENVDB_BUILD_BINARIES", "OFF")
        .define("OPENVDB_BUILD_DOCS", "OFF")
        .define("OPENVDB_BUILD_PYTHON_MODULE", "OFF")
        .define("OPENVDB_BUILD_NANOVDB", "OFF")
        .define("OPENVDB_BUILD_HOUDINI_PLUGIN", "OFF")
        .define("OPENVDB_BUILD_MAYA_PLUGIN", "OFF")
        .define("OPENVDB_BUILD_AX", "OFF")
        .define("OPENVDB_BUILD_VDB_PRINT", "OFF")
        .define("OPENVDB_BUILD_VDB_LOD", "OFF")
        .define("OPENVDB_BUILD_VDB_RENDER", "OFF")
        .define("OPENVDB_BUILD_VDB_VIEW", "OFF")
        .define("OPENVDB_BUILD_VDB_AX", "OFF")
        .define("OPENVDB_BUILD_UNITTESTS", "OFF")
        .define("OPENVDB_INSTALL_CMAKE_MODULES", "OFF")
        .define("OPENVDB_TOPLEVEL_DEPS_ONLY", "OFF")
        .define("CMAKE_PREFIX_PATH", &prefix_path)
        .define("CMAKE_POLICY_VERSION_MINIMUM", "3.5")
        .define("CMAKE_BUILD_TYPE", "Release");
    if windows {
        // OpenVDB's template-heavy objects have more sections than a COFF object holds without this.
        config.cxxflag("-Wa,-mbig-obj");
    }
    config.build()
}

fn build_imath(vendor: &Path) -> PathBuf {
    cmake::Config::new(vendor.join("imath"))
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("IMATH_INSTALL", "ON")
        .define("BUILD_TESTING", "OFF")
        .define("CMAKE_POLICY_VERSION_MINIMUM", "3.5")
        .define("CMAKE_BUILD_TYPE", "Release")
        .build()
}

fn build_tbb(vendor: &Path) -> PathBuf {
    cmake::Config::new(vendor.join("tbb"))
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("TBB_TEST", "OFF")
        .define("TBB_EXAMPLES", "OFF")
        .define("TBB_STRICT", "OFF")
        .define("CMAKE_POLICY_VERSION_MINIMUM", "3.5")
        .define("CMAKE_BUILD_TYPE", "Release")
        .build()
}

fn build_blosc(vendor: &Path, zlib_install: &Path, windows: bool) -> PathBuf {
    let mut config = cmake::Config::new(vendor.join("blosc"));
    config
        .define("BUILD_SHARED", "OFF")
        .define("BUILD_STATIC", "ON")
        .define("BUILD_TESTS", "OFF")
        .define("BUILD_FUZZERS", "OFF")
        .define("BUILD_BENCHMARKS", "OFF")
        .define("PREFER_EXTERNAL_ZLIB", "ON")
        .define("DEACTIVATE_ZSTD", "ON")
        .define("DEACTIVATE_LZ4", "ON")
        .define("DEACTIVATE_SNAPPY", "ON")
        .define("CMAKE_PREFIX_PATH", zlib_install)
        .define("CMAKE_POLICY_VERSION_MINIMUM", "3.5")
        .define("CMAKE_BUILD_TYPE", "Release");
    if windows {
        // blosc.c includes its own pthread emulation (win32/pthread.c) on every Windows build, MinGW's included, and
        // exports it as pthread_create, pthread_cond_*: the names libwinpthread, which libstdc++ pulls in, defines too.
        // blosc renames pthread_once the same way, "to avoid symbol conflicts".
        for name in [
            "pthread_create",
            "pthread_cond_init",
            "pthread_cond_destroy",
            "pthread_cond_wait",
            "pthread_cond_signal",
            "pthread_cond_broadcast",
        ] {
            config.cflag(format!("-D{name}=blosc_{name}"));
        }
    }
    config.build()
}

fn emit_static_link(install_prefix: &Path, libs: &[&str]) {
    let lib_dir = install_prefix.join("lib");
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    // RHEL-family CMake (the manylinux image) installs into lib64.
    let lib64_dir = install_prefix.join("lib64");
    if lib64_dir.exists() {
        println!("cargo:rustc-link-search=native={}", lib64_dir.display());
    }
    for lib in libs {
        println!("cargo:rustc-link-lib=static={lib}");
    }
}
