export function computeShipping(weight: number): number {
    if (weight <= 0) {
        return 0;
    }
    return weight * 2 + 5;
}

export function classifyPlan(
    users: number,
    annual: boolean,
    enterprise: boolean,
    region: string,
): string {
    if (users <= 0) {
        return "invalid";
    }
    if (enterprise && annual) {
        return "enterprise-annual";
    }
    switch (region) {
        case "us":
            return "us-standard";
        case "eu":
            return "eu-standard";
        case "apac":
            return "apac-standard";
        default:
            return "global-standard";
    }
}

function tierDiscount(tier: number): number {
    switch (tier) {
        case 0:
            return 0;
        case 1:
            return 5;
        case 2:
            return 10;
        default:
            return 15;
    }
}

function rushFee(amount: number, rush: boolean): number {
    if (rush && amount < 100) {
        return 12;
    }
    if (rush) {
        return 6;
    }
    return 0;
}

// Public facade backed by non-exported helpers with 6 combined branches (complexity 7).
export function evaluateQuote(amount: number, tier: number, rush: boolean): number {
    return amount - tierDiscount(tier) + rushFee(amount, rush);
}

export class Invoice {
    private amount: number;

    // Non-trivial clamping constructor used as shared setup across 3 other methods.
    constructor(amount: number) {
        if (amount > 0) {
            this.amount = amount;
        } else {
            this.amount = 0;
        }
    }

    public getAmount(): number {
        return this.amount;
    }

    public applyTax(rate: number): void {
        if (rate > 0) {
            this.amount += this.amount * rate;
        }
    }

    public applyCredit(credit: number): void {
        if (credit > 0 && credit <= this.amount) {
            this.amount -= credit;
        }
    }

    public applyLateFee(fee: number): void {
        if (fee > 0) {
            this.amount += fee;
        }
    }
}
