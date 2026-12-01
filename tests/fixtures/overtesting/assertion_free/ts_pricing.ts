export function computeDiscount(price: number, percent: number): number {
    if (price < 0) {
        throw new Error("negative price");
    }
    return price - (price * percent) / 100;
}

export function isEligible(price: number): boolean {
    return price >= 50;
}
