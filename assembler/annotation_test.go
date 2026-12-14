package assembler

import (
	"strings"
	"testing"
)

func TestAssembleAcceptsMaterialFunction(t *testing.T) {
	// A @material function returning (record, color) assembles cleanly and
	// compiles identically to an unannotated function.
	src := `
@material brass() {
  return material.make(0.3, 1, 1.5), [0.95, 0.90, 0.69];
}

boltMat, boltColor = brass();
bolt = sphere(3);
bolt.material = boltMat;
bolt.color = boltColor;
return bolt;
`
	if _, err := Assemble([]string{src}); err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
}

func TestUnusedMaterialIsValidatedBeforeDeadcode(t *testing.T) {
	// Even when a @material function is never called (and will be eliminated by
	// deadcode), ValidateReturns still checks its return pair before deadcode.
	src := `
@material brass() {
  return material.make(0.3, 1, 1.5);
}
return sphere(3);
`
	_, err := Assemble([]string{src})
	if err == nil {
		t.Fatalf("expected a wrong-arity error on unused @material, got nil")
	}
	if !strings.Contains(err.Error(), "want 2") {
		t.Fatalf("expected the error to ask for two returns, got: %v", err)
	}
}

func TestAssembleRejectsMaterialConstant(t *testing.T) {
	// The assembler is where the pair contract is enforced, so it holds for
	// documents and libraries alike: a constant can carry the record or the
	// colour, never both.
	src := `
@material brass = material.make(0.3, 1, 1.5);
brassColor = [0.95, 0.90, 0.69];
return sphere(3);
`
	_, err := Assemble([]string{src})
	if err == nil {
		t.Fatalf("expected a constant-is-not-a-material error, got nil")
	}
	if !strings.Contains(err.Error(), "is a constant") {
		t.Fatalf("expected the error to say the symbol is a constant, got: %v", err)
	}
}

func TestAssembleRejectsMaterialReturningOneValue(t *testing.T) {
	// The shape half of the contract, through the whole pipeline: the check
	// runs after type analysis, so this is where it is reachable.
	src := `
@material brass() {
  return material.make(0.3, 1, 1.5);
}
bolt = sphere(3);
bolt.material = brass();
return bolt;
`
	_, err := Assemble([]string{src})
	if err == nil {
		t.Fatalf("expected a wrong-arity error, got nil")
	}
	if !strings.Contains(err.Error(), "want 2") {
		t.Fatalf("expected the error to ask for two returns, got: %v", err)
	}
}
