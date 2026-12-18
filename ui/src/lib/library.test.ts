import { describe, expect, it } from "vitest";
import { classifyLibraryModel, downloadingGroups, librarySections } from "./library";
import type { ModelInfo, ModelSpec } from "./types";

function spec(overrides: Partial<ModelSpec> & { id: string }): ModelSpec {
  return {
    name: overrides.id,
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
  status: ModelInfo["status"] = { type: "notInstalled" },
): ModelInfo {
  return {
    spec: spec(overrides),
    status,
    fit: "good",
    why: "",
    isRecommended: false,
    favorite: false,
  };
}

const INSTALLED: ModelInfo["status"] = {
  type: "installed",
  data: { path: "/models/x.gguf", sizeBytes: 1024 },
};
const PARTIAL: ModelInfo["status"] = {
  type: "partiallyDownloaded",
  data: { receivedBytes: 512 },
};

describe("classifyLibraryModel", () => {
  it("excludes catalog and custom models that were never downloaded", () => {
    expect(classifyLibraryModel(model({ id: "official" }), {}, null)).toBeNull();
    expect(
      classifyLibraryModel(model({ id: "custom", source: "huggingFace" }), {}, null),
    ).toBeNull();
  });

  it("puts installed catalog models in Your models, even after they stop being curated", () => {
    const decurated = model({ id: "old-pick", source: "catalog", curated: false }, INSTALLED);
    expect(classifyLibraryModel(decurated, {}, null)).toBe("yours");
  });

  it("puts installed non-catalog models in Customs", () => {
    const custom = model({ id: "mine", source: "huggingFace" }, INSTALLED);
    expect(classifyLibraryModel(custom, {}, null)).toBe("customs");
  });

  it("treats partial downloads as downloading, not installed", () => {
    const partial = model({ id: "half", source: "catalog" }, PARTIAL);
    expect(classifyLibraryModel(partial, {}, null)).toBe("downloading");
  });

  it("treats a live progress entry as downloading before status catches up", () => {
    const starting = model({ id: "fresh", source: "catalog" });
    expect(classifyLibraryModel(starting, { fresh: { receivedBytes: 0 } }, null)).toBe(
      "downloading",
    );
  });

  it("keeps the active model visible even when its status is not installed", () => {
    expect(classifyLibraryModel(model({ id: "running" }), {}, "running")).toBe("yours");
    expect(
      classifyLibraryModel(model({ id: "running-custom", source: "localFile" }), {}, "running-custom"),
    ).toBe("customs");
  });

  it("keeps an active model in Downloading while a download is in flight", () => {
    const active = model({ id: "active" }, INSTALLED);
    expect(classifyLibraryModel(active, { active: {} }, "active")).toBe("downloading");
  });
});

describe("librarySections", () => {
  it("splits the three sections and drops everything else", () => {
    const models = [
      model({ id: "yours", source: "catalog" }, INSTALLED),
      model({ id: "partial", source: "catalog" }, PARTIAL),
      model({ id: "custom", source: "huggingFace" }, INSTALLED),
      model({ id: "ghost", source: "catalog" }),
      model({ id: "ghost-custom", source: "huggingFace" }),
    ];
    const sections = librarySections(models, {}, null);
    expect(sections.yours.map((m) => m.spec.id)).toEqual(["yours"]);
    expect(sections.downloading.map((m) => m.spec.id)).toEqual(["partial"]);
    expect(sections.customs.map((m) => m.spec.id)).toEqual(["custom"]);
  });
});

describe("downloadingGroups", () => {
  it("groups variants and puts active transfers before resumable partials", () => {
    const models = [
      model({ id: "partial-b", name: "B", groupId: "b" }, PARTIAL),
      model({ id: "active-z", name: "Z", groupId: "z" }, PARTIAL),
      model({ id: "active-z-q8", name: "Z", groupId: "z", quant: "Q8_0" }, PARTIAL),
    ];
    const groups = downloadingGroups(models, { "active-z": {} });
    expect(groups.map((g) => g.map((m) => m.spec.id))).toEqual([
      ["active-z", "active-z-q8"],
      ["partial-b"],
    ]);
  });
});
