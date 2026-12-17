package wgsl

import (
	"github.com/Gradient-Control-Laboratories/omega-core/internal/fidget"
)

// Validate parses and validates a complete standalone WGSL module with naga on CPU.
func Validate(wgslSrc string) error {
	return fidget.ValidateWGSL(wgslSrc)
}

// ValidateFragment wraps a GSL-compiled WGSL fragment (defining sdShape) with the
// standard host declarations via Host and validates the resulting module with naga
// on CPU.
func ValidateFragment(fragment string) error {
	mod, err := Host(&Result{WGSL: fragment}, 1.0)
	if err != nil {
		return err
	}
	return Validate(mod.WGSL)
}
