import { describe, expect, it } from "vitest";
import { SAMPLING_PARAM_KEYS, type SamplingParamKey } from "../lib/types";
import { samplingSupportHint } from "./ChatToolbar";

const keys = (...subset: SamplingParamKey[]) => new Set<SamplingParamKey>(subset);

// The real catalogs this app talks to, as they differ in the one way that
// matters here: a local model honors everything, a cloud model declares a
// subset, and a cloud model with no declaration at all gets no sliders.
describe("samplingSupportHint", () => {
  it("says nothing for a local model, which honors every field", () => {
    expect(samplingSupportHint(false, keys(...SAMPLING_PARAM_KEYS))).toBeNull();
    expect(samplingSupportHint(false, keys())).toBeNull();
  });

  it("says nothing for a cloud model that declared all ten fields", () => {
    expect(samplingSupportHint(true, keys(...SAMPLING_PARAM_KEYS))).toBeNull();
  });

  it("explains the six-field cloud subset as reduced, not as a bug", () => {
    const six = keys(
      "temperature",
      "topP",
      "presencePenalty",
      "frequencyPenalty",
      "maxTokens",
      "seed",
    );
    expect(samplingSupportHint(true, six)).toBe("reduced");
  });

  it("points at the missing declaration when a cloud model declared nothing", () => {
    expect(samplingSupportHint(true, keys())).toBe("none");
  });

  it("counts a single missing field as reduced", () => {
    const nine = keys(...SAMPLING_PARAM_KEYS.filter((k) => k !== "minP"));
    expect(samplingSupportHint(true, nine)).toBe("reduced");
  });
});
