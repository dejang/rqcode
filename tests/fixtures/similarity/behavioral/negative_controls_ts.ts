export enum Status {
    Active = "active",
    Inactive = "inactive",
}

export function statusCode(status: Status): number {
    return status === Status.Active ? 10 : 20;
}

export function discountRate(pct: number): number {
    if (pct > 50) {
        return 30;
    }
    return 10;
}

export function routeRole(role: string): number {
    switch (role) {
        case "admin": return 30;
        case "guest": return 20;
        default: return 10;
    }
}

export function isEven(n: number): boolean {
    return n % 2 === 0;
}

export function lookupEven(n: number): number | null {
    return n % 2 === 0 ? n : null;
}

export function computeStep(n: number): number {
    return n + 5;
}

export function parsePort(n: number): number {
    if (n % 2 === 0) {
        throw new Error("reserved");
    }
    return n * 2;
}
