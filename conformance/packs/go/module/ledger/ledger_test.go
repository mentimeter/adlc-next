package ledger

import "testing"

func TestCredit(t *testing.T) {
	if Credit(0) != 0 {
		t.Fatal("a refund of nothing credits nothing")
	}
}
