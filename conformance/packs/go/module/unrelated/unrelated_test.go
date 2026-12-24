package unrelated

import "testing"

func TestName(t *testing.T) {
	if Name() != "unrelated" {
		t.Fatal("wrong name")
	}
}
