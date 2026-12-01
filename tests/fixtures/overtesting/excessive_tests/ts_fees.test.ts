import { Invoice, classifyPlan, computeShipping, evaluateQuote } from "./fees";

describe("excessive tests in TS", () => {
    it("shipping case 1", () => { expect(computeShipping(-2)).toBe(0); });
    it("shipping case 2", () => { expect(computeShipping(0)).toBe(0); });
    it("shipping case 3", () => { expect(computeShipping(1)).toBe(7); });
    it("shipping case 4", () => { expect(computeShipping(2)).toBe(9); });
    it("shipping case 5", () => { expect(computeShipping(5)).toBe(15); });
    it("shipping case 6", () => { expect(computeShipping(10)).toBe(25); });
    it("shipping case 7", () => { expect(computeShipping(20)).toBe(45); });
    it("shipping case 8", () => { expect(computeShipping(50)).toBe(105); });
    it("shipping case 9", () => { expect(computeShipping(100)).toBe(205); });

    it("plan case 1", () => { expect(classifyPlan(0, false, false, "us")).toBe("invalid"); });
    it("plan case 2", () => { expect(classifyPlan(10, true, true, "us")).toBe("enterprise-annual"); });
    it("plan case 3", () => { expect(classifyPlan(5, false, false, "us")).toBe("us-standard"); });
    it("plan case 4", () => { expect(classifyPlan(5, true, false, "us")).toBe("us-standard"); });
    it("plan case 5", () => { expect(classifyPlan(5, false, false, "eu")).toBe("eu-standard"); });
    it("plan case 6", () => { expect(classifyPlan(5, true, false, "eu")).toBe("eu-standard"); });
    it("plan case 7", () => { expect(classifyPlan(5, false, false, "apac")).toBe("apac-standard"); });
    it("plan case 8", () => { expect(classifyPlan(5, false, false, "latam")).toBe("global-standard"); });
    it("plan case 9", () => { expect(classifyPlan(20, false, true, "other")).toBe("global-standard"); });

    it("quote case 1", () => { expect(evaluateQuote(50, 0, false)).toBe(50); });
    it("quote case 2", () => { expect(evaluateQuote(50, 1, false)).toBe(45); });
    it("quote case 3", () => { expect(evaluateQuote(50, 2, false)).toBe(40); });
    it("quote case 4", () => { expect(evaluateQuote(50, 3, false)).toBe(35); });
    it("quote case 5", () => { expect(evaluateQuote(50, 0, true)).toBe(62); });
    it("quote case 6", () => { expect(evaluateQuote(100, 0, true)).toBe(106); });
    it("quote case 7", () => { expect(evaluateQuote(100, 1, true)).toBe(101); });
    it("quote case 8", () => { expect(evaluateQuote(100, 2, true)).toBe(96); });
    it("quote case 9", () => { expect(evaluateQuote(200, 3, true)).toBe(191); });

    it("invoice tax 1", () => { const i = new Invoice(100); i.applyTax(0.1); expect(i.getAmount()).toBe(110); });
    it("invoice tax 2", () => { const i = new Invoice(100); i.applyTax(0); expect(i.getAmount()).toBe(100); });
    it("invoice tax 3", () => { const i = new Invoice(200); i.applyTax(0.05); expect(i.getAmount()).toBe(210); });
    it("invoice credit 1", () => { const i = new Invoice(100); i.applyCredit(20); expect(i.getAmount()).toBe(80); });
    it("invoice credit 2", () => { const i = new Invoice(100); i.applyCredit(0); expect(i.getAmount()).toBe(100); });
    it("invoice credit 3", () => { const i = new Invoice(100); i.applyCredit(200); expect(i.getAmount()).toBe(100); });
    it("invoice late 1", () => { const i = new Invoice(100); i.applyLateFee(15); expect(i.getAmount()).toBe(115); });
    it("invoice late 2", () => { const i = new Invoice(100); i.applyLateFee(0); expect(i.getAmount()).toBe(100); });
    it("invoice late 3", () => { const i = new Invoice(100); i.applyLateFee(30); expect(i.getAmount()).toBe(130); });
});
