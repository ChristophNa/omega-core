package main

import (
	"testing"
	"time"
)

func TestParseCertifiedMDCTimings(t *testing.T) {
	stderr := `
2026/12/29 18:00:00 certified-mdc phase 1 done in 1.25s
2026/12/29 18:00:05 certified-mdc phase 2 done in 4.5s
2026/12/29 18:00:05 certified-mdc phase 3 done in 12ms
2026/12/29 18:00:06 certified-mdc phase 1 done in 620ms
2026/12/29 18:00:08 certified-mdc phase 2 done in 2.1s
2026/12/29 18:00:08 certified-mdc phase 3 done in 5ms
`
	got := parseCertifiedMDCTimings(stderr)
	if len(got) != 2 {
		t.Fatalf("got %d body timings, want 2: %+v", len(got), got)
	}
	if !got[0].hasS12 || !got[0].hasS3 || got[0].stage12 != 1250*time.Millisecond || got[0].stage3 != 4500*time.Millisecond || got[0].stl != 12*time.Millisecond {
		t.Fatalf("body 0 timing mismatch: %+v", got[0])
	}
	if !got[1].hasS12 || !got[1].hasS3 || got[1].stage12 != 620*time.Millisecond || got[1].stage3 != 2100*time.Millisecond || got[1].stl != 5*time.Millisecond {
		t.Fatalf("body 1 timing mismatch: %+v", got[1])
	}
}

func TestResolveTargets_CorpusAndExplicit(t *testing.T) {
	// Default (no args, no -corpus) selects full engineering corpus.
	all, err := resolveTargets("", nil, 6, false, "", false)
	if err != nil {
		t.Fatalf("resolveTargets default: %v", err)
	}
	if len(all) != 19 {
		t.Fatalf("got %d corpus targets, want 19", len(all))
	}

	// Named subset preserves canonical depth unless explicitly overridden.
	sub, err := resolveTargets("conrod,tilted_wedge_60", nil, 8, false, "", false)
	if err != nil {
		t.Fatalf("resolveTargets subset: %v", err)
	}
	if len(sub) != 2 || sub[0].subdivision != 7 || sub[1].subdivision != 5 {
		t.Fatalf("expected canonical depths 7 and 5, got %+v", sub)
	}

	// Explicit -subdivision overrides corpus depth.
	ov, err := resolveTargets("conrod", nil, 6, true, "", false)
	if err != nil {
		t.Fatalf("resolveTargets override: %v", err)
	}
	if len(ov) != 1 || ov[0].subdivision != 6 {
		t.Fatalf("expected overridden depth 6, got %+v", ov)
	}

	// Unknown corpus entry returns an error.
	if _, err := resolveTargets("does_not_exist", nil, 6, false, "", false); err == nil {
		t.Fatalf("expected error for unknown corpus name")
	}
}
