# `omega-core` Backlog

## 1. Overview

This specification serves as the self-contained master improvement backlog for `omega-core`
(`module gradientcontrol.com/omega/core`). It consolidates planned Geometric Shape Language
(GSL) evolution from [README.md](../README.md) and
[doc/gsl_lang_spec_future.md](../doc/gsl_lang_spec_future.md) alongside compiler, evaluator,
backend, native Rust/C++ FFI, interactive viewer, CLI toolchain, and code-hygiene improvements.

Items are organized by engineering scope into three tiers so future work can be scheduled
predictably:

- **Large Initiatives (`L1`–`L12`):** Multi-pass language, compiler, codegen, runtime, or CLI
  initiatives that warrant spinning off dedicated Conductor tracks (`spec.md` + `plan.md`) when
  scheduled.
- **Medium Improvements (`M1`–`M32`):** Bounded feature completions, phased syntax retirements,
  compiler hot-path optimizations, diagnostics enhancements, viewer capabilities, and developer
  tooling tasks that can either spin off focused tracks or execute as self-contained single-phase
  tracks.
- **Small Targeted Cleanups (`S1`–`S40`):** Localized refactors, invariant tightening, dead-code
  removals, public/internal API deduplication, and documentation/comment hygiene tasks suitable for
  direct execution or small cleanup batches.

Items can generally be scheduled independently across tiers, except `L10`
(the direct-to-AST parser in `parser/internal/parser2`),
which must be scheduled last after all other GSL language changes, syntax retirements,
and compiler/library backlog items have been completed.

## 2. Backlog Collection Log

Recurring sources audited to populate this backlog. Re-run incremental sweeps from the recorded
`Last Pulled` date and cursor to capture new items without duplicating earlier entries.

| Source                           | Scope / Query                                         | Last Pulled | Cursor / Notes                         |
| :------------------------------- | :---------------------------------------------------- | :---------- | :------------------------------------- |
| `omega-core` GitHub Issues       | Open issues                                           | 2026-12-08  | Through `#244`                         |
| `omega-core` GitHub PRs          | PR comments, reviews, and follow-up sections          | 2026-12-08  | Through PR `#243`                      |
| `omega-core` Code `TODO`/`FIXME` | Repo-wide `git grep` (excluding generated/testdata)   | 2026-12-08  | All 15 active `TODO`s tracked          |
| `omega` GitHub Issues            | Open `omega-core`/GSL-related issues                  | 2026-12-08  | Audited 17 open issues                 |
| `omega` GitHub PRs               | PR comments, reviews, and follow-ups (`>=2026-06-08`) | 2026-12-08  | 393 PRs (`2026-06-08` to `2026-12-08`) |
| `omega` Conductor Tracks         | `omega/conductor/tracks.md` open GSL tracks           | 2026-12-08  | All GSL tracks mirrored                |
| `omega-release` GitHub Issues    | Open `omega-core`/GSL-related issues                  | 2026-12-08  | 0 open issues                          |
| `omega-release` GitHub PRs       | PR comments, reviews, and follow-up sections          | 2026-12-08  | Through PR `#24`                       |
| `omega-release` Conductor Tracks | `omega-release/conductor/tracks.md` open tracks       | 2026-12-08  | Audited 2 tracks (no core items)       |

## 3. Core Engineering Principles

All compiler, parser, evaluator, and backend work scheduled from this backlog must uphold two
foundational engineering principles:

1. **Fast Happy Path, Rich Cold Error Path:**
   - Valid, error-free `.gsl` files must compile with minimal latency and heap churn: avoid
     reflection-driven `proto.Clone` calls, redundant whole-program AST copies, unconditional pass
     re-runs when an AST pass makes zero modifications, and eager diagnostic string formatting or
     symbol candidate searches on valid inputs.
   - Conversely, when an error or warning *does* occur (the cold path), spend extra cycles to emit
     high-signal, actionable diagnostics optimized for both human engineers and AI GSL authors —
     including inlined call-site provenance chains, edit-distance `"did you mean ...?"` symbol
     suggestions, 1-based parameter indices with declared parameter names and types, candidate
     overload/built-in signatures, and concrete fix hints.
2. **Boundary Validation & Clean Internal Invariants (`clean-go-test-guards`):**
   - Validate untrusted caller inputs defensively at public SDK entry points (`parser`,
     `assembler`, `eval`, `backend/wgsl`, `backend/mesh`, `backend/tape`, `backend/audio`).
   - Inside internal compiler and codegen packages (`internal/*`, `backend/*/internal/*`), rely
     directly on structural AST and scope invariants established by upstream passes
     (`parser.ParsePackage`, `collect.Program`, `scope.Init`, `link.References`, `types.Analyze`).
   - Eliminate test-induced defensive `nil` skips, unused internal parameters, and dead or
     test-only helpers from production `.go` files, keeping unit test fixtures invariant-compliant
     rather than weakening internal domain guarantees.

## 4. Phased Language Evolution Lifecycle

All breaking or surface-level GSL language changes in `omega-core` follow the four-stage rollout
defined in [README.md](../README.md):

1. **Add Capability:** Introduce the new syntax, AST representation, and semantic validation while
   preserving existing behavior.
2. **Automate Migration (`gsl fix`):** Add a deterministic source refactoring rule in `cmd/fix` to
   upgrade `.gsl` files automatically and migrate repository `examples/` and test fixtures.
3. **Emit Compiler Warnings:** Report actionable `program.Diagnostic` warnings pointing out legacy
   constructs and suggesting the modern replacement.
4. **Retire Legacy Syntax:** Remove legacy grammar/desugaring shims and emit targeted compile-time
   migration errors if removed syntax is encountered.

## 5. Large Initiatives

- [ ] **L1. First-Class AST Annotations & Unified UI Control Extraction**
  - **Current State:** `@material`, `@finish`, and `@surface` are stored as structured `PackageFile`
    annotations and `@range` populates `program.Range`, whereas `@point`, `@transform`, `@spline`,
    `@color`, and `@direction` desugar in `parser/internal/parser2/build_annotation.go` into
    synthetic `uiPoint`, `uiTransform`, `uiSpline`, `uiColor`, and `uiDirection` `FnCall` nodes.
    Inline `@range(min, max) <literal>` validates and discards its range without registering a
    slider, `Parameter.Range` is validated in `internal/assembler/propval` without surfacing to UI
    consumers, and `assembler/slider` (`Result.Sliders`) runs separately from `assembler/ui`
    (`Result.UIControls`).
  - **Goals:**
    - Represent all annotations natively as structured AST metadata in `program/program.proto`
      across declarations, functions, parameters, and inline expressions (resolving the `TODO` in
      `program/program.proto`: `"review how annotations are manifest in the program tree"`).
    - Register dynamic sliders for inline `@range` expressions and expose function-parameter
      `@range` metadata to callers.
    - Enforce literal-element constraints on `@point` (3 scalar literals) and `@transform` (4x4
      scalar literals) so interactive gizmos can rewrite source spans deterministically, and support
      optional `@spline` curve configuration parameters.
    - Unify `assembler/slider` and `assembler/ui` into a cohesive UI control extraction pipeline
      (resolving the `TODO` in `assembler/slider/slider.go`: `"Merge into UI controls"`).

- [ ] **L2. Unified Asset Import Syntax (`import <name> "<asset>";`) & Typed Asset Handles**
  - **Current State:** External `.stl`, `.step`/`.stp`, and `.warp` assets use slot-numbered
    statements (`importMesh <slot> "<path>";`, `importStep <slot> "<path>";`,
    `importWarp <slot> "<path>";`) or inline `importMesh`/`importStep`/`importWarp` expressions.
  - **Goals:**
    - Add unified `import <name> "<asset>";` declarations in `parser/internal/parser2`
      (`grammar.go`, `build_imports.go`) classified by standard file extensions (`.stl`, `.step`,
      `.stp`, `.warp`).
    - Bind `<name>` as a typed asset handle across `program`, `internal/scope`, `internal/types`,
      `internal/meshfold`, `internal/assembler/topofold`, `internal/assembler/warpfold`, and
      `assembler/meshplan`, assigning internal numeric slots automatically inside the compiler.
    - Add a `cmd/fix` migration rule, migrate `examples/hybrid_bracket.gsl` and
      `examples/viewer/panels/mesh-import.js`, emit compiler deprecation warnings on
      `importMesh`/`importStep`/`importWarp`, and retire numbered-slot and inline import forms.
    - Support first-class mesh instances (`inst = mesh(handle, xf)`) so repeated calls to functions
      returning `mesh()` instantiate distinct placements (`omega#482`), and deprecate/remove the
      legacy 4-argument `mesh(id, translation, scale, rotation)` overload in favor of `mesh(id, mat)`
      (`omega#405`).

- [ ] **L3. Compilation Cancellation API (`context.Context`)**
  - **Current State:** Entry points across `parser`, `assembler`, `eval`, and `backend/*` (`wgsl`,
    `mesh`, `tape`, `audio`) do not accept `context.Context`, preventing host applications from
    aborting superseded or timed-out compilations and high-resolution mesh builds.
  - **Goals:**
    - Introduce `context.Context` support (via `WithContext(ctx)` options or context-accepting entry
      points) across `assembler.Assemble`, `eval`, `backend/wgsl`, `backend/mesh` (including
      `internal/fidget` octree `progress_cb` cancellation and `backend/mesh/manifold`),
      `backend/tape`, and `backend/audio`.
    - Check `ctx.Err()` between compiler passes, inside bounded fixed-point inlining/unrolling/eval
      loops, and inside native meshing loops, and plumb HTTP request contexts through
      `cmd/serve/internal/compiler`.
    - Emit an initial progress stage event before `BuildCanvas` runs and expose consistent progress
      and ETA reporting alongside the existing OpenVDB interrupter callback in
      `internal/rust/render/src/vdb_oracle.rs`.

- [ ] **L4. WGSL SDF Codegen & Raymarching Performance Optimizations**
  - **Current State:** `backend/wgsl/internal/codegen` emits flat per-part AABB guard chains
    (`vanish.go`) that mutate `var<private> gsl_partNear` and compute `gsl_vanish` screen-space
    projections on every `sdShape(p)` sphere-trace step, evaluates procedural displacement
    `gsl_heights` (`displace.go`) unconditionally in empty space, expands general 3x3 adjugate
    inverses (`stdlib/matrix/matrix.gsl`) for rigid rotations, evaluates helical trigonometry
    (`stdlib/mechanical/thread/thread.gsl`) outside thread radial bounds, and threads unused global
    texture/slot parameters into every synthesized WGSL helper (`function.go`).
  - **Goals:**
    - Group spatially proximate parts and repeated clusters into a 2-level hierarchical AABB BVH in
      `backend/wgsl/internal/codegen/vanish.go`.
    - Make `sdShape` pure and side-effect-free by moving nearest-part detail lookup out of sphere
      tracing into a post-hit shading helper (`gsl_hitPart(p)`), and hoist `gsl_vanish` visibility
      computation out of the inner raymarch loop.
    - Gate `gsl_heights` surface displacement behind `abs(baseDist) <= maxDisplacementBound`.
    - Specialize `matrix.inverse` to matrix transpose on orthogonal rotation transforms, guard
      helical thread groove math in `stdlib/mechanical/thread/thread.gsl` by radial distance, and
      prune unused global texture/uniform parameters from emitted WGSL helpers.

- [ ] **L5. Single-Pass Vectorized Spatial Derivatives (`.dp`) & Jacobian Chain Rule**
  - **Current State:** `internal/assembler/property/derivative.go` evaluates `.dp` via three
    separate scalar forward-mode automatic-differentiation passes (`k = 0..2`), tripling AST
    traversal, duplicating shared primal subexpressions, and scalarizing companion function
    tangents. The mesh fields `bvhSdf` and `vdbSdf` differentiate to their gradient builtins
    (`bvhSdfGradient`, `vdbSdfGradient`) at the point they are read, with the chain rule through a
    `REMAP`; `mesh` (a rasterized part, not a field) still fails with
    `"cannot differentiate builtin"`.
  - **Goals:**
    - Replace 3-pass scalar AD with single-pass vectorized forward-mode AD seeding `p` with the 3x3
      identity matrix (`matrix.identity3()`).
    - Carry `vec3` gradients for scalar primals and column-major 3x3 Jacobians for `vec3`
      expressions, propagating derivatives across `REMAP` and vector-valued functions via
      `vector.multiply(matrix.transpose3(J), grad)`.
    - Carry the mesh fields' gradient rule (`ArgsCall` in `derivative.go`) into the vectorized
      pass: the gradient builtin contracted with the Jacobian of the read point. A mesh field is
      not a discrete leaf: a zero tangent would drop a placed mesh's design velocity.

- [ ] **L6. Unified Looped AST Lowering (`map`, Two-Argument `reduce`, `reduceCSG`, & Fusion)**
  - **Current State:** `internal/lower/map_reduce.go` eagerly unrolls all `map(fn, coll)` and
    2-argument `reduce(fn, coll)` calls into `Operation_COLLECT` trees, `internal/lower/lower.go`
    maintains a bespoke `reduceCSG` path alongside an unread `Options.LoopFolds` field, and
    `internal/assembler/unroll/unroll.go` expands all `> 4`-wide list/matrix ops inside non-inlined
    functions.
  - **Goals:**
    - Preserve loop nodes (`N >= LoopFoldThreshold`) for pure homogeneous `map` (`build.MapLooper`
      emitting WGSL `for` loops) and 2-argument `reduce(fn, coll)` (`acc = coll[0]`, loop `1..N-1`).
    - Unify `reduceCSG` (`meshUnion`, `meshIntersect`) onto `Operation_REDUCE` loop lowering.
    - Fuse `reduce(combine, map(transform, coll) [, init])` patterns to avoid intermediate array
      allocations in emitted WGSL, preserve indexed loops for `> 4`-wide operations inside
      non-inlined user functions, and wire or remove `lower.Options.LoopFolds`.

- [ ] **L7. Shared Backend Builder (`internal/build`) Simplification & Scope Unification**
  - **Current State:** `internal/build/build.go` unconditionally re-runs `types.Analyze(prog)` and
    `eval.Fold(prog, pc)` on programs already processed by `assembler.Assemble`, and maintains a
    parallel `*build.Scope` hierarchy (`scope.go`, `scope_fn.go`, `scope_import.go`, `scope_var.go`)
    coupled to `internal/scope` through untyped `AgentScope` downcasts in `backend/wgsl` and
    `backend/audio`.
  - **Goals:**
    - Unify backend symbol and lexical scope resolution onto `internal/scope.ProgScope`, removing
      duplicate `*build.Scope` trees and `AgentScope` type assertions.
    - Preserve `Operand.Type` invariants across all assembler passes so `internal/build` skips
      redundant type analysis and constant folding on assembled programs, simplify `internal/build`
      and backends into a single forward pass, streamline the `build.Delegate` visitor interface,
      and clarify const-value vs. list vs. matrix type metadata on op-node `ConstValues`.

- [ ] **L8. Native Rust Fidget/Manifold FFI Error Handling, Panic Safety & Memory Budgets**
  - **Current State:** `internal/fidget/internal/rust/src/` (`lib.rs`, `cellular_oracle.rs`,
    `spinodoid_oracle.rs`) contains unchecked `&trees[*tree_index]` indexing and `.unwrap()` calls,
    high-subdivision octree meshing lacks a cell/allocation cap to prevent process-aborting OOMs,
    and `backend/mesh/manifold` returns bare `NULL` pointers without structured C++ failure reasons.
  - **Goals:**
    - Replace unchecked slice indexing and `.unwrap()` calls across
      `internal/fidget/internal/rust/src/` with bounds-checked `Result` error propagation (including
      both `&trees[*tree_index]` `TODO`s in `internal/fidget/internal/rust/src/lib.rs` inside
      `canvas_render` and `canvas_mesh_stl_inner`).
    - Enforce configurable octree node/memory budgets inside Fidget meshing so runaway subdivisions
      return recoverable Go errors before triggering native OOM `abort()`.
    - Ensure all C++/Rust `mglue_*` FFI entry points in `backend/mesh/manifold` catch exceptions
      and report structured failure diagnostics (non-manifold merge failure, self-intersection, or
      allocation failure).

- [ ] **L9. Canonical GSL Source Formatter (`cmd/fmt` / `gsl fmt`)**
  - **Current State:** `program/pretty_print.go` is an AST debug printer that drops comments and
    prints lowered internal constructs; the `gsl` CLI (`cmd/gsl`) has no source formatter.
  - **Goals:**
    - Build a comment-preserving CST/token GSL formatter and expose `cmd/fmt`
      (`gsl fmt [-l] [-w] [-d] [path ...]`) wired into `cmd/gsl/main.go` and `tool/build-cli.sh`,
      preserving `//` and `///` doc comments, blank-line grouping, `@` annotations, and multi-line
      collection formatting.

- [ ] **L10. Direct-to-AST Parser (`parser/internal/parser2`)**
  - **Scheduling Prerequisite:** While replacing the Participle parser is a worthwhile
    compilation-latency and allocation improvement, `L10` must be scheduled last —
    after all other GSL language changes, syntax retirements, and compiler/library backlog items
    have been completed — so that grammar rules, `@` annotations (`L1`, `M1`),
    asset imports (`L2`), postfix modifiers (`S1`), numeric and color literals (`S15`),
    legacy syntax removals (`M2`–`M4`, `S2`–`S4`, `S13`), parser diagnostics (`M5`, `S20`),
    and `program` AST invariants stabilize in `parser/internal/parser2`
    before replacing the declarative Participle grammar.
    (The hand-written byte scanner is split out into `M32` and can be scheduled independently.)
  - **Current State:** `parser/internal/parser2/parser.go` builds grammar trees via
    reflection-heavy `participle.MustBuild[PackageFile]` with `participle.UseLookahead(3)` plus
    backtracking union dispatch (`participle.Union[Declaration]` and `participle.Union[Value]`).
    Every expression atom — even a bare numeric literal or variable reference — allocates an
    8-to-9-node grammar pointer chain (`Expression` -> `LogicOr` -> `LogicAnd` -> `Equality` ->
    `Comparison` -> `Terms` -> `Term` -> `Factor` -> `Number`) in
    `parser/internal/parser2/grammar.go` along with heap `*program.Location` structs
    (`posToLocation`) before `build_expr.go` lowers it to `*program.Operand` and discards the
    intermediate grammar tree.
  - **Goals:**
    - Build on the shared zero-allocation hand-written byte scanner from `M32`.
    - Replace Participle reflection grammar parsing (`parser.go`, `grammar.go`, `build_expr.go`)
      with a hand-written recursive-descent declaration parser and Pratt expression parser that
      constructs `*program.PackageFile` and `*program.Operand` nodes directly without intermediate
      CST heap chains, batching `*program.Location` allocations in contiguous slices.
    - Keep the valid-input happy path free of speculative error construction while preserving and
      expanding rich cold-path syntax diagnostics in `ParseError`
      (`parser/internal/parser2/parser.go`, including innermost parse-failure positioning,
      unclosed-delimiter and EOF span anchoring, nested-ternary parentheses hints, missing-`;`
      recovery, and legacy operator hints).

- [ ] **L11. First-Class Function Collections, Package-Scope Closure Captures & Chained Calls**
  - **Current State:** Functions cannot be freely stored in lists and iterated via `map`
    (`omega#368`), returned closures' captures do not survive being bound at package scope (blocking
    factories such as bevel-gear pairs in `omega#553`), and the grammar does not support direct
    chained calls such as `ramp(110)(2)` (`omega#524`).
  - **Goals:**
    - Support homogeneous lists of functions and iterating over them with `map` / `reduce`.
    - Preserve closure captures when a function-returning factory is bound at package scope.
    - Evaluate grammar support for chained call expressions (`fn(a)(b)`) or document the intentional
      restriction.

- [ ] **L12. Off-the-Shelf Standard Parts & Non-Resizable Part Constraints**
  - **Current State:** Standard catalog parts (such as a 1/4-20 UNC screw, `omega#183`) are modeled
    as ordinary SDFs with no metadata preventing accidental non-uniform scaling or geometric
    remapping that invalidates the real-world off-the-shelf part.
  - **Goals:**
    - Define how off-the-shelf catalog parts declare fixed dimensions and rigid-transform-only
      constraints, and flag invalid resizing or non-rigid remapping at compile or verification time.
    - *Open Question:* Should off-the-shelf constraints be expressed via a `@standardPart` /
      `@rigid` annotation, a surface/part property, or `eval` verification claims?

## 6. Medium Improvements

- [ ] **M1. Discrete Option Annotations (`@values`)**
  - Add AST metadata in `program/program.proto` and parser construction in
    `parser/internal/parser2/build_annotation.go` + `parser/internal/annotation/validate.go` for
    `@values(v1, v2, ..., vn)` on scalar assignments, function parameters, and inline scalar
    literals; validate `>= 2` distinct compile-time scalar constants, initial-value membership, and
    mutual exclusion with `@range` in `internal/assembler/propval`; surface discrete controls in UI
    extraction, WGSL uniform lifting, and `examples/viewer/panels/slider-panel.js`; and update
    `program/preamble`, `doc/gsl_lang_spec_current.md`, and `doc/gsl_lang_spec_future.md`.

- [ ] **M2. Phased Retirement of Slider Dot-Properties (`.min`, `.max`, `.period`)**
  - Add a `cmd/fix` rule rewriting `x = v; x.min = a; x.max = b; [x.period = p;]` into
    `@range(a, b [, p]) x = v;`; migrate the 8 `examples/*.gsl` models,
    `internal/testdata/example/*.gsl`, `program/preamble/gsl_description.go`,
    `doc/gsl_lang_spec_current.md`, and `doc/gsl_lang_spec_future.md`; emit compiler deprecation
    warnings when `.min`, `.max`, or `.period` are assigned; and subsequently remove legacy slider
    dot-properties from `internal/scope/pkg_file.go`.

- [ ] **M4. Complete 3-Argument `reduce(fn, collection, initial)` & Retire Legacy Argument Order**
  - Fix 3-argument `reduce(fn, coll, init)` evaluation, type inference, inlining predicates, and
    lowering across `internal/eval/const.go`, `internal/types/infer.go`,
    `internal/assembler/inline/predicates.go`, `internal/build/expression.go`, and
    `internal/fidget/custom.go`; migrate the 21 legacy `reduce(init, fn, coll)` call sites in
    `stdlib/noise/noise.gsl` and `stdlib/text/text.gsl` (regenerating `stdlib` `.pb` files via
    `./tool/build-stdlib.sh`); add `cmd/fix` rewriting and deprecation diagnostics; remove the
    dual-order fallback (`isFnOperand`); and update `program/program.proto` and `program/preamble`.

- [ ] **M5. Improve Error Messages and Locations**
  - Apply the Fast Happy Path, Rich Cold Error Path principle across the compilation pipeline so
    CLI, viewer, and SDK diagnostics highlight exact source spans and emit actionable guidance for
    both human engineers and AI GSL authors:
    - **Centralize Error Span & Source-Line Enrichment in `internal/error.go`:** Move
      `tokenWidth`/`isWordByte` and `LineFromSource` enrichment from
      `cmd/serve/internal/compiler/compiler.go` (`collectErrors`) into `internal/error.go`, using
      single-line AST `End.Column - Start.Column` spans when available, falling back to token-width
      scanning when `Length <= 1`, and fixing `scope.ErrLoc` (`internal/scope/scope.go`) setting
      `Length: 0` (which renders zero `^` carets in `program.Error.Error()`). Invoke enrichment
      upstream in `parser.ParsePackage`, `assembler.Assemble`, and `internal/build.ErrWithPkgSrc`,
      and populate `FilePath` in `cmd/compile/internal/cli/cli.go` so `gsl compile`, `gsl eval`,
      `cmd/serve`, and SDK callers all receive `file:line:col` headers, source lines, and
      full-token underlines.
    - **Promote `locateErr` to `internal/error.go` & Use `errors.As` Throughout:** Move
      `PackageAnalyzer.locateErr` from `internal/types/infer.go` into `internal/error.go` as a
      shared innermost-AST location and `PackagePath` helper (`LocateErr`) that preserves existing
      inner `*program.Error` spans via `errors.As`. Replace fragile direct `err.(*program.Error)`
      and `err.(*ErrorWithLoc)` type assertions in `internal/build/error.go` (and test runners in
      `internal/srctest/run.go` and `parser/internal/parser2/parser_test.go`) with `errors.As`, and
      resolve dependency source text in `ErrWithPkgSrc` when `PackagePath != ""`.
    - **Attach AST Node Locations Across Unlocated Compiler Passes:** Wrap bare `fmt.Errorf`
      failures with `LocateErr` at the failing AST node instead of defaulting to `1:1` across
      `internal/collect/collect.go` (missing, self-, and cyclic `import` statements at `imp.Start`),
      `internal/types/types.go` and `internal/types/infer.go` (`analyzeTopLevelVar` cycles and
      count mismatches at `assign.Start`, `@annotation` checks at `ann.Start`, and `inferUserCall`
      errors at `fnCall.Start`), `internal/eval/const.go` and `fold.go` (divide-by-zero,
      zero-vector `normalize`, constant cycles, out-of-bounds indexing, and matrix shape errors),
      `internal/lower/lower.go` and `map_reduce.go` (`map`, `reduce`, and `meshDifference`/CSG
      arity or empty-collection errors), `internal/closure/` (`validate.go`, `transform.go`,
      `specialize.go`, `unroll.go`), `internal/assembler/property/` (`property.go`,
      `derivative.go`, `parts.go`, `expand.go`, `companion.go`, `second.go`, `uv.go` for
      `.dp`/`.dtime`/`.d(var)` differentiation and `.box`/`.simple`/`.detail` errors),
      `internal/assembler/inline/` (`inline.go`, `substitute.go` recursion checks),
      `internal/assembler/topofold/topofold.go` (replacing plain `"(line %d, col %d)"` strings with
      `*program.Error`), `internal/assembler/warpfold/warpfold.go`, and `assembler/meshplan/`
      (`slice.go`, `decl.go`).
    - **Fix Parser EOF Spans, Imported-Package Attribution, String Typing & Unit Test Coverage:**
      Anchor unexpected-EOF parse errors in `parser/internal/parser2/parser.go` to the final
      non-empty token/line rather than a trailing blank line, and report the opening delimiter's
      `line:col` for unclosed `(`, `[`, and `{`. Attribute errors originating in imported packages
      (`PackagePath != ""`) to the primary file's `import` declaration or caller call site (without
      slicing `primarySrc` at the dependency's `LineNum` in `cmd/serve`) while retaining the inner
      `pkg:line:col` context. Distinguish string literals from numeric scalars and vectors in
      `parser/internal/parser2/build_value.go` and `internal/types` so invalid string arguments
      such as `sphere("x")` or `box("xyz")` fail type checking instead of lowering to rune float
      code points. Add unit tests covering `ParseError`/`innermostPosition`, `LocateErr`,
      `TokenWidth`, EOF/unclosed-delimiter spans, imported-package attribution, and CLI/viewer
      diagnostic parity.
    - **Lazy Provenance Chains, `"Did You Mean"` Hints & Human/AI Recovery Guidance:** Record
      compact, zero-string-allocation call-site provenance links during inlining in
      `internal/assembler/inline` (`inline.go`, `substitute.go`) and
      `internal/build/keyed_builtin.go` (`pushInlineSite`), formatting `"called from ..."` chains
      lazily on error, and include full cycle paths (`a -> b -> a`) on cyclic imports, variables,
      and recursive functions. Compute cold-path edit-distance `"did you mean ...?"` suggestions for
      unresolved variables, functions, package prefixes, dot-properties, and `@` annotations across
      `internal/link/link.go`, `internal/scope/pkg_file.go` (`invalidPropertyError`),
      `internal/types/infer.go`, and `parser/internal/annotation/validate.go`. Report 1-based
      parameter indices, declared parameter names, idiomatic GSL type names (`vec3`, `4x4 matrix`,
      `scalar`), operator context on `"incompatible types"` (`internal/types/types.go`), natural
      built-in signature/arity hints (`clamp(x, lo, hi)` instead of `"expects 3..3 arguments"` in
      `internal/types/builtin.go`), `.dp`/`.d(...)` differentiation provenance, and concrete
      multi-return destructuring syntax (`a, b = fn(...)`). Add targeted syntax/idiom hints for
      common human and LLM mistakes from GLSL/WGSL/JS/Python (`let`/`var`/`const`,
      `fn`/`function`/`def`, imperative `if`/`else` -> `(cond) ? a : b`, `vec2`/`vec3`/`vec4(...)`
      -> `[x, y, z]`, immutable variable reassignment citing the original declaration's `line:col`
      in `internal/scope/pkg_file.go` and `fn.go`, and bare function identifiers passed to
      `remap(fn, p)` instead of `fn()`). When reporting an unknown `@` annotation, check for
      misplaced `@scene`/`@screen` (not at start of file) and `@duration` (not after
      `@scene`/`@screen` or at top of file) and emit a placement hint. Ensure `backend/mesh` /
      `internal/fidget` receives GSL source context for error reporting.

- [ ] **M6. Strict Lexical Declaration-Order Enforcement in Assembler**
  - Reorder `clearance273` and `shcs4762` above their callers in
    `stdlib/mechanical/catalog/catalog.gsl` and rebuild `package.pb`; enforce strict top-to-bottom
    lexical variable visibility in `internal/link` and `internal/scope` across top-level
    assignments, property assignments, outer variable captures, and function-local statements (while
    keeping named functions order-independent); and turn the late `varInfo == nil` fallback in
    `internal/build/visit.go` into an internal invariant error (resolving the `TODO` in
    `internal/build/visit.go`).

- [ ] **M7. Screen-Space Quad Derivatives (`dpdx`, `dpdy`, `fwidth`) & Viewer Raymarching AA**
  - Register polymorphic scalar/`vec2`..`vec4` derivative built-ins (`dpdx`, `dpdy`, `fwidth`,
    `dpdxFine`, `dpdyFine`, `fwidthFine`) across `program/builtin.go`, `stdlib/builtin`,
    `internal/types`, and `internal/assembler/property`; emit native WGSL derivative calls in
    `backend/wgsl` and deterministic zero stubs in `eval`, `internal/fidget`, `backend/tape`, and
    `backend/audio`; and use screen-space derivatives in `examples/viewer/render/` for procedural
    material and specular anti-aliasing.

- [ ] **M8. Immutable WGSL `CodegenContext` & Upstream Coordinate-Remap Parameterization**
  - Replace mutable scope pointer swapping (`currBScope`/`prevBScope` and `withScopedAgent`) in
    `backend/wgsl/internal/codegen/delegate.go` with an immutable value-passed `CodegenContext`
    carrying the active scope and `ir.Block`, and parameterize coordinate remaps (`with(p = ...)`)
    into explicit `pos: vec3<f32>` parameters upstream in `assembler` (`internal/closure`,
    `internal/assembler/inline`) to eliminate WGSL `gsl_*remap` wrapper synthesis.

- [ ] **M9. Interactive Viewer (`cmd/serve`) Hybrid & Mesh-Only `mesh(...)` Preview Support**
  - Wire `assembler.ExtractMeshPlan` and `assembler/meshplan` preview SDF slicing into
    `cmd/serve/internal/compiler/compiler.go` to populate `CompileResponse.MeshDecls`, enabling
    simultaneous SDF raymarching + Three.js mesh placement previews for hybrid models (such as
    `examples/hybrid_bracket.gsl`) and clean zero-SDF-return compilation for mesh-only models, with
    coverage in `cmd/serve/internal/compiler/compiler_test.go`.

- [ ] **M10. Re-enable 10 Skipped Fidget Conversion Golden Tests**
  - Diagnose and fix the 10 `.glsl` conversion golden tests currently marked `"skip"` in
    `internal/fidget/testdata/` (`builtin`, `car`, `common_type`, `flying_wing`, `func`, `mod`,
    `multi_return`, `overload`, `simple`, `wgsl_keywords`), generate verified goldens, and remove
    the `"skip"` bypass in `internal/fidget/convert_test.go` (resolving its
    `"remove this once all tests are passing"` `TODO`).

- [ ] **M11. Go License Tool Migration & `stdlib/text` `cxf2gsl` Generator Restoration**
  - Replace `tool/third_party_licenses.py` with a pure Go command under
    `tool/third-party-licenses/` (aligning with `AGENTS.md` Go-only developer tooling policy), and
    restore a self-contained Go `cxf2gsl` font-to-GSL generator in `stdlib/text/_tools/cxf2gsl/`
    with updated `stdlib/text/_tools/README.md` instructions (and optional glyph generation above
    `U+3040`).

- [ ] **M12. Complete `cubicBaldwinReinforced` Lattice Function in `stdlib/lattice/honeycomb`**
  - Verify and finalize the commented-out `WIP. TODO.` `cubicBaldwinReinforced` SDF implementation
    at the bottom of `stdlib/lattice/honeycomb/honeycomb.gsl` using certified `eval`
    bounds/clearance checks, add unit tests, uncomment the function, and regenerate
    `stdlib/lattice/honeycomb/package.pb`.

- [ ] **M13. Assembler Fixed-Point Pass Gating, Incremental Re-Linking & Fold/Type Allocation
  Reduction**
  - Eliminate avoidable happy-path compiler passes and per-node heap churn in `assembler.Assemble`:
    - Gate `link.References` and `types.Analyze` inside `optimizeProgram` and Step 4 of
      `assembler/assemble.go` on actual AST mutation booleans (returning
      `(modified bool, err error)` from `lower.Transform` in `internal/lower/lower.go`) instead of
      unconditionally re-linking and re-analyzing 4 times per fixed-point iteration when
      `inline.Functions`, `eval.Fold`, `constspec.Transform`, `lower.Transform`, or
      `unroll.Functions` made no changes.
    - Remove the duplicate back-to-back `deadcode.Remove` invocation between the final
      `optimizeProgram` iteration and Step 7 in `assembler/assemble.go`, and reuse
      `assemblerParamChecker` (`newAssemblerParamChecker`) across non-mutating passes rather than
      re-walking `prog.Primary` twice per iteration.
    - Split fast silent reference re-binding (`link.References`) from cold collision/shadowing
      warning passes (`checkDotImportCollisions`, `checkLocalDeclarationCollisions`,
      `checkBuiltinShadowing`) in `internal/link/link.go`, and skip re-linking unmodified
      `prog.Dependencies` on internal assembler re-links.
    - Reuse `constCtx` cycle-detection maps (`evaluating`, `calls`) on `foldVisitor` and preserve
      matching single-element `op.ConstValues` slices on numeric literals in
      `internal/eval/fold.go` (`VisitValue`, `evalConst`) instead of reallocating per AST node.
    - Share canonical immutable `*program.Type` singletons (`Scalar`, `Vec2`, `Vec3`, `Vec4`) in
      `program/type.go` and add a zero-slice single-type fast path alongside `inferOperandType` in
      `internal/types/infer.go` to eliminate per-operand `[]*program.Type` wrapper allocations.
    - Avoid building and discarding `*program.Package` trees on intermediate reachability rounds,
      replace `O(F^2)` slice prepending (`append([]*program.PackageFile{newFile}, files...)`), and
      prune dependencies with zero reachable declarations in
      `internal/assembler/deadcode/deadcode.go`.
    - Audit standalone whole-program AST walks such as `assembler/time.go` (`omega-core#212`,
      `omega-core#232`) and integrate them into an existing compiler pass rather than re-walking
      the full program.

- [ ] **M14. Typed AST Cloning, In-Place Assembler Ownership & Conditional `meshfold`
  Short-Circuiting**
  - Eliminate reflection-heavy `proto.Clone` calls across all 39 production call sites and skip
    redundant whole-program clones when `assembler.Assemble` already owns a fresh `Program`:
    - Replace `proto.Clone` with typed `program.Clone*` helpers (`program/clone.go`, adding
      `CloneProgram`, `CloneAssignment`, and `CloneFunction`) across `program/get_import.go`
      (`GetStdPackage`), `parser/caching.go` (`CachingParser`),
      `internal/fidget/convert/buildcopy.go` (`BuildCopy`), `internal/assembler/property/`
      (`carry.go`, `remap_wrappers.go`, `share.go`), `internal/closure/` (`capture.go`,
      `specialize.go`, `transform.go`, `unroll.go`), `internal/lower/map_reduce.go`,
      `internal/assembler/constspec/constspec.go`, and `assembler/meshplan/inline.go`, and rewrite
      `program.EqualModuloLocations` (`program/program.go`) as a direct structural AST comparator
      without `proto.Clone` + `protoreflect` mutation.
    - Mutate in place (or clone only `Primary.Files`) inside `property.ExpandShared`
      (`internal/assembler/property/expand.go`) and `property.MarkParts`
      (`internal/assembler/property/parts.go`) when operating on the exclusively owned `Program`
      from `collect.Program`, avoiding full `Dependencies` deep copies.
    - Short-circuit `meshfold.FoldProgramWithSlotsChecked` (`internal/meshfold/fold.go`, enabled by
      default via `enableSlotFold: true` in `assembler/assemble.go`) when a program declares no
      mesh/STEP/warp imports and invokes no `mesh`, `bvhSdf`, or `vdbSdf` built-ins, avoiding two
      full-program `FoldMeshIndicesAt` clones plus an extra `eval.Fold` pass on analytical SDFs.

- [ ] **M16. Let `bounds` Take an Evaluation Budget, as `certify` Does**
  - `Evaluator.Enclose` (`eval/enclose.go`, what `gsl eval`'s `bounds` runs) stops at a fixed
    `encloseBudget` of 240,000 interval evaluations, a sixth per face; `certify` takes the evaluator's
    budget (`SetCertifyBudget`) and a request can raise it. A part whose intervals compound, as a
    `sweep()` does (its section read at its path's distance), needs more: `certify` proves the space above
    the Profile Modeling track's test sweeps in about 300,000 evaluations, and `bounds` cannot prove their
    boxes at all ([profile_modeling_20261117](./tracks/profile_modeling_20261117/plan.md), Phase 6).
  - Proposal: `Enclose` reads the evaluator's budget when one is set, its faces sharing it as now, and
    `gsl eval`'s `bounds` request takes a budget as `certify`'s does. Test: a sweep's box proves with a
    raised budget and not with the default.

- [ ] **M19. Fix 0.2.0 Depth-10 Welded Mesh Closure Regression & `inf mm` Diagnostic (`omega-core#244`)**
  - Diagnose and fix the `0.2.0` regression where a welded depth-10 mesh (drone arm) fails the
    closure check and reports `inf mm` departure / suggests `--tolerance inf` (whereas `0.1.3`
    produced a finite tolerance). Add regression tests covering finite departure reporting and
    welded mesh closure.

- [ ] **M20. Move Non-Finite Constant (`NaN`/`Inf`) & Divide-by-Zero Checks Into Assembler (`omega#282`)**
  - Move `finiteConstants` (`math.IsNaN` / `math.IsInf` checks) out of
    `backend/wgsl/internal/codegen/expression.go` into `assembler` / `internal/eval` so all
    backends (`wgsl`, `mesh`, `eval`, `tape`, `audio`) reject constant divide-by-zero, mod-by-zero,
    and overflow uniformly with exact AST locations (`omega#282`).
  - *Open Question:* Should runtime-guarded division/modulo checks or warnings also be considered
    when a denominator can be zero at `time == 0`?

- [ ] **M21. Reduce Serialized `program.Package` AST Payload Size**
  - Reduce the memory and serialization footprint of `*program.Package` / `*program.Program`
    payloads when transitive standard library ASTs are bundled (`gsl_ast_payload_opt_20260728`):
    evaluate binary compression (gzip/zstd), symbol-delta references against embedded `stdlib`
    packages, and avoiding redundant serialization of untouched stdlib ASTs.

- [ ] **M22. Return Partially Populated `program.Package` & `program.PackageFile` on Parse Errors**
  - Update `parser/internal/parser2` and `parser.ParsePackage` to initialize `program.Package` and
    attach each `program.PackageFile` upfront, populating `@screen`, `Imports`, `MeshImports`,
    `StepImports`, `WarpImports`, and top-level declarations incrementally statement-by-statement
    (`gsl_parser_short_circuit_ast_imports_20261001`).
  - Return the partially populated `*program.Package` alongside any parse error (caching only
    error-free parses) so `cmd/fix` and downstream document/asset scanners can inspect partial
    sources without custom regex fallbacks.

- [ ] **M23. Decouple Compiler Knowledge of Specific `stdlib` Methods via Metadata (`omega-core#220`)**
  - Compiler passes such as `internal/assembler/lift/lift.go` hardcode specific stdlib function
    names (e.g., `cropToBox`), creating fragile coupling between `stdlib/` and `internal/`.
  - Investigate generating `stdlib/compile_info.go` from structured stdlib header directives (e.g.,
    `//gsl:compile lift=false` or `//gsl:compile noLift`) with a verification test asserting the
    generated metadata stays in sync with `stdlib/*.gsl`.
  - *Open Question:* Which compiler behaviors (lift suppression, inlining hints, acceleration
    hooks, property carriers) should be driven by stdlib metadata vs. AST analysis?

- [ ] **M24. Promote Compiler Magic Strings to Op-Codes, Proto Enums & Typed Constants (`omega-core#234`)**
  - Audit string-keyed dispatch across `program/`, `internal/`, and `backend/` (annotation kinds,
    operation/property names, and builtin identifiers) and promote stable sets to protobuf enums,
    op-codes, or exported constants (starting with public annotation kinds in `program/program.go`
    per `omega-core#234`).

- [ ] **M25. Reference `gaborSpinodoid` Parity, Fidget CPU Colour Render & Legacy `hodge` Naming (`omega-core#178`, `#179`)**
  - Support `gaborSpinodoid` as the reference field across every backend (including a WGSL
    reference field with GPU parity tests), implement `LitOptions.Device = "fidget"` CPU colour
    rendering to retire `eval.Render`, and remove remaining non-spinodoid `"hodge"` naming
    mentions in `omega-core` (extension, annotated-mesh decoder, surface-analysis maps).

- [ ] **M26. Meshing Quality: Concave MC Split-Face Holes, BVH MDC Sharp Edges & Thin-Wall Gyroids (`omega-core#31`, `#40`, `#170`)**
  - Resolve marching cubes split-face holes in concave walls (asymptotic decider / MC33,
    `omega-core#31`), improve MDC quality on exact BVH fields (`bvhSdf`) where sharp edges produce
    degenerate triangles/open edges (`omega-core#40`), and investigate non-manifold edges on
    thin-wall gyroid lattices at high depth (`omega-core#170`).

- [ ] **M27. Export Completeness: Go `importMesh` Export, 3MF Import & GLB PBR Materials (`omega-core#37`)**
  - Register mesh oracles in `cmd/compile` / `cmd/serve` so programs using `importMesh` can be
    exported from Go, add 3MF import support, and export full GSL PBR materials to GLB
    (`metallic`/`roughness`, `KHR_materials_volume` for glass).

- [ ] **M28. Windows Python Wheel Builds (`omega-core#20`)**
  - Add Windows CI build and test support for the `omega-gsl` Python wheel once MinGW/MSVC builds
    of OpenVDB and TBB are provisioned for cgo.

- [ ] **M29. Preserve Property DAG Sharing & Add Operand-Identity CSE in WGSL Codegen (`omega#506`, `#587`)**
  - Stop `flattenRemaps` (`internal/assembler/property/color.go`) from deep-copying shared
    `*program.Operand` DAG nodes (measured 1.6×–5.2× duplication), and add operand-identity CSE in
    `backend/wgsl/internal/codegen` so `.color`, `.material`, and `.second` share repeated
    subexpressions instead of inflating WGSL output.

- [ ] **M30. Fix Flat Companion Namespace Capture & Inliner Lambda Scope Lookup (`omega#719`, `#723`)**
  - Isolate companion function resolution (`internal/assembler/property`) from user-package
    namespaces so a user-defined function (e.g., `normalize`) cannot shadow/taint `builtin` calls
    (`omega#719`).
  - Fix `internal/assembler/inline` resolving a callee's lambdas in the caller's scope (`omega#723`)
    with a size/inlining guard so `Text_Glyphs` / `font3` do not blow up to ~86 MB.

- [ ] **M31. Analytic Noise Gradients via Assigned `.dp` Property (`omega#752`)**
  - Support an assigned `.dp` property (analogous to `.box`) so noise functions can supply closed-form
    analytic gradients instead of differentiating the lattice numerically/symbolically.

- [ ] **M32. Shared Hand-Written GSL Byte Scanner & Unified `cmd/fix` Lexing**
  - Replace the regex-driven `gslLexer` (`lexer.MustSimple`, 8 compiled regular expressions in
    `parser/internal/parser2/parser.go`) with a zero-allocation hand-written byte scanner over
    source slices, exposed both through a Participle `lexer.Definition` adapter for
    `parser/internal/parser2` and a shared token/trivia API (reusable by `L9` `cmd/fmt` and `L10`).
  - Provide exact byte `Start`/`End` offsets, line vs. block comment distinction, optional trivia
    retention, and multi-character operator handling (`<=>`, `||`, `&&`, `==`, `!=`, `<=`, `>=`)
    needed by source-rewriting tools without leaking Participle types into consumers.
  - Migrate both hand-rolled lexers in `cmd/fix/internal/fix` — `tokenizeGSL` (`logical.go`, used
    by `logical.go`, `operators.go`, and `ui_controls.go`) and `nextGSLToken` (`omega_import.go`,
    used by `domain.go`, `renames.go`, `texture.go`, `shadow.go`, and `omega_import.go`) — onto
    the single canonical scanner so the parser and `cmd/fix` stay in sync as new token rules
    (such as `S15`) are added.

## 7. Small Targeted Cleanups

- [ ] **S2. Phased Retirement of Legacy `// Scene Size:` & `// Scene Grid:` Header Comments**
  - Run `bin/gsl fix` across the 72 `.gsl` files in `internal/testdata/example/` and inline test
    fixtures, emit compiler deprecation warnings in `parser/internal/parser2/legacy_scene.go` when
    legacy comments are parsed, and subsequently delete `legacy_scene.go`.

- [ ] **S10. Replace WGSL Backend Regexes, `NumericOp.Codegen` & Post-Unrolling Fallbacks**
  - Replace regex type-name and identifier parsing (`arrayTypeRE`, `matrixTypeRE`,
    `detailValueNameRE`, `simpleValueNameRE`, and `backend/wgsl/host.go` `sdShapeSig`/`var<private>`)
    in `backend/wgsl/internal/codegen/simple.go` (`blendRows`, `omega-core#186`) and
    `backend/wgsl/host.go` with structured assembler/IR metadata (resolving the `TODO` in
    `backend/wgsl/internal/codegen/simple.go`), remove/refactor string-building
    `(*NumericOp).Codegen` and obsolete post-unrolling broadcasting fallbacks in
    `internal/fidget/convert/type.go` (`vecType.ExpandTrees`) and
    `backend/wgsl/internal/wgsl/numeric_op.go`, and flatten single-use cross-statement `let` chains
    for associative accelerated ops in `internal/lower/lower.go`.

- [ ] **S11. Resolve Residual `inline`, `eval`, `meshfold`, and `fidget` Code `TODO`s**
  - Extract the `"gsl_tmp_"` constant in `internal/assembler/inline/inline.go` (`TODO`) and resolve
    the `TODO` on `shouldInlineMultiReturnCall` in `internal/assembler/inline/predicates.go`;
    extract `"matrix"`/`"vector"`/`"multiply"` constants at both `TODO` sites in
    `internal/eval/const.go`; inline trivial `FoldProgram` and document cloning behavior on
    `FoldProgramWithSlots` in `internal/meshfold/fold.go` (2 `TODO`s); and warn or check
    parent-scope variable shadowing in `internal/fidget/convert.go` (`TODO` in `validateName`) via
    `internal/scope`.

- [ ] **S12. Audit `program/meshasset.Registry` vs. `Cache` & Reserve Deprecated Tape Field**
  - Consolidate or deprecate index-keyed `program/meshasset/registry.go` in favor of
    content-addressed `program/meshasset/cache.go`, and reserve deprecated
    `SpinodoidOracle.levelBias` (`field 9`) in `backend/tape/tape.proto` and
    `internal/fidget/internal/rust/src/tape.rs` once no legacy serialized tapes remain.

- [ ] **S13. Self-Contained Code Comments, Tool Test Fixtures & Asset Extensions**
  - Rewrite remaining pre-extraction repository paths and external application/service names in
    comments and test fixtures across `program/`, `stdlib/*.gsl` (rebuilding `package.pb` via
    `./tool/build-stdlib.sh`), `backend/`, `internal/assembler/property/`, `internal/fidget/`,
    `examples/viewer/*.css`, `tool/run-go-tests/internal/*_test.go`, `tool/build-fidget.sh`, and
    `stdlib/pkg_info_test.go`; fix the `@slider` -> `@range` typo in `README.md`; and retire legacy
    non-standard asset extensions in `parser/internal/parser2/build_imports.go` once `L2` lands.

- [ ] **S15. Support Hexadecimal Numeric Literals (`0x...`) & 6-Digit `#RRGGBB` Color Literals**
  - Add hexadecimal integer literal lexing (`0[xX][0-9a-fA-F]+` ordered before `Float` and `Int` in
    `gslLexer`) and `Number` parsing (`strconv.ParseUint` -> `float64`) across
    `parser/internal/parser2/parser.go`, `grammar.go`, `capture.go`, and `parse_scene.go` (with
    clear parse errors on malformed `0x` prefixes).
  - Add strictly 6-hex-digit `#RRGGBB` sRGB color literals in `parser/internal/parser2`
    (`parser.go`, `grammar.go`, `build_value.go`) lowering to `[r/255, g/255, b/255]` (with
    `@color` UI control support in `assembler/ui` and `examples/viewer/`), emitting targeted parse
    errors on non-6-digit `#...` forms (with a CSS digit-doubling hint on 3-digit `#RGB`, e.g.,
    suggesting `#FFFFFF` for `#fff` and `#AABBCC` for `#abc`).
  - Keep `color.fromHex` in `stdlib/color/color.gsl` unchanged for now, add a `cmd/fix` rule
    rewriting `color.fromHex("#RRGGBB")` / `color.fromHex("RRGGBB")` calls to `#RRGGBB`, update
    syntax highlighting in `examples/viewer/editor/editor.js`, and document both literals in
    `doc/gsl_lang_spec_current.md`, `doc/gsl_lang_spec_future.md`, and
    `program/preamble/gsl_description.go`.

- [ ] **S17. Remove `compile eval`, `compile skill` & `compile viewer` in Favor of `gsl` Subcommands Only**
  - Remove the `os.Args[1] == "eval"`, `os.Args[1] == "skill"`, and `os.Args[1] == "viewer"`
    branches from `cmd/compile/main.go` and the `compile eval` usage line from
    `cmd/compile/internal/cli/cli.go` so `cmd/compile` only compiles GSL sources; move
    `cmd/compile/internal/evalcmd` (plus `cmd/compile/render_eval_test.go`) and
    `cmd/compile/internal/skillcmd` into `cmd/gsl/internal/` and dispatch `viewer.Run`
    (`cmd/serve/viewer`) directly from `cmd/gsl/internal/cli/cli.go` (updating usage headers,
    `cmd/gsl/internal/cli/cli_test.go` + `viewer_test.go`, and unifying static wheel linkage in
    `tool/build-wheel.sh` and `python/omega-core` so Fidget is not linked twice).

- [ ] **S18. Pre-Index `wgsl.Render` Span Lookups, Memoize `reachesKeyedBuiltin` & Avoid Double WGSL
  Serialization**
  - Pre-index top-level assignments and functions once in `backend/wgsl/render.go`
    (`newLocationCollector`) and key `visited` by typed structs/pointers instead of re-scanning
    `packageAssignments(c.module)` and `packageFunctions(c.module)` (`O(R * A^2)`) and formatting
    `fmt.Sprintf("assign:%p:%d", ...)` / `fmt.Sprintf("fn:%p", ...)` keys on every reference.
  - Fast-skip `reachesKeyedBuiltin` in `internal/build/keyed_builtin.go` when
    `!prog.GetGlobalTextures().GetUsesSpinodoid()` and memoize reachability per `*program.Function`
    rather than allocating `visited`/`anonFnDecls` maps and `fmt.Sprintf` keys on each `FnCall`.
  - Track `withDisplacement` calls directly during `BuildFuncCall` rather than serializing
    `d.module.WGSL()` mid-build in `backend/wgsl/internal/codegen/build.go` and scanning the full
    module string in `displacementEvident` (`backend/wgsl/internal/codegen/displace.go`);
    investigate pre-walking and caching expression-tree metadata in
    `backend/wgsl/internal/codegen/expression.go`;
    synchronize or pre-allocate `vecTypes`/`listVecTypes` in `internal/fidget/convert/type.go`; and
    replace `fmt.Sscanf(name, "gsl_tmp_%d", &n)` in `internal/assembler/inline/inline.go`
    (`initAnonCounter`) with `strings.TrimPrefix` + `strconv.Atoi`.

- [ ] **S19. Audit & Remove Test-Induced `nil` Guards, Unused Parameters & Dead/Test-Only Helpers
  (`clean-go-test-guards`)**
  - Preserve defensive input validation at public SDK boundaries (`parser`, `assembler`, `eval`,
    `backend/*`) while restoring clean internal domain invariants across Go production files:
    - **Delete unreferenced dead helpers:** remove `subdivide8` (`eval/certify.go`), `shadeLit`
      (`eval/litrender.go`), `(*pcg64).uniform` (`program/noise/spinodoid/numpy.go`), `NewSubExpr`
      (`backend/wgsl/internal/wgsl/expression.go`), `VecType` and `NewListVecType`
      (`internal/fidget/convert/type.go`), `ReferenceGaborSpinodoidOracleID`, `RegisterReferenceGaborSpinodoid`, and
      `ReferenceGaborSpinodoidTree` (`internal/fidget/fidget.go`), and `JSONEq`
      (`internal/test/assert/json.go`).
    - **Relocate or inline test-only internal exports out of production `.go` files:** move
      test-only wrappers/constructors into `*_test.go` (or call production APIs directly) for
      `NewUniformDecl` (`backend/wgsl/internal/ir/decl.go`), `Expand`
      (`internal/assembler/property/expand.go`), `NewEngine`
      (`internal/assembler/property/property.go`), `UFields` and `VFields`
      (`internal/assembler/property/uv.go`), `GraphPackages`
      (`internal/assembler/warpfold/warpfold.go`), `ConstElementsPkg` (`internal/eval/const.go`),
      `ToColorShapes` (`internal/fidget/convert/color.go`), `UnrollReduce`
      (`internal/lower/map_reduce.go`), `FoldMeshIndices` (`internal/meshfold/fold.go`), and
      `IsSupported` (`parser/internal/annotation/annotation.go`).
    - **Drop unused internal parameters & `_`-rename unused interface parameters:** remove unused
      `op` on `(*sliceCtx).sliceMeshCSG` and `(*sliceCtx).sliceMeshLiteral`
      (`assembler/meshplan/slice.go`), `expressions` on `(*Delegate).BuildMeshSdfCall`
      (`backend/wgsl/internal/codegen/mesh_sdf.go`), `currentPkgPath` on
      `(*inliner).shouldInlineCall` and both `calleePkgPath` and `currentPkgPath` on
      `(*inliner).shouldInlineMultiReturnCall` (`internal/assembler/inline/predicates.go`),
      `pkgPath` on `addCompanions` (`internal/assembler/property/carry.go`), `op` on
      `(*warpFolder).rewrite` (`internal/assembler/warpfold/warpfold.go`), `fc` on
      `(*transformer).enclosingNamesForList` (`internal/closure/enclosing.go`), `env` on
      `(*transformer).unrollFunctionFold` (`internal/closure/unroll.go`), `name` on
      `(*Delegate).builtinUnaryScale` (`internal/fidget/convert/builtin.go`), and `fc` on
      `(*FnScope).CallFrom` (`internal/scope/fn.go`), and rename unused interface-mandated
      parameters to `_` across `internal/link`, `internal/eval`, `internal/assembler/deadcode`,
      `internal/assembler/property`, `internal/scope`, `internal/fidget/convert`,
      `backend/wgsl/internal/`, and `backend/audio/internal/codegen`.
    - **Eliminate test-induced internal `nil` skips & update test fixtures:** remove redundant
      `if file == nil`, `if a == nil`, `if v == nil`, `if ft == nil`, `if g == nil`, and
      `if fn == nil` guards inside internal passes (`internal/meshfold/fold.go`,
      `internal/assembler/property/expand.go`, `parts.go`, and `carry.go` — including PR `#230`
      guards — `internal/assembler/inline/inline.go` and `substitute.go`, `internal/eval/const.go`,
      and `backend/wgsl/render.go`), document upstream non-nil AST invariants, and update unit test
      AST fixtures to satisfy them.

- [ ] **S24. Add Viewer `Fix` Button for `gsl fix` Warnings & Document Registered Fixers**
  - Promote `cmd/fix/internal/fix` to `internal/fix` (`layer 0`) so `cmd/fix`, `internal/compile`,
    and `cmd/serve` share the same source-to-source refactoring registry.
  - On the cold path in `compile.Process` (`internal/compile/compile.go`), when warnings exist,
    set `Fixable bool` (`json:"fixable,omitempty"`) on `compile.Response` via `fix.Apply`.
  - Add `POST /api/fix` in `cmd/serve/internal/server` and a floating right-aligned `Fix` button in
    `#warning-wrapper` (`examples/viewer/`) that appears when `resp.fixable` is true, replaces the
    editor buffer via a single undoable CodeMirror transaction, marks dirty, and recompiles.
  - Document `gsl fix`'s registered fixers and `gsl fix help <name>` in `README.md`.

- [ ] **S25. Verify & Fix Fidget Meshing `time > 0` Remap Bug (`omega#280`)**
  - Verify whether `omega#280` (a box that renders rectangular in WGSL but distorts in STL when
    `timeCycle > 0`) still reproduces in `omega-core/internal/fidget` and `backend/mesh`; add a
    regression test and fix if still present, or document as resolved.

- [ ] **S26. Fix Viewer WGSL Error Line-Number Offset Against Framework-Wrapped Shader (`omega#248`)**
  - Update the `createShaderModule` monkey-patch in `examples/viewer/render/viewer.js` to anchor
    line-number offset calculation on the user's function body (`{` block preserved verbatim by
    Three.js `WGSLNodeFunction.getCode`) rather than `wgslCode.match(/fn\s+[a-zA-Z0-9_]+/)` so
    WebGPU error notifications point to user WGSL lines instead of framework prologue lines.

- [ ] **S27. Audit & Prune GSL Reserved Words List (`omega#132`)**
  - Review the reserved words table (`program/`) to remove unnecessary GLSL/WGSL reserved words
    that do not need to be reserved in GSL, while keeping backend identifier sanitization safe.

- [ ] **S28. Sync `doc/gsl_lang_spec_future.md` with Current Spec & Tag Audited Commit Hashes (`omega-core#174`)**
  - Update `doc/gsl_lang_spec_future.md` to reflect recent changes in `doc/gsl_lang_spec_current.md`
    (per `omega-core#174`), and record the git commit hash last audited in both spec headers so
    future drift can be diffed directly.

- [ ] **S29. Assert `program.Dependencies` Topological Sort Order**
  - Add an invariant check asserting that `program.Dependencies` are sorted topologically according
    to the program specification (dependencies before dependents), alongside cyclic-reference
    detection.

- [ ] **S32. Add Sync Test Between Python Wheel API & Go `omega-core` API (`omega-core#223`)**
  - Add an automated test verifying that `python/omega-core` exposes and stays in sync with the
    `gsl eval` / `omega-core` public API surface.

- [ ] **S33. Auto-Generate or Sync `examples/viewer/editor/gsl_lexicon.json` (`omega-core#238`)**
  - Replace the hand-maintained, stale `examples/viewer/editor/gsl_lexicon.json` (which still lists
    removed names such as `patternPolarXY` and `rotateXY`) with a generated file or consistency
    test derived from `stdlib` and `program`.

- [ ] **S34. Stop Passing Imported `stdlib` Constants as WGSL Parameters (`omega-core#220`)**
  - Refine `(*Delegate).IsParameter` in `backend/wgsl/internal/codegen/expression.go` so immutable
    imported stdlib constants (such as `vector_zero` and `vector_dirZ`) are not threaded as
    function parameters through every generated WGSL remap helper.

- [ ] **S35. Fix `reduce` Closure Parameter Passing to Document-Scope Helper (`omega-core#81`)**
  - Fix the scoping bug found in `omega-core#81` where a document-level `reduce` function passing
    an enclosing function's closure parameter to a helper fails with `"undefined identifier:
    <helper>"` (whereas the same pattern in `stdlib` succeeds).

- [ ] **S36. Share Repeated Part-Box Subexpressions Across Parts (`omega-core#88`)**
  - Extend `M17`'s per-part `shareBoxRepeats` (`internal/assembler/property/parts.go`) to share
    repeated box subexpressions across multiple parts in the same document (e.g., `transform_box`).

- [ ] **S37. Move `gears.gearProfile` Tip Chamfer to Unit-Gradient Bevel Operator (`omega-core#91`)**
  - Update `stdlib/mechanical/gears` (`gearProfile`) to use the unit-gradient bevel chamfer
    operator from `omega-core#91` and bound its involute flanks.

- [ ] **S38. Remove Redundant `simpleTexture` Property Switch (`omega#730`)**
  - Remove `simpleTexture` from property lowering now that it is identical to `simpleValue`.

- [ ] **S39. Tighten Fidget `select` 1-ULP Precision & Cellular Noise Interval (`omega#628`, `#411`)**
  - Fix Fidget's `select` 1-ULP discrepancy when its condition holds without loosening mesher
    intervals (`omega#628`), and tighten the cellular noise Fidget interval oracle from `[0, 1]`
    to scan touched cells (`omega#411`).

- [ ] **S40. Restrict `program/refs` Mesh/Asset Collection to Call-Graph-Reachable Functions (`omega#392`)**
  - Narrow `program/refs` asset collection so assets referenced only by unused library functions
    are not slotted or required to exist at compile time.

## 8. Open Design Questions

The backlog is a living document; the following design questions remain open for future discussion:

- **Empty Lists & Language Templates:** How should GSL handle placeholders where a list starts
  empty (e.g., `gates = []` before the first gate is added) without breaking static compilation or
  vector Hadamard product semantics? Options discussed include dead-code/template annotations that
  the compiler partially validates and UI/AI can instantiate.
- **Capturing Design Intent (`omega#147`):** Should GSL support structured comments or metadata
  linking geometry/constraints to the engineering intent or prompt that created them?
- **Stdlib-to-Compiler Directives (`M23`):** Should `//gsl:compile ...` directives in `stdlib/*.gsl`
  drive generated Go metadata tables (`stdlib/compile_info.go`), or should compiler passes infer
  these properties structurally?
- **Off-the-Shelf Standard Part Constraints (`L12`, `omega#183`):** What language mechanism should
  mark catalog parts as fixed-dimension / rigid-transform-only?

## 9. Acceptance Criteria

- [ ] Every backlog item is categorized into `Large`, `Medium`, or `Small` with concrete,
      code-verified `omega-core` context and relative paths.
- [ ] All documentation, terminology, and path references within this specification are completely
      self-contained inside `omega-core`.
- [ ] Compiler, parser, codegen, and diagnostics items uphold the Core Engineering Principles:
      fast, low-allocation happy-path compilation on valid `.gsl` inputs, rich lazy cold-path
      diagnostics on errors/warnings, and strict boundary validation paired with clean internal
      domain invariants (`clean-go-test-guards`).
- [ ] Large and Medium entries provide clear architectural boundaries and sub-goals from which
      standalone Conductor tracks (`spec.md` + `plan.md`) can be created as needed, while Small
      entries define self-contained cleanups verifiable via `./tool/check.sh` and `./tool/test.sh`.

## 10. Out of Scope

- **Native Boolean Type (`bool`):** Introducing a separate `bool` primitive type with implicit
  scalar conversion is intentionally excluded; GSL retains scalar `> 0.0` truthiness.
- **Parallel Pairwise Assignment (`a, b = expr1, expr2;`):** Rejected (`omega#429`) because GSL is
  single static assignment; multi-return destructuring (`a, b = fn(...)`) remains supported.
- **Parser Expression Depth Limit Removal:** Lifting the 127-level `PkgFileScope.IncExprDepth`
  recursion cap is excluded from the planned roadmap.
- **External Service, RPC, or Cloud Infrastructure Concerns:** Microservice dispatchers, remote
  RPC transport layers, authentication, and cloud deployment pipelines lie outside `omega-core`.

## 11. Completed

Completed backlog items archived here to keep the active tiers focused while preserving stable
item IDs and historical measurements.

- [x] **M15. Fold a Builtin Call's Constant Arguments into Its Body: Measured, Not to Build**
  - The idea: `internal/assembler/inline/inline.go` returns early for builtin-package functions unless they
    remap a field argument, so `profileXY` called with constant lists ships as a WGSL function over arrays,
    and its per-vertex geometry is recomputed per point. Inlining such calls (letting a builtin with all
    constant arguments through the ordinary rules) was prototyped and measured on 2026-11-18 in the Profile
    Modeling track ([profile_modeling_20261117](./tracks/profile_modeling_20261117/plan.md), Phase 2).
  - Measured on the GPU, 64 evaluations per point over 1M points, less a trivial field's time, on slider-free
    copies of the examples:

    | Field                         | As now | Builtins inlined | WGSL          |
    | :---------------------------- | -----: | ---------------: | :------------ |
    | `profile_arcs.gsl`            |  34 ms |           127 ms | 118 → 558 KB  |
    | `profile_corners.gsl`         |  57 ms |            25 ms | 248 → 80 KB   |
    | its left U (exact corners)    |   4 ms |           7.5 ms | 12 → 39 KB    |
    | its blended U (without colour)| 13.5 ms |          9.5 ms | 60 → 14 KB    |

  - Not to build as a rule: it is no reliable win (the arcs example is 3.7× slower, its code four times the
    size), and it never reaches the documents people draw, whose points come from sliders, runtime values,
    so their calls never have constant arguments. Our own fold also leaves constant work such as
    `length()` of a constant vector to the GPU compiler.
  - How to measure: `gpu-eval` with the parity harness's own `main` over many points is bound by its ~25 ms
    floor (a trivial sphere costs as much as a profile part), so per-part numbers from it are noise. Keep
    `assembleShader`'s prelude, replace `main` with a loop of 64 `sdShape` calls at shifted points summed
    into one output per point, run 1M points with stride 1, and subtract a trivial field's time.

- [x] **M17. Share What a Part's Box Repeats** *(Completed in PR `#88` via per-part
  `shareBoxRepeats`; cross-part sharing tracked in `S36`)*
  - A part's box reaches the WGSL as the `lo` and `hi` of `shrinkToVanish(shape, lo, hi, solid)`
    (`internal/assembler/property/parts.go`), six expressions the box domain builds as trees, and the
    codegen writes them out whole, evaluated per point for the viewer's culling. A profile's bounds arrive
    fully expanded (min and max over every point's slider expression, read again in an arc profile's
    bulge), and a rule such as `swept` reads a section's bound in several corners, so the same subtrees
    repeat many times. Measured on 2026-11-18 in the Profile Modeling track
    ([profile_modeling_20261117](./tracks/profile_modeling_20261117/plan.md), Phase 7): the box is 52 KB of a
    60 KB closed `sweep` whose path keeps its box, and 33 KB of `profile_sweep_open.gsl`'s 45 KB.
  - Prototyped (not kept, the patch in the session's scratchpad): before wrapping a part, hoist each
    subtree its box repeats into a value of its own declared just before the part, largest saving first,
    ordered so each value follows those it reads; the codegen writes them as `let`s. Values identical
    (GPU checksums equal); with sliders as runtime values, 64 evaluations a point over 1M points:

    | Field                          | WGSL now | Shared  | GPU per point              |
    | :----------------------------- | -------: | ------: | :------------------------- |
    | closed `sweep`, path with box  |  59.7 KB |  9.8 KB | within noise (0–6 ms)      |
    | `profile_cylinder.gsl`         | 131.8 KB | 24.3 KB | 8–10 ms faster, about half |
    | `profile_sweep_open.gsl`       |  55.4 KB | 23.8 KB | 2–5 ms faster              |
    | the other `profile_*` examples | unchanged | unchanged |                          |

    The alternative, keeping a library call that reads neither p nor time as a call in the box domain (with
    `profileXY`'s bounds through single-return helpers), did less (19.8, 44.2 and 30.1 KB), grew
    `profile_star.gsl` from 4.4 to 7.0 KB by keeping a box that folded to constants as a call, and needs a
    p-read analysis in the box domain; both together were no better than sharing alone.
  - Goldens: of the 87 example goldens (`backend/wgsl/internal/codegen/testdata/example`), four move with
    the prototype, each slightly larger: CoreXY Printer 164,701 → 165,376 bytes, Printer Gantry 59,652 →
    60,392, Motion Proof 4,205 → 4,242, Parametric Proof 4,348 → 4,369. They repeat only small subtrees,
    where a `let` costs more than it saves; a minimum saving per hoist (to be measured) should leave them
    as they are. Regenerating any golden waits for the owner's authorization, with the diff shown.
  - Proposal: the pass in `MarkParts`, on the part's six corners together, hoisting a subtree only when
    its saving passes the threshold; the hoisted values named so they cannot clash (`freshName`). Tests:
    a part's values unchanged with the pass on and off; the closed sweep's and `profile_cylinder`'s WGSL
    under a size bound; the four goldens above unchanged once the threshold is set.

- [x] **M18. Branch, Not Select, Where a Ternary's Condition Is the Same Everywhere** *(Completed in
  PR `#92` via explicit `choose(condition, onTrue, onFalse)` uniform branch marker)*
  - A GSL ternary becomes WGSL `select(falseValue, trueValue, condition)`
    (`backend/wgsl/internal/wgsl/select.go`), which evaluates both values. Where a value is costly, a call,
    and the condition is the same at every point, a constant kind, a slider or a descriptor handed to a
    function, both run everywhere though one is wanted. The descriptors of `profileEdgesXY` are such a case:
    every edge runs the Bezier step, a cubic solve, whatever its kind. Measured 2026-11-19 in the Profile
    Modeling track ([profile_modeling_20261117](./tracks/profile_modeling_20261117/plan.md), Phase 3), 64
    evaluations a point over 1M points, less a trivial field: the arc L as `profileXY` 4.3 ms, the same L
    as `profileEdgesXY` with line and arc descriptors 44 ms, the example's Bezier plate 33 ms. Choosing
    by a select on the constant kind measured no faster: the descriptors reach the WGSL as a function's
    array argument, so the GPU compiler cannot see the kind as a constant.
  - Prototyped by hand in the generated WGSL, the one dispatch in `profileAnyEdgeSidedXY` written as
    `if (kind.y > 0.5) { return bezier(...); } return arc(...);`: the L 44 → 14.5 ms, the plate
    33 → 17.8 ms. Most of what is left is the second dispatch, the tangents of either kind.
  - Proposal: where either value of a ternary holds a call and its condition reads nothing that depends on
    p, the codegen writes `var v: T; if (condition) { v = trueValue; } else { v = falseValue; }`, with the
    statements only one value needs moved into its branch. A branch every point takes the same way costs
    one of the two; a divergent one costs about what the select did. WGSL refuses an implicit derivative
    (`textureSample`, `dpdx`) in control flow that is not uniform, so a value holding one keeps the select.
    The interval and CPU paths, which evaluate both as now, are unchanged.
  - Tests: GPU parity, values unchanged; the edge profiles' time on the GPU against these numbers; the
    WGSL goldens that move (any document whose ternaries choose between calls on a constant, the stdlib's
    corner kinds among them), shown and regenerated only with the owner's authorization.

- [x] **S1. Generalized Postfix Modifier Chaining (`Modifiers []*Modifier`)**
  - Replace single `Access *Accessor` + `Index *Expression` fields on `Factor` in
    `parser/internal/parser2/grammar.go` and `build_expr.go` with repeatable `Modifiers []*Modifier`
    (`@@*`) folding `.member`, `.dp`/`.dtime`/`.d(var)`, and `[index]` left-to-right (supporting
    expressions such as `m[0][1]`, `pts[0].x`, and `body.box[0]`).

- [x] **S3. Reject Legacy `not(...)`, `and(...)`, `or(...)`, and `atan2(...)` Calls with Hints**
  - Completed & superseded by track `remove_functional_operators_20261201`: removed all 9 legacy
    functional operator primitives (`add`, `sub`, `mul`, `div`, `mod`, `neg`, `and`, `or`, `not`)
    from `program/primitive.go`, reserved `"mod"`, wired parse-error replacement hints with
    `gsl fix`, and added `cmd/fix` `-operators` alongside `-logical`.

- [x] **S4. Retire Legacy Prelude Import Alias Shims in Parser & Auto-Import**
  - Updated legacy test fixtures across `assembler/`, `parser/`, `eval/`,
    `internal/fidget/convert/testdata/`, `internal/testdata/`, and
    `backend/wgsl/internal/codegen/testdata/`, and removed the silent `vector`/`builtin` `"omega"`
    import rewrite shims in `parser/internal/parser2/build_imports.go`,
    `internal/scope/pkg_file.go`, and `program/auto_import.go`.

- [x] **S5. Migrate `cmd/serve` Off `audio.ExtractAudio` & Delete String-Based Audio Splitter**
  - Refactor `cmd/serve/internal/compiler/compiler.go` (and `backend/audio` tests) to run a single
    `assembler.Assemble(..., assembler.WithVariants())` pass with `assembler/variation.Program`
    instead of invoking `audio.ExtractAudio` and assembling twice, then delete `audio.ExtractAudio`
    and `backend/audio/internal/extract/`.

- [x] **S6. Enforce `tool/analyze-deps -rules` in `tool/check.sh` & Remove Dead `internal/pkg`**
  - Resolve the 5 active `tool/analyze-deps -rules` layer/pass-separation violations
    (`internal/assembler/topofold/topofold.go`, `program/range_test.go`,
    `program/returns_traversal_test.go`, and `internal/lower/lower_test.go`), delete the unused
    `internal/pkg/manager.go` package, narrow eligible `internal/*` packages, and wire
    `go run ./tool/analyze-deps -rules` into `tool/check.sh`.

- [x] **S8. Zero-Copy Local Asset Resolution & Allocation-Free `source.Manager` Lookup** *(Completed
  in PR `#204`)*
  - Add local file path or `io.ReadCloser` streaming asset resolution on `assembler/source`
    (`internal/source/local.go`) so large `.stl`/`.step`/`.vdb` assets need not be copied into heap
    `[]byte` slices, and refactor `Manager.Sources` and `Manager.Asset` (`internal/source/multi.go`)
    to return `nil` on package/asset miss instead of allocating `ErrPkgNotFound` wrappers (resolving
    both `TODO`s in `internal/source/multi.go`).

- [x] **S9. Split Material Resolution Out of `property/color.go` & Fix Multi-Return Forwarding**
  *(Completed in PR `#205`)*
  - Extract material constants, defaults, and row clamping from the 985-line
    `internal/assembler/property/color.go` into `internal/assembler/property/material.go` (resolving
    the `TODO` in `internal/assembler/property/color.go`), and fix property-gradient differentiation
    when tail-forwarding an undestructured multi-return call (`return fn(...);`, currently worked
    around in `stdlib/material/coat/weathering/weathering.gsl`).

- [x] **S14. Eliminate Redundant Public/Internal API Aliases & Pass-Through Wrappers**
  - Consolidate duplicated type/const aliases (`type X = internalpkg.X`) and thin 1-to-1
    pass-through wrapper functions so each public SDK type and function has a single canonical
    definition without redundant `internal` mirror packages:
    - `parser/parser.go`: `type Result = parser2.Result` (`parser/internal/parser2`).
    - `eval/eval.go` & `eval/types.go`: 7 type aliases (`Evaluator`, `AssetFetcher`, `BoundsResult`,
      `CertifyResult`, `ExtremumResult`, `SurfaceSample`, `VolumeBounds`), 3 const aliases
      (`ReasonBudget`, `ReasonPool`, `ReasonTolerance`), and 4 pass-through functions (`New`,
      `SliderRanges`, `TopLevelNames`, `TopLevelReturnExprs`) wrapping `internal/gsleval`; 5 type
      aliases (`LitView`, `LitOptions`, `LitCamera`, `LitSimple`, `LitLinear`, chained through
      `internal/fidget/lib` to `internal/fidget/internal/mesh`) and 17 pass-through functions
      (`EvalGrad`, `EvalGradGroups`, `EvalInterval`, `EvalIntervalParams`, `EvalIntervalParamBoxes`,
      `Render`, `RenderFramed`, `RenderLit`, `RenderLitLinear`, `RenderLitSized`,
      `RenderLitSizedView`, `RenderLitSizedViewRadiance`, `ComposeSheet`, `ViewPresetNames`,
      `ParseView`, `ParseViews`, `ParseVec3`) wrapping `internal/fidget/lib`; and 12 type aliases
      (`GradSample`, `GradGroup`, `IntervalSample`, `EvalAssetsRequest`, `EvalAssetsResponse`,
      `ImportSlotRef`, `MeshOraclePayload`, `VdbOraclePayload`, `AssetDigest`, `MapRangeDigest`,
      `RenderGlslResponse`, `RenderInput`) wrapping `internal/fidget` (plus
      `type Option = assembler.Option`).
    - `eval/joints/joints.go`: 7 type aliases (`Joint`, `Claim`, `Verdict`, `Prover`, `ClaimResult`,
      `JointReport`, `Report`) and 6 pass-through functions (`Find`, `Others`, `Claims`,
      `RegionExprs`, `Region`, `Run`) mirroring `internal/gsleval/joints` 1-for-1.
    - `backend/mesh/emit.go`: 3 type aliases (`MeshSdfOracle`, `VdbOracle`, `BakedSpinodoid`,
      re-pointed to canonical `meshasset` / `spinodoid` types and marked `Deprecated` for removal in
      `0.2.0`) and 6 pass-through functions (`BakeSpinodoids`, `RegisterMeshOracle`,
      `RegisterVdbOracle`, `BakeAndExtractVdbWithProgress`, `ExtractVdbDenseBytes`,
      `ExtractVdbLevelSet`) wrapping `internal/fidget/lib` (and `internal/fidget/internal/convert`).
    - `backend/tape/emit.go`: 3 type aliases (`MeshSdfOracle`, `VdbOracle`, `SpinodoidOracle`,
      re-pointed to canonical `meshasset` / `spinodoid` types and marked `Deprecated` for removal in
      `0.2.0`) and 2 pass-through functions (`GenerateTapeWithSpinodoids`,
      `GenerateTapeWithAppearanceAndSpinodoids`) wrapping `internal/fidget/lib` (duplicating
      `MeshSdfOracle` and `VdbOracle` with `backend/mesh`).
    - `backend/audio/emit.go`: 2 pass-through functions (`AudioToJs`, `ExtractAudio`) wrapping
      `backend/audio/internal/lib`.
    - `cmd/{compile,fix,gsl}/main.go`: exported `Run` pass-through functions wrapping
      `cmd/*/internal/cli.Run`.
    - Inverted internal-equals-public and internal-to-internal shims: `internal/slider/slider.go`
      (`Extract`, `Lifted` delegating to `assembler/slider`), `internal/ui/ui.go` (`Extract`,
      `ExtractWithOperands` delegating to `assembler/ui`), `internal/source` (`type Manager`
      duplicating `assembler/source.Manager` and `var ErrPkgNotFound = pubsource.ErrPkgNotFound`),
      and `backend/internal/common/build.go` (`Builder`, `Delegate`, `Scope`, `Expression` aliasing
      `internal/build`).

- [x] **S16. Tighten `.color` Property Validation & Docs to Strictly 3-Element RGB (`vec3`)**
  - Tighten `validateColorProperty` in `internal/assembler/propval/validate.go` (and unit tests in
    `internal/assembler/propval/validate_test.go`) to require `len(vals) == 3` rather than allowing
    stale 4-element `[r, g, b, a]` vectors that fail downstream in `internal/assembler/property`,
    `backend/wgsl`, and `internal/fidget`, and remove `[r, g, b, a]` from `name.color` in
    `doc/gsl_lang_spec_current.md` and `doc/gsl_lang_spec_future.md`.

- [x] **S20. Add `Diagnostics` to `parser.Result` & Warn on Legacy Screen Size Comments**
  - Add `Diagnostics []program.Diagnostic` to `parser.Result` (`parser/parser.go`) and propagate
    parser diagnostics from `parser/internal/parser2` through `parser.ParsePackage` and
    `assembler.Assemble` (`assembler/assemble.go`, alongside existing `Diagnostics`).
  - When `parser/internal/parser2/legacy_scene.go` (`fromLegacyComments`) parses legacy
    `// Scene Size:` / `// Scene Grid:` header comments into a `@screen` annotation (`*program.Scene`),
    emit a `program.SeverityWarning` diagnostic at the legacy comment location advising the user to
    use `@screen` instead and run `gsl fix` to update the source (supporting `S2`).

- [x] **S21. Display Compiler & Parser Warnings in the Example Viewer When the Code Panel Is Open**
  - Surface `SeverityWarning` diagnostics from `internal/compile` (`compile.Response`) into
    `examples/viewer/` (`examples/viewer/main.js` and `examples/viewer/editor/editor.js` via
    `setEditorDiagnostics` and a code-panel warning banner/gutter) so warnings are visible when the
    code editor panel is open without blocking rendering.

- [x] **S22. Warn on Unnecessary `import . "omega"` & Remove via `gsl fix`**
  - Emit a `program.SeverityWarning` diagnostic when `import . "omega"` is encountered, advising
    that it is unnecessary because `builtin` is implicitly imported.
  - Update `gsl fix` (`cmd/fix`) to automatically remove `import . "omega"` from GSL sources.

- [x] **S23. Error on `import . "omega"` & Remove Internal Support**
  - Promote the `import . "omega"` warning from `S22` to a compile-time error.
  - Remove internal support and shims for `import . "omega"` in the parser and assembler.

- [x] **S31. Review `@deprecated` Representation in `program/program.proto` (`omega-core#234`)**
  - Removed `message` and `paramCount` from `program.Annotation` and added `string deprecated = 5`
    directly on `program.Function`, updating the parser, scope builder, cloner, stdlib `.pb`
    packages, and O(1) linker deprecation checks.

- [x] **M3. Phased Retirement of Viewport Manipulator Built-ins (`uiPoint`, `uiTransform`,
  `uiSpline`, `uiDirection`, `uiColor`)**
  - Stored UI control annotations natively on `program.Parameter.uiControl` and
    `program.Operand.uiControl`, removed synthetic `ui*` lowering, added `gsl fix -uicontrol`,
    updated `examples/viewer/panels/mesh-import.js`, and retired direct `ui*` calls with a parse
    error suggesting `@...` and `gsl fix`.

- [x] **S30. Eliminate Hardcoded System Library Names & Tighten Auto-Import Resolution**
  - Updated `program.UpdateImports` to respect explicit import prefixes, package declarations,
    function parameters, local variables, nested functions, and explicit dot-imports; updated
    `internal/link` to reject bare undefined stdlib prefixes and convert swizzle accesses on
    shadowing variables; gated `internal/types` lazy package lookup on `gsllibs.PathForPrefix`;
    and replaced `gsllibs.All()` in `eval.isAutoImportable` with O(1) `gsllibs.PathForPrefix`.

- [x] **S7. Make `program.Program` Self-Contained & Remove `program.GetImportFunc` / Global Fallback**
  - Removed the global `stdPackage(path)` fallback from `(*program.Program).GetImport` and deleted
    `program.GetImportFunc`, updating `program/refs`, `assembler/*`, `internal/eval`,
    `internal/meshfold`, `internal/assembler/{property,propval,warpfold}`, `backend/wgsl`,
    `tool/materialswatch`, and synthetic test fixtures to resolve imports directly from
    `prog.Dependencies`.
