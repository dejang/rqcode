import fs from "node:fs";
import { encodePayload } from "third-party-codec";
import { Profile, ValidatedAge } from "./model";

describe("profile trivial targets", () => {
    it("reads profile getter", () => {
        const profile = new Profile(1, "alice");
        expect(profile.getName()).toBe("alice");
    });

    it("updates profile via setter", () => {
        const profile = new Profile(1, "alice");
        profile.setName("bob");
        expect(profile.getName()).toBe("bob");
    });

    it("checks non-trivial predicate", () => {
        const profile = new Profile(1, "alexander-the-great");
        expect(profile.hasLongName()).toBe(true);
    });

    it("validating constructor with trivial getter", () => {
        const validated = new ValidatedAge(25, false);
        expect(validated.getAge()).toBe(25);
    });

    it("encodes profile with external library", () => {
        const profile = new Profile(1, "alice");
        expect(encodePayload(profile.getName())).toBe("encoded");
    });

    it("writes profile with node fs boundary", () => {
        const profile = new Profile(1, "alice");
        expect(fs.existsSync(profile.getName())).toBe(false);
    });

    // rqcode:allow(trivial-test-target)
    it("suppressed trivial getter", () => {
        const profile = new Profile(1, "alice");
        expect(profile.getId()).toBe(1);
    });
});
