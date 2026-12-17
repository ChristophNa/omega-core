package property

import "github.com/Gradient-Control-Laboratories/omega-core/program"

// materialProperty is the declaration-property name that authors a shape's
// surface material: `name.material = material.chrome;`, a list of materialRows
// vec4 rows. Row 0 is [roughness, metallic, ior, reserved], row 1 is
// [emissive r, g, b, strength] (sRGB like color), row 2 is [transmission,
// absorptionDistance, displacement, reserved], and row 3 is [lay x, y, z,
// anisotropy]. Independent of color: a shape may carry either, both, or
// neither, and each is blended and inherited across booleans on its own.
const materialProperty = "material"

// materialRows is the number of vec4 rows in a material record. Rows are
// appended, never reordered, so a document built with the material library's
// constructors keeps working when a row is added.
const materialRows = 4

// materialUnbounded is the finite stand-in for "no upper bound" in a row
// clamp, so one vec4 clamp covers a row that mixes [0,1] channels with open
// ones (ior, emissive strength, displacement in mm).
const materialUnbounded = 1e4

var materialSpec = fieldSpec{
	name:         materialProperty,
	rows:         materialRows,
	fallback:     materialDefault,
	clampRow:     clampMaterialRow,
	constantRows: materialConstantRows,
}

// materialConstantRows returns the rows known to be constant across pkg so the
// resolver skips blending them. When pkg never calls material.withLay, the lay
// row is identically zero everywhere.
func materialConstantRows(pkg *program.Package, prog *program.Program) map[int]*program.Operand {
	if !usesCall(pkg, prog, layFunction) {
		return map[int]*program.Operand{materialLayRow: vec4Literal(0, 0, 0, 0)}
	}
	return nil
}

// materialDefault is the record a shape has when it authors no material:
// roughness 0.5, not metallic, ior 1.5, no emission, opaque, undisplaced, no
// lay. The viewer and the material library (material.standard) carry the same
// values.
func materialDefault() *program.Operand {
	return nary(program.Operation_COLLECT,
		vec4Literal(0.5, 0, 1.5, 0),
		vec4Literal(0, 0, 0, 0),
		vec4Literal(0, 0, 0, 0),
		vec4Literal(0, 0, 0, 0))
}

// clampMaterialRow bounds one blended row: roughness/metallic/transmission and
// emissive rgb to [0,1]; ior to >= 1 (a lower ior gives a nonphysical F0);
// emissive strength and absorption distance to >= 0; displacement signed; the
// lay's direction free and its anisotropy to [0,1].
func clampMaterialRow(row int, v *program.Operand) *program.Operand {
	u := materialUnbounded
	switch row {
	case 0:
		return call("clamp", v, vec4Literal(0, 0, 1, 0), vec4Literal(1, 1, u, u))
	case 1:
		return call("clamp", v, vec4Literal(0, 0, 0, 0), vec4Literal(1, 1, 1, u))
	case 2:
		return call("clamp", v, vec4Literal(0, 0, -u, 0), vec4Literal(1, u, u, u))
	default:
		return call("clamp", v, vec4Literal(-u, -u, -u, 0), vec4Literal(u, u, u, 1))
	}
}

func vec4Literal(a, b, c, d float64) *program.Operand {
	return nary(program.Operation_COLLECT, num(a), num(b), num(c), num(d))
}

// MaterialFields is ColorFields for the material property: for each return of
// pkg, the field of p whose value is the shape's material record (a list of
// materialRows vec4 rows), or nil for a return that references no shape with a
// material (the renderer uses its default). Blended row by row with the same
// ∂D/∂dᵢ weights, over the material units — independent of the color units.
func MaterialFields(pkg *program.Package, prog *program.Program) ([]*program.Operand, error) {
	return propertyFields(pkg, prog, materialSpec)
}
