import { describe, expect, it } from "vitest";
import {
  activeFilterCount,
  EMPTY_FILTERS,
  isRepoId,
  matchesFilters,
  quantOptions,
  serverSearchQuery,
  toggleQuant,
} from "./filters";
import type { HfModelSummary } from "../../lib/types";

function model(overrides: Partial<HfModelSummary> = {}): HfModelSummary {
  return {
    repoId: "org/model-GGUF",
    author: "org",
    pipelineTag: "text-generation",
    libraryName: "gguf",
    quants: ["Q4_K_M"],
    vision: false,
    moe: false,
    downloads: 10,
    likes: 1,
    license: "mit",
    gated: false,
    lastModified: null,
    gguf: {
      totalParams: 8_000_000_000,
      architecture: "llama",
      contextLength: 8192,
      totalFileSize: 5 * 1024 ** 3,
    },
    fit: "good",
    fitWhy: null,
    ...overrides,
  };
}

describe("discover filters", () => {
  it("sends only server-supported filters to the Hub", () => {
    const query = serverSearchQuery("qwen", "likes", {
      ...EMPTY_FILTERS,
      author: "unsloth",
      license: "apache-2.0",
      fitOnly: true,
      quants: ["Q8_0"],
    }, "cursor-2");
    expect(query).toEqual({
      search: "qwen",
      author: "unsloth",
      pipelineTag: null,
      license: "apache-2.0",
      sort: "likes",
      cursor: "cursor-2",
    });
  });

  it("filters loaded summaries by params, repo size, quant, fit, vision and MoE", () => {
    const m = model();
    expect(matchesFilters(m, { ...EMPTY_FILTERS, minParams: "7", maxParams: "9" })).toBe(true);
    expect(matchesFilters(m, { ...EMPTY_FILTERS, maxParams: "7" })).toBe(false);
    expect(matchesFilters(m, { ...EMPTY_FILTERS, minSize: "1", maxSize: "6" })).toBe(true);
    expect(matchesFilters(m, { ...EMPTY_FILTERS, minSize: "6" })).toBe(false);
    expect(matchesFilters(m, { ...EMPTY_FILTERS, quants: ["Q8_0"] })).toBe(false);
    expect(matchesFilters(m, { ...EMPTY_FILTERS, quants: ["Q8_0", "Q4_K_M"] })).toBe(true);
    expect(matchesFilters(m, { ...EMPTY_FILTERS, fitOnly: true })).toBe(true);
    expect(matchesFilters(m, { ...EMPTY_FILTERS, vision: true })).toBe(false);
    expect(matchesFilters(m, { ...EMPTY_FILTERS, moe: true })).toBe(false);
    expect(
      matchesFilters(model({ fit: "tooBig", vision: true, moe: true }), {
        ...EMPTY_FILTERS,
        vision: true,
        moe: true,
      }),
    ).toBe(true);
    expect(matchesFilters(model({ fit: "tooBig" }), { ...EMPTY_FILTERS, fitOnly: true })).toBe(false);
  });

  it("excludes unknown values when a range bound is active", () => {
    const unknown = model({ gguf: null });
    expect(matchesFilters(unknown, { ...EMPTY_FILTERS, minParams: "1" })).toBe(false);
    expect(matchesFilters(unknown, { ...EMPTY_FILTERS, minSize: "1" })).toBe(false);
    expect(matchesFilters(unknown, EMPTY_FILTERS)).toBe(true);
  });

  it("counts each active filter group once and collects/sorts quant options", () => {
    const filters = {
      ...EMPTY_FILTERS,
      author: "org",
      minParams: "1",
      maxParams: "9",
      quants: ["Q8_0"],
      fitOnly: true,
      vision: true,
    };
    expect(activeFilterCount(filters)).toBe(5);
    expect(activeFilterCount(toggleQuant(filters, "Q8_0"))).toBe(4);
    expect(quantOptions([model(), model({ quants: ["Q8_0", "Q4_K_M"] })])).toEqual([
      "Q4_K_M",
      "Q8_0",
    ]);
  });

  it("accepts only the same owner/repo charset as Rust", () => {
    expect(isRepoId("unsloth/Qwen3-4B-GGUF")).toBe(true);
    expect(isRepoId("org/model.v2_1")).toBe(true);
    expect(isRepoId(" org/model ")).toBe(true);
    expect(isRepoId("org/")).toBe(false);
    expect(isRepoId("a/b/c")).toBe(false);
    expect(isRepoId("example.com/model")).toBe(false);
    expect(isRepoId("org/../model")).toBe(false);
  });
});
