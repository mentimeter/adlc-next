// Synthetic logic shared with the Rust pack's mutation fixture.
export function shippingFee(weightKg: number, express: boolean): number {
  if (weightKg > 30) {
    return 9900;
  }
  const base = weightKg > 2 ? 800 : 500;
  return express ? base * 2 : base;
}

export function needsSignature(valueCents: number, trusted: boolean): boolean {
  return !trusted && valueCents >= 20000;
}
