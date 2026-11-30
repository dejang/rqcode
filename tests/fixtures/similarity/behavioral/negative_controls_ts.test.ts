import {
    Status,
    statusCode,
    discountRate,
    routeRole,
    isEven,
    lookupEven,
    computeStep,
    parsePort,
} from "./controls";

test("status active", () => {
    expect(statusCode(Status.Active)).toBe(10);
});

test("status inactive", () => {
    expect(statusCode(Status.Inactive)).toBe(20);
});

test("discount below threshold", () => {
    expect(discountRate(20)).toBe(10);
});

test("discount above threshold", () => {
    expect(discountRate(75)).toBe(30);
});

test("role admin", () => {
    expect(routeRole("admin")).toBe(30);
});

test("role guest", () => {
    expect(routeRole("guest")).toBe(20);
});

test("role default one", () => {
    expect(routeRole("member")).toBe(10);
});

test("role default two", () => {
    const code = routeRole("viewer");
    expect(code).toEqual(10);
});

test("step equality", () => {
    expect(computeStep(4)).toBe(9);
});

test("step inequality", () => {
    expect(computeStep(6)).not.toBe(99);
});

test("even truthy", () => {
    expect(isEven(4)).toBeTruthy();
});

test("even falsy", () => {
    expect(isEven(7)).toBeFalsy();
});

test("lookup non-null", () => {
    expect(lookupEven(4)).not.toBeNull();
});

test("lookup null", () => {
    expect(lookupEven(7)).toBeNull();
});

test("port throws", () => {
    expect(() => parsePort(4)).toThrow();
});

test("port valid", () => {
    expect(parsePort(7)).toBe(14);
});
