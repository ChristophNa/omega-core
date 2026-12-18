package program

import (
	"testing"

	"google.golang.org/protobuf/proto"
)

func TestGetImportAndGetStdPackage_Standalone(t *testing.T) {
	depPkg := &Package{Path: "dep_test"}
	prog := &Program{
		Dependencies: []*Package{depPkg},
	}

	// 1. Explicit program dependency resolves directly.
	pkg, err := prog.GetImport("dep_test")
	if err != nil {
		t.Fatalf("unexpected error resolving dependency: %v", err)
	}
	if pkg != depPkg {
		t.Errorf("expected depPkg pointer, got %v", pkg)
	}

	// 2. GetImport does not fall back globally to stdlib packages absent from Dependencies.
	if _, err := prog.GetImport("vector"); err == nil {
		t.Fatal("expected error resolving \"vector\" when not present in Dependencies, got nil")
	}

	// 3. GetStdPackage returns independent clones so caller mutations never leak.
	clone1 := GetStdPackage("vector")
	if clone1 == nil || len(clone1.Files) == 0 {
		t.Fatalf("GetStdPackage(\"vector\") returned %v", clone1)
	}
	snapshot := proto.Clone(clone1).(*Package)
	clone1.Files = nil

	clone2 := GetStdPackage("vector")
	if !proto.Equal(clone2, snapshot) {
		t.Fatal("mutating first GetStdPackage clone affected subsequent GetStdPackage call")
	}

	// 4. Adding a stdlib package to Dependencies makes it resolvable via GetImport.
	clone2.Path = "vector"
	prog.Dependencies = append(prog.Dependencies, clone2)
	gotVec, err := prog.GetImport("vector")
	if err != nil {
		t.Fatalf("unexpected error resolving \"vector\" after adding to Dependencies: %v", err)
	}
	if gotVec != clone2 {
		t.Errorf("expected clone2 pointer, got %v", gotVec)
	}

	// 5. Unknown package returns nil / error.
	if got := GetStdPackage("missing"); got != nil {
		t.Errorf("GetStdPackage(\"missing\") = %v, want nil", got)
	}
	if _, err := prog.GetImport("missing"); err == nil {
		t.Error("expected error resolving missing package, got nil")
	}
}
