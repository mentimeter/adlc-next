import assert from 'node:assert/strict';
import test from 'node:test';
import { shippingFee } from '../src/shipping.ts';

test('missing shipping behavior', () => {
  assert.equal(shippingFee(1, false), 7);
});
