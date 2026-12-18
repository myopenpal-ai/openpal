import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "../i18n";
import Catalog from "./Catalog";
import { useStore } from "../state/store";
import type {
  HardwareInfo,
  ModelInfo,
  ModelSpec,
  Recommendation,
  Settings,
  SystemReport,
} from "../lib/types";

const { downloadModel, getModels, getSystemReport, openLink, probeDiskSpeed } = vi.hoisted(
  () => ({
    downloadModel: vi.fn().mockResolvedValue(undefined),
    getModels: vi.fn().mockResolvedValue([]),
    getSystemReport: vi.fn(),
    openLink: vi.fn().mockResolvedValue(undefined),
    probeDiskSpeed: vi.fn().mockResolvedValue({
      bytesPerSec: 2_000_000_000,
      class: "fast",
      estimatedTokensPerSec: 4,
      calibrated: true,
    }),
  }),
);

vi.mock("../lib/api", () => ({
  api: { downloadModel, getModels, getSystemReport, openLink, probeDiskSpeed },
}));

const GiB = 1024 ** 3;

function spec(overrides: Partial<ModelSpec> & { id: string }): ModelSpec {
  return {
    name: overrides.id,
    family: "Test",
    publisher: "Test Publisher",
    description: "A model used by the Catalog test.",
    strengths: [],
    url: "https://example.com/model.gguf",
    fileName: `${overrides.id}.gguf`,
    sizeBytes: 4 * GiB,
    quant: "Q4_K_M",
    sha256: null,
    paramsB: 4,
    moe: false,
    contextMax: 131072,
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
  state: Partial<Pick<ModelInfo, "fit" | "status" | "isRecommended">> = {},
): ModelInfo {
  return {
    spec: spec(overrides),
    status: state.status ?? { type: "notInstalled" },
    fit: state.fit ?? "good",
    why: "It should run comfortably on this Mac.",
    isRecommended: state.isRecommended ?? false,
    favorite: false,
  };
}

const INSTALLED: ModelInfo["status"] = {
  type: "installed",
  data: { path: "/models/x.gguf", sizeBytes: 3 * GiB },
};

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

const TASKS = { general: 70, coding: 60, writing: 75, mathScience: 55, agentic: 40 };

const BENCHMARK = {
  name: "Artificial Analysis model page",
  source: "Artificial Analysis",
  url: "https://artificialanalysis.ai/models/gemma-4-e4b",
  retrievedDate: "2026-12-17",
  modelVersion: "Gemma 4 E4B",
};

/** One laddered group (E4B), one installed group (E2B), one of every greyed
 * reason, plus a custom model the page must ignore. */
const MODELS: ModelInfo[] = [
  model(
    {
      id: "gemma-4-e4b",
      name: "Gemma 4 E4B",
      groupId: "gemma-4-e4b",
      isDefaultVariant: true,
      curated: true,
      quant: "Q4_0",
      sizeBytes: 4 * GiB,
      paramsB: 4,
      qualityScore: 68,
      releaseDate: "2025-08-05",
      taskScores: TASKS,
    },
    { fit: "perfect" },
  ),
  model(
    {
      id: "gemma-4-e4b-q8-0",
      name: "Gemma 4 E4B",
      groupId: "gemma-4-e4b",
      quant: "Q8_0",
      sizeBytes: 8 * GiB,
      paramsB: 4,
      qualityScore: 70,
      mtp: true,
      vision: true,
      capabilities: ["reasoning", "toolUse", "audio"],
      benchmarks: [BENCHMARK],
      releaseDate: "2025-08-05",
      taskScores: TASKS,
    },
    { fit: "good" },
  ),
  model(
    {
      id: "gemma-4-e2b",
      name: "Gemma 4 E2B",
      groupId: "gemma-4-e2b",
      isDefaultVariant: true,
      curated: true,
      sizeBytes: 3 * GiB,
      qualityScore: 58,
      taskScores: TASKS,
    },
    { fit: "perfect", status: INSTALLED },
  ),
  model(
    {
      id: "tight-model",
      name: "Tight Model",
      groupId: "tight-model",
      isDefaultVariant: true,
      qualityScore: 80,
    },
    { fit: "tight" },
  ),
  model(
    {
      id: "too-big",
      name: "Too Big Model",
      groupId: "too-big",
      isDefaultVariant: true,
      qualityScore: 90,
    },
    { fit: "tooBig" },
  ),
  model(
    {
      id: "disk-slow",
      name: "Disk Streamed Model",
      groupId: "disk-slow",
      isDefaultVariant: true,
      qualityScore: 85,
    },
    { fit: "diskSlow" },
  ),
  model(
    {
      id: "low-disk",
      name: "Huge On Disk",
      groupId: "low-disk",
      isDefaultVariant: true,
      qualityScore: 88,
      sizeBytes: 600 * GiB,
    },
    { fit: "good" },
  ),
  model({ id: "custom-one", name: "My Own Model", source: "huggingFace" }),
];

const RECOMMENDATION: Recommendation = {
  primaryModelId: "gemma-4-e4b-q8-0",
  headline: "Gemma 4 E4B fits your Mac and what you do.",
  reasons: [],
  ranked: [
    { modelId: "gemma-4-e4b-q8-0", fit: "good", why: "" },
    { modelId: "gemma-4-e2b", fit: "perfect", why: "" },
    { modelId: "tight-model", fit: "tight", why: "" },
    { modelId: "too-big", fit: "tooBig", why: "" },
    { modelId: "disk-slow", fit: "diskSlow", why: "" },
    { modelId: "low-disk", fit: "good", why: "" },
  ],
  primaryTrade: null,
};

const REPORT: SystemReport = {
  hardware: HARDWARE,
  recommendation: RECOMMENDATION,
};

function seed(overrides: Partial<ReturnType<typeof useStore.getState>> = {}) {
  useStore.setState({
    models: MODELS,
    modelsError: null,
    booted: true,
    report: REPORT,
    settings: {
      autoLoadOnStartup: true,
      defaultModelId: null,
      diskOffload: false,
      useCaseProfile: { tasks: ["writing"], images: false },
    } as unknown as Settings,
    engine: { type: "stopped" },
    engineBusy: false,
    downloads: {},
    downloadErrors: {},
    ...overrides,
  });
}

const card = (name: string) => screen.getByRole("article", { name });
const hero = () => screen.getByRole("region", { name: "Best for you" });

describe("Catalog", () => {
  beforeEach(() => {
    seed();
    getSystemReport.mockResolvedValue(REPORT);
    getModels.mockResolvedValue(MODELS);
    downloadModel.mockClear();
    openLink.mockClear();
    probeDiskSpeed.mockClear();
  });

  afterEach(() => {
    // Restore navigator.onLine for any test that faked being offline.
    Object.defineProperty(window.navigator, "onLine", { configurable: true, value: true });
  });

  it("shows one card per model group, never one per variant", async () => {
    const user = userEvent.setup();
    render(<Catalog />);
    await user.click(screen.getByRole("button", { name: "All models" }));
    // E4B's Q4_0 and Q8_0 are one card; the custom model is not listed.
    expect(screen.getAllByRole("article")).toHaveLength(6);
    expect(within(card("Gemma 4 E4B")).getByText("Q8_0 · 8 GB")).toBeInTheDocument();
    expect(screen.queryByRole("article", { name: "My Own Model" })).not.toBeInTheDocument();
  });

  it("uses the recommendation's variant and flags its group", () => {
    render(<Catalog />);
    const e4b = card("Gemma 4 E4B");
    expect(within(e4b).getByText("Our pick for your Mac")).toBeInTheDocument();
    expect(within(e4b).getByText("Q8_0 · 8 GB")).toBeInTheDocument();
  });

  it("defaults to Best fits: no Tight and no greyed cards", async () => {
    const user = userEvent.setup();
    render(<Catalog />);

    expect(card("Gemma 4 E4B")).toBeInTheDocument();
    expect(card("Gemma 4 E2B")).toBeInTheDocument();
    expect(screen.queryByRole("article", { name: "Tight Model" })).not.toBeInTheDocument();
    expect(screen.queryByRole("article", { name: "Too Big Model" })).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "All models" }));
    expect(card("Tight Model")).toBeInTheDocument();
    expect(card("Too Big Model")).toBeInTheDocument();
  });

  it("greys each blocked model with its own plain-language reason", async () => {
    const user = userEvent.setup();
    render(<Catalog />);
    await user.click(screen.getByRole("button", { name: "All models" }));

    expect(
      within(card("Too Big Model")).getByText("Needs more memory than this Mac has."),
    ).toBeInTheDocument();
    expect(
      within(card("Disk Streamed Model")).getByText("Only runs slowly from disk."),
    ).toBeInTheDocument();
    expect(
      within(card("Huge On Disk")).getByText("Not enough free disk space."),
    ).toBeInTheDocument();
    // A greyed card offers no plain download action.
    expect(within(card("Huge On Disk")).queryByRole("button", { name: /Download/ })).toBeNull();
  });

  it("keeps Tight visible under All with the close-other-apps note", async () => {
    const user = userEvent.setup();
    render(<Catalog />);
    await user.click(screen.getByRole("button", { name: "All models" }));
    expect(
      within(card("Tight Model")).getByText(
        "Fits, but close other apps while you chat.",
      ),
    ).toBeInTheDocument();
    // It is a normal, downloadable card, not a greyed one.
    expect(within(card("Tight Model")).getByRole("button", { name: /Download/ })).toBeEnabled();
  });

  it("links a too-big model to the disk-offload setting instead of a download", async () => {
    const user = userEvent.setup();
    render(<Catalog />);
    await user.click(screen.getByRole("button", { name: "All models" }));
    await user.click(
      within(card("Too Big Model")).getByRole("button", {
        name: "Run huge models from disk (Settings)",
      }),
    );
    expect(useStore.getState().moreDialogPage).toBe("advanced");
  });

  it("keeps a quiet download-anyway on the disk-streamed tier", async () => {
    const user = userEvent.setup();
    render(<Catalog />);
    await user.click(screen.getByRole("button", { name: "All models" }));
    await user.click(within(card("Disk Streamed Model")).getByRole("button", { name: /Download/ }));

    // The normal slow-disk consent still comes first.
    const dialog = screen.getByRole("alertdialog");
    expect(
      within(dialog).getByRole("heading", {
        name: "Disk Streamed Model is bigger than your memory",
      }),
    ).toBeInTheDocument();
    expect(downloadModel).not.toHaveBeenCalled();
  });

  it("shows capability chips, task bars and the estimated speed", () => {
    render(<Catalog />);
    const e4b = card("Gemma 4 E4B");
    expect(within(e4b).getByText("Reads images")).toBeInTheDocument();
    expect(within(e4b).getByText("Reasoning")).toBeInTheDocument();
    expect(within(e4b).getByText("Uses tools")).toBeInTheDocument();
    // Held until the composer can attach audio (ticket #193).
    expect(within(e4b).queryByText(/audio/i)).toBeNull();

    expect(within(e4b).getByText("What it's good at")).toBeInTheDocument();
    expect(within(e4b).getByText("Coding and technical work: 60 out of 100")).toBeInTheDocument();
    expect(within(e4b).getByText(/Estimated speed on your Apple M2/)).toBeInTheDocument();
  });

  it("puts params, the quant ladder, MTP per file, license, release and benchmark links behind a disclosure", async () => {
    const user = userEvent.setup();
    render(<Catalog />);
    const e4b = card("Gemma 4 E4B");

    // Collapsed by default: none of the technical detail is in the way.
    expect(within(e4b).queryByText("128k tokens")).toBeNull();

    await user.click(within(e4b).getByText("Technical details"));
    expect(within(e4b).getByText("4B")).toBeInTheDocument();
    expect(within(e4b).getByText("128k tokens")).toBeInTheDocument();
    expect(within(e4b).getByText("Apache 2.0")).toBeInTheDocument();
    expect(within(e4b).getByText("Aug 2025")).toBeInTheDocument();

    // The whole ladder, with the recommendation's rung marked.
    expect(within(e4b).getByText("Q4_0")).toBeInTheDocument();
    expect(within(e4b).getByText("Q8_0")).toBeInTheDocument();
    expect(within(e4b).getByText("No MTP")).toBeInTheDocument();
    expect(within(e4b).getByText("MTP")).toBeInTheDocument();

    // Benchmarks are source links only — no scores rendered anywhere.
    const link = within(e4b).getByRole("button", {
      name: "Source: Artificial Analysis (artificialanalysis.ai)",
    });
    await user.click(link);
    expect(openLink).toHaveBeenCalledWith(BENCHMARK.url);
    expect(within(e4b).queryByText(/\b\d{2,3}\s*\/\s*100\b/)).toBeNull();
  });

  it("puts the primary recommendation in the Best-for-you hero with its chosen variant", async () => {
    const user = userEvent.setup();
    render(<Catalog />);
    const region = hero();

    expect(within(region).getByText("Writing and editing")).toBeInTheDocument();
    expect(
      within(region).getByRole("heading", { level: 3, name: "Gemma 4 E4B" }),
    ).toBeInTheDocument();
    expect(within(region).getByText("Q8_0 · 8 GB")).toBeInTheDocument();
    expect(within(region).getByText(RECOMMENDATION.headline)).toBeInTheDocument();

    await user.click(within(region).getByRole("button", { name: /Download/ }));
    expect(downloadModel).toHaveBeenCalledWith("gemma-4-e4b-q8-0", expect.any(Function));
  });

  it("changes what the recommendation is based on from the hero", async () => {
    const user = userEvent.setup();
    render(<Catalog />);
    await user.click(within(hero()).getByRole("button", { name: "Change what you use OpenPal for" }));
    expect(screen.getByRole("dialog", { name: "What will you use OpenPal for?" })).toBeInTheDocument();
  });

  it("shows an installed model as in your models, with no download", () => {
    render(<Catalog />);
    const e2b = card("Gemma 4 E2B");
    expect(within(e2b).getByText("In your models")).toBeInTheDocument();
    expect(within(e2b).queryByRole("button", { name: /Download/ })).toBeNull();
  });

  it("shows progress and a cancel action for a download in flight", () => {
    seed({
      downloads: {
        "gemma-4-e4b-q8-0": {
          receivedBytes: 4 * GiB,
          totalBytes: 8 * GiB,
          bytesPerSec: 1_000_000,
          etaSeconds: 10,
        },
      },
    });
    render(<Catalog />);

    const e4b = card("Gemma 4 E4B");
    expect(within(e4b).getByText(/4 GB of 8 GB/)).toBeInTheDocument();
    expect(
      within(e4b).getByRole("button", { name: "Cancel downloading Gemma 4 E4B" }),
    ).toBeInTheDocument();
  });

  it("handles loading, an error with retry, and an empty catalog", async () => {
    const user = userEvent.setup();

    seed({ models: [], booted: false });
    const { unmount } = render(<Catalog />);
    expect(screen.getByText("Loading models…")).toBeInTheDocument();
    unmount();

    seed({ models: [], modelsError: "no IPC" });
    const failed = render(<Catalog />);
    expect(screen.getByRole("alert")).toHaveTextContent("Couldn't load the model catalog.");
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(getModels).toHaveBeenCalled();
    // The retry recovers: the error is replaced by the catalog it fetched.
    expect(await screen.findByRole("article", { name: "Gemma 4 E4B" })).toBeInTheDocument();
    failed.unmount();

    seed({ models: [], modelsError: null, booted: true });
    render(<Catalog />);
    expect(screen.getByText("No models are available right now.")).toBeInTheDocument();
  });

  it("offers a way to All when Best fits leaves nothing", async () => {
    const user = userEvent.setup();
    seed({
      models: [
        model(
          {
            id: "tight-model",
            name: "Tight Model",
            groupId: "tight-model",
            isDefaultVariant: true,
          },
          { fit: "tight" },
        ),
      ],
    });
    render(<Catalog />);

    expect(screen.getByText("No models match this filter.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Show all models" }));
    expect(card("Tight Model")).toBeInTheDocument();
  });

  it("says so when offline and leaves downloads disabled", () => {
    Object.defineProperty(window.navigator, "onLine", { configurable: true, value: false });
    render(<Catalog />);

    expect(screen.getByText("You're offline. Downloads need a connection.")).toBeInTheDocument();
    expect(
      within(card("Gemma 4 E4B")).getByRole("button", { name: /Download/ }),
    ).toBeDisabled();
  });
});
