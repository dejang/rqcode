import assert from "node:assert";
import { computeDiscount, isEligible } from "./pricing";
import { runPricingFlow, setupOnly, verifyDiscount } from "./__tests__/helpers";

function cycleA(n: number): number {
    return n > 0 ? cycleB(n - 1) : computeDiscount(100, 10);
}

function cycleB(n: number): number {
    return cycleA(n);
}

describe("pricing assertions", () => {
    it("smoke call without expect", () => {
        computeDiscount(100, 10);
    });

    it("calls helper with no assertion", () => {
        setupOnly(100);
    });

    it("calls misleadingly named helper with no assertion", () => {
        verifyDiscount(100);
    });

    it("cyclic helpers with no assertion", () => {
        cycleA(2);
    });

    it("bare expect without matcher", () => {
        expect(computeDiscount(100, 10));
    });

    it("non-terminal chai chain", () => {
        expect(isEligible(100)).to.be;
    });

    it("jest expect matcher", () => {
        expect(computeDiscount(100, 10)).toBe(90);
    });

    it("chai property terminal", () => {
        expect(isEligible(100)).to.be.true;
    });

    it("node assert strictEqual", () => {
        assert.strictEqual(computeDiscount(100, 10), 90);
    });

    it("expect toThrow", () => {
        expect(() => computeDiscount(-1, 10)).toThrow();
    });

    it("interaction spy assertion", () => {
        const spy = jest.fn();
        spy(computeDiscount(100, 10));
        expect(spy).toHaveBeenCalled();
    });

    it("transitive imported helper assertion", () => {
        runPricingFlow(100, 10, 90);
    });

    // rqcode:allow(assertion-free-test)
    it("suppressed smoke", () => {
        computeDiscount(100, 10);
    });
});
