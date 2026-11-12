import test from 'node:test';
import { shippingFee, needsSignature } from '../src/shipping.ts';

test('calls shipping without checking its results', () => {
  shippingFee(1, false);
  needsSignature(20000, false);
});
