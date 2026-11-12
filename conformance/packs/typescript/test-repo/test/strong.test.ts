import assert from 'node:assert/strict';
import test from 'node:test';
import { shippingFee, needsSignature } from '../src/shipping.ts';

test('shipping boundaries and express multiplier', () => {
  for (const [weight, standard, express] of [
    [0, 500, 1000], [1, 500, 1000], [2, 500, 1000],
    [3, 800, 1600], [30, 800, 1600], [31, 9900, 9900],
  ]) {
    assert.equal(shippingFee(weight, false), standard);
    assert.equal(shippingFee(weight, true), express);
  }
});

test('signature boundary and trusted receiver', () => {
  for (const value of [0, 19999, 20000, 20001]) {
    assert.equal(needsSignature(value, false), value >= 20000);
    assert.equal(needsSignature(value, true), false);
  }
});
