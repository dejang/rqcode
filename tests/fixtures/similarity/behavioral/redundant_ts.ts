export class Order {
    constructor(private readonly total: number) {}

    applyDiscount(pct: number): number {
        if (pct > 50) {
            return 10000;
        }
        return this.total - Math.floor((this.total * pct) / 100);
    }
}

export function normalizeSlug(raw: string): string {
    return raw.trim().toLowerCase().replace(" ", "-");
}
