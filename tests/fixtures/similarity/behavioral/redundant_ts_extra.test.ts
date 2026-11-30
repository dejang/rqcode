import { normalizeSlug } from "./billing";

test("slug style cross file", () => {
    expect(normalizeSlug("Swift Guide")).toEqual("swift-guide");
});
