import { describe, expect, it } from "vitest";
import {
  buildCatalogCards,
  filterCatalogCards,
  fitsOnDisk,
  type CatalogReason,
} from "./catalog";
import type {
  FitLevel,
  HardwareInfo,
  ModelInfo,
  ModelSpec,
  Recommendation,
} from "./types";

function spec(overrides: Partial<ModelSpec> & { id: string }): ModelSpec {
  return {
    name: overrides.id,
    family: "Test",
    publisher: "Test",
    description: "",
    strengths: [],
    url: "https://example.com/model.gguf",
    fileName: `${overrides.id}.gguf`,
    sizeBytes: 4 * 1024 ** 3,
    quant: "Q4_K_M",
    sha256: null,
    paramsB: 4,
    moe: false,
    contextMax: 8192,
    qualityScore: 50,
    license: "Apache 2.0",
    extraArgs: [],
    hidden: false,
    curated: false,
    source: "catalog",
    localPath: null,
    vision: false,
    taskScores: {},
    ...overrides,
  };
}

function model(
  overrides: Partial<ModelSpec> & { id: string },
  state: {
    fit?: FitLevel;
    status?: ModelInfo["status"];
    isRecommended?: boolean;
  } = {},
): ModelInfo {
  return {
    spec: spec(overrides),
    status: state.status ?? { type: "notInstalled" },
    fit: state.fit ?? "good",
    why: "",
    isRecommended: state.isRecommended ?? false,
    favorite: false,
  };
}

const GiB = 1024 ** 3;

const HARDWARE: HardwareInfo = {
  chip: "Apple M2",
  isAppleSilicon: true,
  totalRamBytes: 16 * GiB,
  availableRamBytes: 12 * GiB,
  cpuCores: 8,
  hasMetal: true,
  freeDiskBytes: 500 * GiB,
  osVersion: "14.0",
};

function recommendation(
  overrides: Partial<Recommendation> = {},
): Recommendation {
  return {
    primaryModelId: null,
    headline: "",
    reasons: [],
    ranked: [],
    ...overrides,
  };
}

const ids = (cards: { variants: ModelInfo[] }[]) =>
  cards.map((c) => c.variants.map((m) => m.spec.id));

describe("fitsOnDisk", () => {
  it("needs the size plus 10% headroom and 1 GiB free, mirroring selection.rs", () => {
    const size = 10 * GiB;
    expect(fitsOnDisk(size, size * 1.1 + GiB)).toBe(true);
    expect(fitsOnDisk(size, size * 1.1 + GiB - 1)).toBe(false);
  });
});

describe("buildCatalogCards", () => {
  it("makes one card per group, keeping every variant", () => {
    const models = [
      model({ id: "gemma-4-e2b", groupId: "gemma-4-e2b", isDefaultVariant: true }),
      model({ id: "gemma-4-e2b-q8-0", groupId: "gemma-4-e2b" }),
      model({ id: "gemma-4-e4b", groupId: "gemma-4-e4b", isDefaultVariant: true }),
      model({ id: "gemma-4-12b", groupId: "gemma-4-12b", isDefaultVariant: true }),
    ];
    const cards = buildCatalogCards(models, recommendation(), HARDWARE);
    expect(ids(cards)).toEqual([
      ["gemma-4-e2b", "gemma-4-e2b-q8-0"],
      ["gemma-4-e4b"],
      ["gemma-4-12b"],
    ]);
  });

  it("ignores models the user added themselves", () => {
    const models = [
      model({ id: "custom-qwen", source: "huggingFace" }),
      model({ id: "gemma-4-e2b", groupId: "gemma-4-e2b", isDefaultVariant: true }),
    ];
    expect(ids(buildCatalogCards(models, recommendation(), HARDWARE))).toEqual([
      ["gemma-4-e2b"],
    ]);
  });

  it("shows the recommendation's variant, not the default", () => {
    const models = [
      model({ id: "gemma-4-e4b", groupId: "gemma-4-e4b", isDefaultVariant: true }),
      model({ id: "gemma-4-e4b-q8-0", groupId: "gemma-4-e4b" }),
    ];
    const rec = recommendation({
      ranked: [{ modelId: "gemma-4-e4b-q8-0", fit: "perfect", why: "" }],
    });
    const [card] = buildCatalogCards(models, rec, HARDWARE);
    expect(card.primary.spec.id).toBe("gemma-4-e4b-q8-0");
  });

  it("falls back to the default variant when there is no recommendation", () => {
    const models = [
      model({ id: "gemma-4-e2b-q8-0", groupId: "gemma-4-e2b" }),
      model({ id: "gemma-4-e2b", groupId: "gemma-4-e2b", isDefaultVariant: true }),
    ];
    const [card] = buildCatalogCards(models, null, HARDWARE);
    expect(card.primary.spec.id).toBe("gemma-4-e2b");
  });

  it("marks the group holding the primary recommendation", () => {
    const models = [
      model({ id: "a", groupId: "a", isDefaultVariant: true }),
      model({ id: "b", groupId: "b", isDefaultVariant: true }),
    ];
    const rec = recommendation({
      primaryModelId: "b",
      ranked: [{ modelId: "b", fit: "good", why: "" }],
    });
    const cards = buildCatalogCards(models, rec, HARDWARE);
    expect(cards.filter((c) => c.recommended).map((c) => c.key)).toEqual(["b"]);
  });

  it("greys out a too-big model with the memory reason", () => {
    const [card] = buildCatalogCards(
      [model({ id: "big", groupId: "big", isDefaultVariant: true }, { fit: "tooBig" })],
      recommendation(),
      HARDWARE,
    );
    expect(card.reason).toBe("tooBig");
  });

  it("greys out a disk-streamed model with the disk-offload reason", () => {
    const [card] = buildCatalogCards(
      [model({ id: "slow", groupId: "slow", isDefaultVariant: true }, { fit: "diskSlow" })],
      recommendation(),
      HARDWARE,
    );
    expect(card.reason).toBe("diskSlow");
  });

  it("greys out a model whose download doesn't fit free disk", () => {
    const hardware = { ...HARDWARE, freeDiskBytes: 5 * GiB };
    const [card] = buildCatalogCards(
      [model({ id: "big", groupId: "big", isDefaultVariant: true, sizeBytes: 8 * GiB })],
      recommendation(),
      hardware,
    );
    expect(card.reason).toBe("noDisk");
  });

  it("does not grey out an installed model for disk space", () => {
    const hardware = { ...HARDWARE, freeDiskBytes: 0 };
    const [card] = buildCatalogCards(
      [
        model(
          { id: "have", groupId: "have", isDefaultVariant: true },
          { status: { type: "installed", data: { path: "/m/have.gguf", sizeBytes: 4 * GiB } } },
        ),
      ],
      recommendation(),
      hardware,
    );
    expect(card.reason).toBeNull();
  });

  it("only charges an in-progress download for the bytes still missing", () => {
    const size = 8 * GiB;
    // The full file (~9.8 GiB with headroom) wouldn't fit, but only half of
    // it remains to download (~5.4 GiB with headroom) and that does.
    const hardware = { ...HARDWARE, freeDiskBytes: 6 * GiB };
    const [card] = buildCatalogCards(
      [
        model(
          { id: "part", groupId: "part", isDefaultVariant: true, sizeBytes: size },
          {
            status: {
              type: "partiallyDownloaded",
              data: { receivedBytes: size / 2 },
            },
          },
        ),
      ],
      recommendation(),
      hardware,
    );
    expect(card.reason).toBeNull();
  });

  it("leaves a Tight fit as a normal card with no blocking reason", () => {
    const [card] = buildCatalogCards(
      [model({ id: "tight", groupId: "tight", isDefaultVariant: true }, { fit: "tight" })],
      recommendation(),
      HARDWARE,
    );
    expect(card.reason).toBeNull();
  });

  it("orders usable cards before greyed ones, best fit first", () => {
    const models = [
      model({ id: "blocked", groupId: "blocked", isDefaultVariant: true }, { fit: "tooBig" }),
      model({ id: "good", groupId: "good", isDefaultVariant: true, qualityScore: 90 }, { fit: "good" }),
      model({ id: "perfect", groupId: "perfect", isDefaultVariant: true, qualityScore: 10 }, { fit: "perfect" }),
      model({ id: "tight", groupId: "tight", isDefaultVariant: true }, { fit: "tight" }),
    ];
    const cards = buildCatalogCards(models, recommendation(), HARDWARE);
    expect(cards.map((c) => c.primary.spec.id)).toEqual([
      "perfect",
      "good",
      "tight",
      "blocked",
    ]);
  });
});

describe("filterCatalogCards", () => {
  const cards = buildCatalogCards(
    [
      model({ id: "perfect", groupId: "perfect", isDefaultVariant: true }, { fit: "perfect" }),
      model({ id: "good", groupId: "good", isDefaultVariant: true }, { fit: "good" }),
      model({ id: "tight", groupId: "tight", isDefaultVariant: true }, { fit: "tight" }),
      model({ id: "disk", groupId: "disk", isDefaultVariant: true }, { fit: "diskSlow" }),
    ],
    recommendation(),
    HARDWARE,
  );

  it("Best fits keeps only Good and Perfect", () => {
    expect(filterCatalogCards(cards, "bestFits").map((c) => c.primary.spec.id)).toEqual([
      "perfect",
      "good",
    ]);
  });

  it("All keeps Tight and greyed models visible", () => {
    expect(filterCatalogCards(cards, "all").map((c) => c.primary.spec.id)).toEqual([
      "perfect",
      "good",
      "tight",
      "disk",
    ]);
  });

  it("Best fits still drops a Good fit that has no free disk space", () => {
    const hardware = { ...HARDWARE, freeDiskBytes: 0 };
    const lowDisk = buildCatalogCards(
      [model({ id: "good", groupId: "good", isDefaultVariant: true }, { fit: "good" })],
      recommendation(),
      hardware,
    );
    const reasons: CatalogReason[] = lowDisk.map((c) => c.reason!);
    expect(reasons).toEqual(["noDisk"]);
    expect(filterCatalogCards(lowDisk, "bestFits")).toEqual([]);
  });
});
