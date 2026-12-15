package assembler

import (
	"runtime"
	"testing"
	"time"

	"github.com/Gradient-Control-Laboratories/omega-core/internal/source"
)

// An uncoloured ellipsoid unioned with two coloured (or two material) spheres:
// the union's field is differentiated through the ellipsoid's quadricDistance,
// whose Newton steps each read the last one several times. Walked as a tree,
// that shared graph grew past 2 GB in about a second, in the property pass and
// then in the linker after it. Each case must assemble, and is stopped before
// it can take the machine with it.
func TestAssemble_SharedPropertyFieldStaysSmall(t *testing.T) {
	cases := []struct{ name, source string }{
		{"colours", `a = ellipsoid([0, 0, 0], [3, 2.5, 2.6]);
b = sphere([3, 0, 0], 0.5);
b.color = [1, 0, 0];
c = sphere([-3, 0, 0], 0.5);
c.color = [0, 0, 1];
return unionSharp([a, b, c]);
`},
		{"materials", `a = ellipsoid([0, 0, 0], [3, 2.5, 2.6]);
b = sphere([3, 0, 0], 0.5);
b.material = material.standard;
c = sphere([-3, 0, 0], 0.5);
c.material = material.shinyPlastic;
return unionSharp([a, b, c]);
`},
	}
	const maxHeap = 1 << 30
	const deadline = 30 * time.Second
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			done := make(chan error, 1)
			go func() {
				_, err := Assemble([]string{c.source}, SourceManager(&source.MockManager{}), ExtractUI())
				done <- err
			}()
			tick := time.NewTicker(10 * time.Millisecond)
			defer tick.Stop()
			timeout := time.After(deadline)
			var ms runtime.MemStats
			for {
				select {
				case err := <-done:
					if err != nil {
						t.Fatalf("Assemble failed: %v", err)
					}
					return
				case <-timeout:
					t.Fatalf("Assemble did not finish in %v", deadline)
				case <-tick.C:
					runtime.ReadMemStats(&ms)
					if ms.HeapAlloc > maxHeap {
						// Assemble cannot be cancelled; stop the binary before
						// it takes the machine.
						panic("Assemble's heap passed 1 GiB")
					}
				}
			}
		})
	}
}
