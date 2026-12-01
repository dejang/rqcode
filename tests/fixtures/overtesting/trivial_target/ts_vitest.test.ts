import { describe, expect, it } from "vitest";
import { Profile } from "./model";

describe("vitest imported expect negative pin", () => {
    it("vitest trivial getter must still be flagged", () => {
        const profile = new Profile(1, "alice");
        expect(profile.getName()).toBe("alice");
    });
});
