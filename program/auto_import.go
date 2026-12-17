package program

import (
	"sort"

	gsllibs "github.com/Gradient-Control-Laboratories/omega-core/stdlib"
)

// UpdateImports prepares a GSL package by adding the implicit dot-import of "builtin"
// (unless it is the "builtin" package itself) and auto-importing any referenced standard packages.
func UpdateImports(pkg *Package, importPath string) {
	if pkg == nil {
		return
	}
	if importPath == "builtin" {
		return
	}

	pkgShadows := collectPackageShadows(pkg)

	for _, file := range pkg.Files {
		if file == nil {
			continue
		}
		// Add implicit dot-import of "builtin" if not already present.
		hasBuiltin := false
		hasExplicitDotImport := false
		explicitPaths := make(map[string]bool)
		fileShadows := make(map[string]int, len(pkgShadows))
		for name := range pkgShadows {
			fileShadows[name] = 1
		}
		for _, imp := range file.Imports {
			if imp != nil {
				explicitPaths[imp.Path] = true
				if imp.Prefix == "." {
					if imp.Path == "builtin" {
						hasBuiltin = true
					} else {
						hasExplicitDotImport = true
					}
					if simple := imp.SimpleName(); simple != "" {
						if _, ok := gsllibs.PathForPrefix(simple); ok {
							fileShadows[simple]++
						}
					}
				} else if pref := imp.PrefixOrSimpleName(); pref != "" {
					if _, ok := gsllibs.PathForPrefix(pref); ok {
						fileShadows[pref]++
					}
				}
			}
		}
		if !hasBuiltin {
			implicitImp := NewImport(".", "builtin", &Location{Line: 1, Column: 1}, &Location{Line: 1, Column: 1})
			file.Imports = append([]*Import{implicitImp}, file.Imports...)
		}

		// When a file has an explicit non-builtin dot-import, its exported
		// symbols are not known until dependency collection completes. Defer
		// auto-import for that file to internal/link so dot-imported symbols
		// take precedence over auto-imported standard libraries.
		if hasExplicitDotImport {
			continue
		}

		// Auto-import referenced system packages that are not shadowed by an
		// explicit import prefix, package declaration, or local binding.
		c := &importCollector{
			found:    make(map[string]bool),
			seen:     make(map[*Operand]bool),
			shadowed: fileShadows,
		}
		c.collectFromPackageFile(file)

		var toAdd []string
		for p := range c.found {
			if !explicitPaths[p] {
				toAdd = append(toAdd, p)
			}
		}
		sort.Strings(toAdd)
		for _, p := range toAdd {
			autoImp := NewImport("", p, &Location{Line: 1, Column: 1}, &Location{Line: 1, Column: 1})
			file.Imports = append(file.Imports, autoImp)
		}
	}
}

// collectPackageShadows returns every top-level variable or function name
// declared in pkg that matches a standard library auto-import prefix.
func collectPackageShadows(pkg *Package) map[string]bool {
	var shadows map[string]bool
	record := func(name string) {
		if _, ok := gsllibs.PathForPrefix(name); ok {
			if shadows == nil {
				shadows = make(map[string]bool)
			}
			shadows[name] = true
		}
	}
	for _, file := range pkg.Files {
		if file == nil {
			continue
		}
		for _, assign := range file.Assignments {
			if assign == nil {
				continue
			}
			for _, v := range assign.Variables {
				if v != nil {
					record(v.Name)
				}
			}
		}
		for _, fnType := range file.FnTypes {
			if fnType != nil {
				record(fnType.Name)
			}
		}
	}
	return shadows
}

type importCollector struct {
	found map[string]bool
	// seen records the operands already walked. The optimizer hands us a DAG,
	// not a tree: inlining and common subexpressions leave several parents
	// pointing at one operand. Walking such a node once per path that reaches
	// it costs time exponential in the sharing depth, which on a large
	// document does not finish. A node contributes the same packages however
	// many times it is reached, so visiting it once is equivalent.
	seen map[*Operand]bool
	// shadowed counts active lexical bindings (explicit import prefixes,
	// package declarations, parameters, local variables, nested functions)
	// whose names match a stdlib auto-import prefix.
	shadowed map[string]int
}

func (c *importCollector) recordPrefix(prefix string) {
	if prefix == "" || c.shadowed[prefix] > 0 {
		return
	}
	if pkgPath, ok := gsllibs.PathForPrefix(prefix); ok {
		c.found[pkgPath] = true
	}
}

// visit walks an operand the first time it is reached and skips it after.
func (c *importCollector) visit(op *Operand) {
	if op == nil {
		return
	}
	if c.seen[op] {
		return
	}
	c.seen[op] = true
	_, _ = VisitOperand(op, c)
}

func (c *importCollector) VisitValue(op *Operand, val float64) (any, error) {
	return nil, nil
}

func (c *importCollector) VisitReference(op *Operand, ref *Reference) (any, error) {
	c.recordPrefix(ref.Prefix)
	return nil, nil
}

func (c *importCollector) VisitExpression(op *Operand, expr *Expression) (any, error) {
	if expr.Operation == Operation_ACCESS && len(expr.Operands) > 0 {
		if refOp, ok := expr.Operands[0].T.(*Operand_Reference); ok && refOp.Reference != nil {
			c.recordPrefix(refOp.Reference.Name)
		}
	}
	for _, operand := range expr.Operands {
		c.visit(operand)
	}
	return nil, nil
}

func (c *importCollector) VisitFnCall(op *Operand, fc *FnCall) (any, error) {
	if fc.Reference != nil {
		c.recordPrefix(fc.Reference.Prefix)
	}
	for _, operand := range fc.Arguments {
		c.visit(operand)
	}
	return nil, nil
}

func (c *importCollector) VisitPropRef(op *Operand, ref *PropertyRef) (any, error) {
	if ref.Reference != nil {
		c.recordPrefix(ref.Reference.Prefix)
	}
	return nil, nil
}

func (c *importCollector) collectFromAssignment(assign *Assignment) {
	if assign == nil {
		return
	}
	c.visit(assign.Expression)
	for _, v := range assign.Variables {
		if v != nil {
			for _, prop := range v.Properties {
				if prop != nil {
					c.visit(prop.Expression)
				}
			}
		}
	}
}

func (c *importCollector) collectFromFunction(fn *Function) {
	if fn == nil {
		return
	}
	var pushed []string
	pushShadow := func(name string) {
		if _, ok := gsllibs.PathForPrefix(name); ok {
			c.shadowed[name]++
			pushed = append(pushed, name)
		}
	}
	for _, param := range fn.Parameters {
		if param != nil {
			pushShadow(param.Name)
		}
	}
	for _, assign := range fn.Assignments {
		if assign == nil {
			continue
		}
		for _, v := range assign.Variables {
			if v != nil {
				pushShadow(v.Name)
			}
		}
	}
	for _, fnType := range fn.FnTypes {
		if fnType != nil {
			pushShadow(fnType.Name)
		}
	}
	var prevSeen map[*Operand]bool
	if len(pushed) > 0 {
		prevSeen = c.seen
		c.seen = make(map[*Operand]bool)
		defer func() {
			for _, name := range pushed {
				c.shadowed[name]--
				if c.shadowed[name] == 0 {
					delete(c.shadowed, name)
				}
			}
			c.seen = prevSeen
		}()
	}

	for _, assign := range fn.Assignments {
		c.collectFromAssignment(assign)
	}
	for _, op := range fn.Returns {
		c.visit(op)
	}
	for _, fnType := range fn.FnTypes {
		if fnType != nil {
			for _, group := range fnType.Groups {
				if group != nil {
					for _, childFn := range group.Functions {
						c.collectFromFunction(childFn)
					}
				}
			}
		}
	}
}

func (c *importCollector) collectFromPackageFile(file *PackageFile) {
	if file == nil {
		return
	}
	for _, assign := range file.Assignments {
		c.collectFromAssignment(assign)
	}
	for _, op := range file.Returns {
		c.visit(op)
	}
	for _, op := range file.ColorReturns {
		c.visit(op)
	}
	for _, op := range file.MaterialReturns {
		c.visit(op)
	}
	for _, op := range file.GradientReturns {
		c.visit(op)
	}
	for _, op := range file.DisplacedReturns {
		c.visit(op)
	}
	for _, op := range file.ToleranceReturns {
		c.visit(op)
	}
	for _, fnType := range file.FnTypes {
		if fnType != nil {
			for _, group := range fnType.Groups {
				if group != nil {
					for _, fn := range group.Functions {
						c.collectFromFunction(fn)
					}
				}
			}
		}
	}
}
