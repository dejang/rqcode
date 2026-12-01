import { computeDiscount } from "../pricing";

// Neutrally named cross-file helper that DOES assert (defeats name heuristics).
export function runPricingFlow(price: number, percent: number, expected: number): void {
    expect(computeDiscount(price, percent)).toBe(expected);
}

// Misleadingly named cross-file helper with NO assertion.
export function verifyDiscount(price: number): number {
    return computeDiscount(price, 10);
}

export function setupOnly(price: number): number {
    return computeDiscount(price, 10);
}
