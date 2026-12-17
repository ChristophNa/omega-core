package eval

import "testing"

func TestIsAutoImportable(t *testing.T) {
	tests := []struct {
		lib  string
		want bool
	}{
		{"builtin", false},
		{"matrix", true},
		{"vector", true},
		{"color", true},
		{"lattice/beam", true},
		{"material/bulk/metal", true},
		{"custom/pkg", false},
		{"custom/color", false},
		{"omega", false},
		{"", false},
	}
	for _, tc := range tests {
		if got := isAutoImportable(tc.lib); got != tc.want {
			t.Errorf("isAutoImportable(%q) = %v, want %v", tc.lib, got, tc.want)
		}
	}
}
