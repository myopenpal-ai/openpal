import { describe, expect, it } from "vitest";
import { groupCapabilities, variantCapabilities } from "./capabilities";
import type { ModelSpec } from "./types";

function spec(overrides: Partial<ModelSpec> = {}): ModelSpec {
  return {
    id: "m",
    name: "Model",
    family: "Test",
    publisher: "Test",
    description: "",
    strengths: [],
    url: "",
    fileName: "model.gguf",
    sizeBytes: 1024,
    quant: "Q4_K_M",
    sha256: null,
    paramsB: 8,
    moe: false,
    contextMax: 8192,
    qualityScore: 50,
    license: "MIT",
    extraArgs: [],
    hidden: false,
    curated: true,
    source: "catalog",
    localPath: null,
    vision: false,
    taskScores: {},
    ...overrides,
  };
}

describe("capabilities", () => {
  it("maps verified group metadata and keeps a stable order", () => {
    const capabilities = groupCapabilities(
      spec({
        vision: true,
        capabilities: ["multilingual", "toolUse", "reasoning"],
      }),
    );
    expect(capabilities).toEqual(["vision", "reasoning", "toolUse", "multilingual"]);
  });

  it("drops audio and unknown capability strings", () => {
    expect(groupCapabilities(spec({ capabilities: ["audio", "telepathy", "reasoning"] }))).toEqual(
      ["reasoning"],
    );
  });

  it("never puts MTP on the shared group row", () => {
    expect(groupCapabilities(spec({ mtp: true }))).toEqual([]);
  });

  it("adds MTP only to the variant that was verified", () => {
    expect(variantCapabilities(spec({ id: "q4", mtp: true }))).toEqual(["mtp"]);
    expect(variantCapabilities(spec({ id: "q8", mtp: false }))).toEqual([]);
    expect(variantCapabilities(spec({ id: "unknown" }))).toEqual([]);
  });
});
