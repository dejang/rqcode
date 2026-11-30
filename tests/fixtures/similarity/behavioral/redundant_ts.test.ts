import { Order, normalizeSlug } from "./billing";

function makeOrder(total: number): Order {
    return new Order(total);
}

test("slug style one", () => {
    const out = normalizeSlug("Hello World");
    expect(out).toBe("hello-world");
});

test("discount helper style", () => {
    const order = makeOrder(200);
    expect(order.applyDiscount(10)).toBe(180);
});

test("discount inline style", () => {
    const reduced = new Order(500).applyDiscount(20);
    expect(reduced).toEqual(400);
});
