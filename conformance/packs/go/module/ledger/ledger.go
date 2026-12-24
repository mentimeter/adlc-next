package ledger

import "example.test/shop/billing"

// Credit returns the credit that a refund adds to an account.
func Credit(amount int) int {
	return billing.Refund(amount)
}
