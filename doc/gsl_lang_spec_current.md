# GSL v1: Compiler Notes

**The language is documented by `gsl skill`.** Its text is generated from
[program/preamble](../program/preamble) (`GSLDescription`, the built-in and primitive descriptions, the
pitfalls) and from the standard library's `///` comments, and the documentation test builds every example
in it. Read that for syntax, semantics and the library. `gsl skill` prints the index, `gsl skill NAME` one
package, group or member, and `gsl skill --grep TEXT` searches.

This file keeps what that description leaves out on purpose: how the compiler parses, types and lowers the
language. [compiler-arch.md](./compiler-arch.md) gives the pass order;
[gsl_lang_spec_future.md](./gsl_lang_spec_future.md) designs what is not built yet.

## Targets

- **WGSL**, for the WebGPU preview in a browser.
- **Fidget trees and tapes**, for meshing, export and the CPU evaluators (the Rust Fidget JIT and
  Manifold kernels behind cgo).
- **Web Audio JavaScript**, for a document's `audio(...)` return (below).

## Grammar

GSL is parsed with `participle/v2` ([parser/internal/parser2](../parser/internal/parser2)). The AST
structures amount to this grammar:

```ebnf
TopLevel           = ( SceneDirective DurationDirective? | DurationDirective SceneDirective? )?
                     CaptionDirective* Import* MeshImport* StepImport* WarpImport*
                     ( Declaration | CaptionDirective )*
                     ( "return" Expression ( "," Expression )* ","? ";" )?
SceneDirective     = "@scene" "(" Number ( "," Number )? ")"
DurationDirective  = "@duration" "(" Number ")"
CaptionDirective   = "@caption" "(" String "," Number "," Number ( "," Number )? ")"
Import             = "import" ( Ident | "." )? String ";"
MeshImport         = "importMesh" Int String ";"
StepImport         = "importStep" Int String ";"
WarpImport         = "importWarp" Int String ";"

Declaration        = Annotation* ( NamedFunction | PropertyAssignment | Assignment )
Annotation         = "@" Ident ( "(" ( Expression ( "," Expression )* ","? )? ")" )?

NamedFunction      = FunctionName Parameters Declaration*
                     "return" Expression ( "," Expression )* ","? ";" "}"
AnonFunction       = Parameters Declaration* "return" Expression ( "," Expression )* ","? ";" "}"
Parameters         = "(" ( ParameterDecl ( "," ParameterDecl )* ","? )? ")" "{"
ParameterDecl      = Annotation? Ident

Assignment         = VarNames "=" Expression ";"
PropertyAssignment = Ident "." Ident "=" Expression ";"
VarNames           = Ident ( "," Ident )* ","?

Expression         = LogicOr Ternary?
Ternary            = "?" Expression ( ":" Expression )? ( ":" Expression )?

LogicOr            = LogicAnd ( "||" LogicAnd )*
LogicAnd           = Equality ( "&&" Equality )*
Equality           = Comparison ( ( "==" | "!=" ) Comparison )?
Comparison         = Terms ( ( ">=" | ">" | "<=>" | "<=" | "<" ) Terms )?

Terms              = Term ( ( "+" | "-" ) Term )*
Term               = Factor ( ( "*" | "/" | "%" ) Factor )*

Factor             = "!"? "-"? Value Modifier*
Modifier           = "." Ident Arguments? | "[" Expression "]"

Value              = ImportRef | Number | FunctionCall | QualifiedRef | Reference | AnonCall
                   | SubExpression | Collection | String | AnnotatedExpr

AnnotatedExpr      = Annotation Expression
ImportRef          = ( "importStep" | "importMesh" | "importWarp" ) String
Number             = Float | Int
QualifiedRef       = Ident "." Ident
FunctionCall       = ( Ident "." )? Ident "(" ( Expression ( "," Expression )* ","? )? ")"
Reference          = Ident
AnonCall           = AnonFunction Arguments?
Arguments          = "(" ( Expression ( "," Expression )* ","? )? ")"
SubExpression      = "(" Expression ")"
Collection         = "[" ( Expression ( "," Expression )* ","? )? "]"
String             = StringLiteral
```

- Every comma-separated list takes an optional trailing comma.
- The parser counts expression depth and fails at 128 ([internal/scope](../internal/scope)).
- The grammar is right-associative for nested ternaries (`a ? b : c ? d : e`); the AST builder rotates the
  branches into place (`fixTernaryAssociativity`).
- There is no unary `+`, and assignment is a statement, not an operator.
- The parser desugars a few forms: `min(list)` and `max(list)` become `builtin.unionSharp` and
  `builtin.intersectSharp`; `atan(y, x)` becomes `Operation_ATAN2`.

## Annotations

The parser handles an annotation in one of four ways: it attaches slider metadata (`@range`), it
attaches a `UIControl` hint directly to an `Operand` or `Parameter` (`@point`, `@direction`,
`@color`, `@transform`, `@spline`, `@frame`), it stores deprecation guidance directly on
`Function.deprecated` (`@deprecated`), or it attaches a `Surface` catalog tag directly to
`Function.surface` or `Assignment.surface` (`@material`, `@finish`, `@surface`). No annotation
changes what a program computes.

- `@point e`, `@direction e`, `@direction(anchor) e`, `@color e`, and `@transform e` attach a
  `UIControl` (`kind`, `start`/`end`, and optional `anchor` operand) directly to the annotated
  `Operand`. Legacy `uiPoint(...)`, `uiDirection(...)`, `uiColor(...)`, `uiTransform(...)`, and
  `uiSpline(...)` function calls are removed (parse error advising `@...` and `gsl fix`).
- `@spline path = e;` attaches `UI_CONTROL_SPLINE` to `e`. On a list literal, elements that are
  not plain references and do not already carry a `UIControl` are promoted to `UI_CONTROL_TRANSFORM`.
- UI extraction (`assembler.WithExtractUI`) inspects `Operand.uiControl` directly; `op.Start`..`op.End`
  is the editable value span while `op.UiControl.Start`..`op.UiControl.End` is the directive span.
  Backends evaluate the `Operand` directly without unwrapping any synthetic calls.
- `@material`, `@finish`, and `@surface` attach a `Surface` (`kind`: `SURFACE_MATERIAL`,
  `SURFACE_FINISH`, or `SURFACE_PRESET`, plus `start`/`end`) directly to the annotated `Function`
  overload (`Function.surface`) or top-level constant (`Assignment.surface`, `@finish` only).
  `@material` on a constant is rejected at parse time (directing authors to `@finish`). They never
  change what the declaration compiles to.
- `@deprecated("use ...")` on a function declaration stores its string-literal message directly in
  `Function.deprecated` on that specific overload, so an overload can be retired while the rest of
  the name stays. The linker reports a warning at each call of the marked overload that a document
  makes into another package: `domain.rotateXY is deprecated: use ...`. Calls inside libraries are
  not reported, and the function compiles as it would unannotated.

## Types

`types.Analyze` ([internal/types](../internal/types)) gives every expression, variable and parameter a
`program.Type`. It types a function at each call, from that call's argument types; recursion is caught
here.

- Vectors of 2 to 4 components map to WGSL `vec2` to `vec4`. Longer lists are unrolled into scalars or
  arrays, with swizzles limited to `x` through `w`. Arithmetic broadcasts a vector over a list of
  vectors of the same width.
- Matrices of up to 4 by 4 map to WGSL `matCxR`; larger ones are unrolled.
- `internal/lower` turns `+ - * /` and unary minus on vectors and matrices into calls to the `vector` and
  `matrix` helpers, and unrolls `map` and `reduce` over lists of known length.
- Three passes specialize functions before lowering. `internal/assembler/listlen`, ahead of the closure
  pass, builds `list(n)` and `list(n, fn)`, cloning a function per constant length it is called with.
  `internal/assembler/listsize`, after typing, clones a function whose fold carries a matrix and indexes
  it by the element index, per list size, so the fold unrolls with constant indices.
  `internal/assembler/constspec` specializes function calls on constant arguments so compile-time
  branches and bounds fold cleanly.

## Properties and Return Streams

`property.LowerReturnProperties` ([internal/assembler/property](../internal/assembler/property)) lowers
geometry return properties into parallel return streams on `program.Program`:

- `ColorReturns` and `MaterialReturns` carry `.color` and `.material` per geometry return.
- `DisplacedReturns` carries surface displacement from material builds (`buildScale()`) and relief
  (`displacementScale()`).
- `ToleranceReturns` carries `.tolerance` working-tolerance intervals propagated via first-order
  derivatives; `assembler.WithConditionDerivatives` preserves return derivatives across expansion
  for condition-aware evaluation queries.

## Audio

[assembler/returns.go](../assembler/returns.go) moves a trailing `audio(...)` top-level return out of the
geometry returns into `Result.AudioReturns`; geometry may be empty when audio is the only return.
`backend/audio` (`audio.AudioToJs`) compiles that variation program
(`assembler/variation.Program`) into mono or stereo Web Audio JavaScript.

## Meshes and Tables

- `bvhSdf(index)` is the exact signed distance to an imported mesh, from a bounding-volume hierarchy over
  its triangles, signed by the generalized winding number.
- `vdbSdf(index[, voxelDivisor[, halfBandVoxels]])` samples a pre-baked OpenVDB narrow-band level set.
  `voxelDivisor`, a positive integer literal with default 256, sets the resolution along the mesh's
  longest box axis. `halfBandVoxels`, a positive literal with default 3, sets the band.
- `bvhSdfGradient(index)` and `vdbSdfGradient(index[, ...])` take their field's arguments and
  return its gradient at `p`: for `bvhSdf` the exact unit vector from the nearest point on the
  mesh, for `vdbSdf` a central difference of the level set. They are what the mesh fields
  differentiate to: `.dp` and `.d(var)` take the chain rule through a `remap` that places the
  mesh, and a mesh nothing moves has a zero `.d(var)`. The gradient's own derivative, which an
  exact blend over a mesh needs, is a central difference along the tangent with a step
  proportional to the distance to the mesh.
- `noiseHash3(coord)` reads a pre-baked 64³ noise tile with supercell folding.
- The spinodoid builtins key a kernel table baked at compile time. A graded table is baked over the call's
  `box`; a stationary one repeats.
