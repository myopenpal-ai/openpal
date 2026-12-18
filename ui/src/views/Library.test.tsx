import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "../i18n";
import Library from "./Library";
import { useStore } from "../state/store";
import type { HardwareInfo, ModelInfo, ModelSpec, Settings, SystemReport } from "../lib/types";

const {
  openModelsFolder,
  probeDiskSpeed,
  setModelFavorite,
  startEngine,
  setCustomModelTaskTags,
  openCustomModelEditor,
  saveCustomModel,
  deleteModel,
  getModels,
  getSettings,
  getEngineStatus,
} = vi.hoisted(() => ({
  openModelsFolder: vi.fn().mockResolvedValue(undefined),
  probeDiskSpeed: vi.fn().mockResolvedValue({
    bytesPerSec: 2_000_000_000,
    class: "fast",
    estimatedTokensPerSec: 4,
    calibrated: true,
  }),
  setModelFavorite: vi.fn().mockResolvedValue(undefined),
  startEngine: vi.fn().mockResolvedValue(undefined),
  setCustomModelTaskTags: vi.fn().mockResolvedValue(undefined),
  openCustomModelEditor: vi.fn(),
  saveCustomModel: vi.fn().mockResolvedValue("qwen-hf"),
  deleteModel: vi.fn().mockResolvedValue(undefined),
  getModels: vi.fn(),
  getSettings: vi.fn(),
  getEngineStatus: vi.fn(),
}));

vi.mock("../lib/api", () => ({
  api: {
    openModelsFolder,
    probeDiskSpeed,
    setModelFavorite,
    startEngine,
    setCustomModelTaskTags,
    openCustomModelEditor,
    saveCustomModel,
    deleteModel,
    getModels,
    getSettings,
    getEngineStatus,
  },
}));

function spec(overrides: Partial<ModelSpec> & { id: string }): ModelSpec {
  return {
    name: overrides.id,
    family: "Test",
    publisher: "Test Publisher",
    description: "A test model.",
    strengths: [],
    url: "https://example.com/model.gguf",
    fileName: "model.gguf",
    sizeBytes: 4 * 1024 ** 3,
    quant: "Q4_K_M",
    sha256: null,
    paramsB: 8,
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
  state: Partial<Pick<ModelInfo, "fit" | "favorite" | "status" | "isRecommended">> = {},
): ModelInfo {
  return {
    spec: spec(overrides),
    status: state.status ?? { type: "notInstalled" },
    fit: state.fit ?? "good",
    why: "It should run comfortably.",
    isRecommended: state.isRecommended ?? false,
    favorite: state.favorite ?? false,
  };
}

const INSTALLED: ModelInfo["status"] = {
  type: "installed",
  data: { path: "/models/x.gguf", sizeBytes: 4 * 1024 ** 3 },
};

const PARTIAL: ModelInfo["status"] = {
  type: "partiallyDownloaded",
  data: { receivedBytes: 1024 ** 3 },
};

const HARDWARE: HardwareInfo = {
  chip: "Apple M2",
  isAppleSilicon: true,
  totalRamBytes: 16 * 1024 ** 3,
  availableRamBytes: 12 * 1024 ** 3,
  cpuCores: 8,
  hasMetal: true,
  freeDiskBytes: 500 * 1024 ** 3,
  osVersion: "14.0",
};

/** Installed official models, one installed custom model, and two entries that
 * were never downloaded — those must never reach the page. */
const MODELS: ModelInfo[] = [
  model(
    { id: "gemma-e4b", name: "Gemma 4 E4B", publisher: "Google", curated: true, qualityScore: 68 },
    { status: INSTALLED, fit: "perfect" },
  ),
  model(
    { id: "gemma-e2b", name: "Gemma 4 E2B", publisher: "Google", curated: true, qualityScore: 30 },
    { status: INSTALLED, fit: "good" },
  ),
  model(
    { id: "qwen-hf", name: "Qwen3 8B", publisher: "Alibaba", source: "huggingFace" },
    { status: INSTALLED },
  ),
  model({ id: "ghost-official", name: "Official Ghost", curated: true }),
  model({ id: "ghost-custom", name: "Custom Ghost", source: "huggingFace" }),
];

function seed(
  models: ModelInfo[] = MODELS,
  extra: Partial<ReturnType<typeof useStore.getState>> = {},
) {
  useStore.setState({
    models,
    report: { hardware: HARDWARE, recommendation: null } as unknown as SystemReport,
    settings: { autoLoadOnStartup: true, defaultModelId: null } as unknown as Settings,
    engine: { type: "stopped" },
    engineBusy: false,
    downloads: {},
    downloadErrors: {},
    moreDialogPage: "library",
    view: "chat",
    cloudModels: [],
    cloudModelsError: null,
    ...extra,
  });
}

function section(name: string): HTMLElement {
  const heading = screen.getByRole("heading", { level: 2, name });
  return heading.closest("section")!;
}

/** Top-level rows (not quant sub-rows) in one section. */
function modelRows(name = "Your models"): HTMLElement[] {
  const list = section(name).querySelector(".model-list");
  if (!list) return [];
  return [...list.querySelectorAll<HTMLElement>(":scope > .model-row")];
}

function rowFor(name: string, sectionName = "Your models"): HTMLElement {
  const row = modelRows(sectionName).find((r) => r.textContent?.includes(name));
  if (!row) throw new Error(`No row for ${name}`);
  return row;
}

describe("Library", () => {
  beforeEach(() => {
    seed();
    getModels.mockResolvedValue(MODELS);
    getSettings.mockResolvedValue({ autoLoadOnStartup: true, defaultModelId: null });
    getEngineStatus.mockResolvedValue({ type: "stopped" });
    setCustomModelTaskTags.mockClear();
    openCustomModelEditor.mockResolvedValue({
      draftId: "draft-1",
      editing: true,
      needsDownload: false,
      detected: {
        source: "https://huggingface.co/o/r/resolve/main/q4.gguf",
        sizeBytes: 1024,
        sha256: "abc",
        quant: "Q4_K_M",
        paramsB: 8,
        moe: false,
        contextMax: 8192,
      },
      editable: {
        name: "Qwen3 8B",
        description: "Custom",
        publisher: "Me",
        family: "Qwen",
        license: "MIT",
        releaseDate: null,
        capabilityTags: [],
        taskTags: [],
        mtpModelId: null,
        vision: false,
      },
      hasMmproj: false,
    });
    saveCustomModel.mockClear();
    deleteModel.mockClear();
    setModelFavorite.mockClear();
    openModelsFolder.mockClear();
    startEngine.mockClear();
  });

  it("shows installed official models and Customs, and never not-installed entries", () => {
    const { container } = render(<Library />);

    expect(screen.getByRole("heading", { level: 1, name: "My models" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2, name: "Your models" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2, name: "Customs" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { level: 2, name: "Downloading" })).toBeNull();
    expect(screen.queryByRole("radiogroup")).toBeNull();
    expect(container.querySelector("table")).toBeNull();

    expect(modelRows("Your models").map((r) => r.textContent)).toEqual([
      expect.stringContaining("Gemma 4 E4B"),
      expect.stringContaining("Gemma 4 E2B"),
    ]);
    expect(modelRows("Customs").map((r) => r.textContent)).toEqual([
      expect.stringContaining("Qwen3 8B"),
    ]);
    expect(container.textContent).not.toContain("Official Ghost");
    expect(container.textContent).not.toContain("Custom Ghost");
  });

  it("hides Customs when the user has added no custom models", () => {
    seed(MODELS.filter((m) => m.spec.source === "catalog" && m.status.type === "installed"));
    render(<Library />);
    expect(screen.queryByRole("heading", { level: 2, name: "Customs" })).toBeNull();
  });

  it("keeps a downloaded official model under Your models even after it stops being curated", () => {
    seed([
      model(
        { id: "old-pick", name: "Former Pick", curated: false, source: "catalog" },
        { status: INSTALLED },
      ),
    ]);
    render(<Library />);
    expect(modelRows("Your models")[0]).toHaveTextContent("Former Pick");
  });

  it("shows the empty state and sends the user to the Catalog when nothing is installed or downloading", async () => {
    const user = userEvent.setup();
    seed(MODELS.filter((m) => m.status.type === "notInstalled"));
    render(<Library />);

    expect(screen.getByText("No models yet")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { level: 2, name: "Your models" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Open the Catalog" }));
    expect(useStore.getState().moreDialogPage).toBe("catalog");
  });

  it("keeps each row's spec detail, quant, context, size and estimated speed on the row", () => {
    seed([
      model(
        {
          id: "spec-row",
          name: "Gemma 4 E4B",
          publisher: "Google",
          curated: true,
          contextMax: 131072,
          quant: "Q4_K_M",
        },
        { status: INSTALLED, fit: "perfect" },
      ),
    ]);
    render(<Library />);
    const row = rowFor("Gemma 4 E4B");
    expect(row).toHaveTextContent("Google");
    expect(row).toHaveTextContent("8B");
    expect(row).toHaveTextContent("Dense");
    expect(row).toHaveTextContent("Q4_K_M");
    expect(row).toHaveTextContent("128k context");
    expect(row).toHaveTextContent("Apache 2.0");
    expect(row.querySelector(".model-row-size")).toHaveTextContent("4 GB");
    expect(row.querySelector(".model-row-speed")).not.toHaveTextContent("-");
  });

  describe("capabilities", () => {
    it("shows only verified capability chips and withholds audio", () => {
      seed([
        model(
          {
            id: "caps",
            name: "Capable",
            vision: true,
            capabilities: ["reasoning", "toolUse", "multilingual", "audio", "mystery"],
          },
          { status: INSTALLED },
        ),
      ]);
      render(<Library />);
      const row = rowFor("Capable");
      const chips = within(row).getByText("Understands images").parentElement!;
      expect(chips).toHaveTextContent("Understands images");
      expect(chips).toHaveTextContent("Reasoning");
      expect(chips).toHaveTextContent("Can use tools");
      expect(chips).toHaveTextContent("Multilingual");
      expect(chips).not.toHaveTextContent("Understands audio");
      expect(chips).not.toHaveTextContent("mystery");
    });
  });

  describe("quant ladders", () => {
    const variants = () =>
      seed([
        model(
          {
            id: "qwen-q4",
            name: "Qwen 4",
            groupId: "qwen-4",
            quant: "Q4_K_M",
            vision: true,
            capabilities: ["reasoning", "audio"],
            mtp: true,
            sizeBytes: 3 * 1024 ** 3,
            contextMax: 131072,
          },
          { status: INSTALLED, fit: "perfect", isRecommended: true },
        ),
        model(
          {
            id: "qwen-q8",
            name: "Qwen 4",
            groupId: "qwen-4",
            quant: "Q8_0",
            vision: true,
            capabilities: ["reasoning"],
            mtp: false,
            sizeBytes: 6 * 1024 ** 3,
            contextMax: 131072,
          },
          { status: INSTALLED },
        ),
      ]);

    it("collapses installed variants under one parent row and expands on demand", async () => {
      const user = userEvent.setup();
      variants();
      render(<Library />);

      expect(modelRows()).toHaveLength(1);
      const group = modelRows()[0];
      expect(group).toHaveTextContent("Qwen 4");
      expect(group).toHaveTextContent("2 quantizations");
      expect(group.querySelector(".model-row-quants")).toBeNull();
      expect(group).not.toHaveTextContent("Faster with MTP");
      expect(group).toHaveTextContent("Understands images");
      expect(group).toHaveTextContent("Reasoning");
      expect(group).not.toHaveTextContent("Understands audio");

      await user.click(within(group).getByRole("button", { name: /show the 2 quantizations/i }));
      const quants = [...group.querySelectorAll<HTMLElement>(".model-row-quants .model-row")];
      expect(quants).toHaveLength(2);
      const q4 = quants.find((q) => q.textContent?.includes("Q4_K_M"))!;
      const q8 = quants.find((q) => q.textContent?.includes("Q8_0"))!;
      expect(q4).toHaveTextContent("Faster with MTP");
      expect(q4).toHaveTextContent("Reasoning");
      expect(q4).toHaveTextContent("128k context");
      expect(q4).not.toHaveTextContent("Understands audio");
      expect(q8).not.toHaveTextContent("Faster with MTP");
      expect(q8).toHaveTextContent("Reasoning");
    });

    it("opens a group automatically when one of its variants is running", () => {
      variants();
      useStore.setState({
        engine: {
          type: "running",
          data: { modelId: "qwen-q8", port: 1, diskSlow: false, autoUnloadAt: null },
        },
      });
      render(<Library />);
      const group = modelRows()[0];
      expect(group).toHaveTextContent("✓ In use");
      expect(group.querySelectorAll(".model-row-quants .model-row")).toHaveLength(2);
    });
  });

  describe("downloading", () => {
    it("puts partial downloads in Downloading, never in Your models, and offers Resume", () => {
      seed([
        model(
          { id: "partial-official", name: "Half Downloaded", source: "catalog" },
          { status: PARTIAL },
        ),
        ...MODELS.slice(0, 2),
      ]);
      render(<Library />);
      expect(screen.getByRole("heading", { level: 2, name: "Downloading" })).toBeInTheDocument();
      const row = rowFor("Half Downloaded", "Downloading");
      expect(row).toHaveTextContent("1 GB of 4 GB");
      expect(within(row).getByRole("button", { name: "Resume download" })).toBeInTheDocument();
      expect(modelRows("Your models").map((r) => r.textContent).join(" ")).not.toContain(
        "Half Downloaded",
      );
    });

    it("shows live progress and cancel for an active download", async () => {
      const user = userEvent.setup();
      seed([...MODELS.slice(0, 2), model({ id: "qwen-hf", name: "Qwen3 8B", source: "huggingFace" })], {
        downloads: {
          "qwen-hf": {
            receivedBytes: 1024 ** 3,
            totalBytes: 4 * 1024 ** 3,
            bytesPerSec: 5 * 1024 ** 2,
            etaSeconds: 600,
          },
        },
      });
      render(<Library />);
      const row = rowFor("Qwen3 8B", "Downloading");
      expect(
        within(row).getByRole("progressbar", { name: "Downloading Qwen3 8B" }),
      ).toBeInTheDocument();
      expect(row).toHaveTextContent("1 GB of 4 GB");
      expect(within(row).queryByRole("button", { name: /download · /i })).toBeNull();
      await user.click(within(row).getByRole("button", { name: "More actions for Qwen3 8B" }));
      expect(
        screen.getByRole("button", { name: "Cancel downloading Qwen3 8B" }),
      ).toBeInTheDocument();
    });

    it("announces a failed download on the row and keeps a way to retry", () => {
      seed([model({ id: "partial", name: "Half Downloaded" }, { status: PARTIAL })], {
        downloadErrors: { partial: "Network unreachable" },
      });
      render(<Library />);
      const row = rowFor("Half Downloaded", "Downloading");
      expect(within(row).getByRole("alert")).toHaveTextContent("Network unreachable");
      expect(within(row).getByRole("button", { name: "Resume download" })).toBeInTheDocument();
    });

    it("keeps the running model visible in Downloading while its status lags mid-download", () => {
      seed([model({ id: "running", name: "Running Model" })], {
        downloads: {
          running: { receivedBytes: 0, totalBytes: 4 * 1024 ** 3, bytesPerSec: 0, etaSeconds: 0 },
        },
        engine: {
          type: "running",
          data: { modelId: "running", port: 1, diskSlow: false, autoUnloadAt: null },
        },
      });
      render(<Library />);
      const row = rowFor("Running Model", "Downloading");
      expect(row).toHaveTextContent("✓ In use");
      expect(within(row).getByRole("progressbar")).toBeInTheDocument();
    });
  });

  describe("customs", () => {
    it("opens the custom model editor from the visible Edit info action", async () => {
      const user = userEvent.setup();
      render(<Library />);
      const row = rowFor("Qwen3 8B", "Customs");
      const edit = within(row).getByRole("button", { name: "Edit info" });
      await user.click(edit);
      expect(
        await screen.findByRole("dialog", { name: "Edit model info" }),
      ).toBeInTheDocument();
      await user.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() =>
        expect(saveCustomModel).toHaveBeenCalledWith(
          "draft-1",
          expect.objectContaining({ name: "Qwen3 8B", vision: false }),
        ),
      );
    });
  });

  describe("the list toolbar", () => {
    const many = () => [
      ...Array.from({ length: 5 }, (_, i) =>
        model({ id: `official-${i}`, name: `Official ${i}` }, { status: INSTALLED }),
      ),
      model({ id: "custom-tool", name: "Custom Tool", source: "huggingFace" }, { status: INSTALLED }),
    ];

    it("stays hidden for a stock install, where there is nothing to navigate", () => {
      render(<Library />);
      expect(screen.queryByRole("textbox", { name: /search models/i })).toBeNull();
    });

    it("appears once a list has enough groups and filters only its own section", async () => {
      const user = userEvent.setup();
      seed(many());
      render(<Library />);
      const search = screen.getByRole("textbox", { name: /search models/i });
      await user.type(search, "official 1");
      expect(modelRows("Your models")).toHaveLength(1);
      expect(modelRows("Your models")[0]).toHaveTextContent("Official 1");
      expect(modelRows("Customs")).toHaveLength(1);
      expect(modelRows("Customs")[0]).toHaveTextContent("Custom Tool");
    });

    it("ignores accents and case, so a French query matches", async () => {
      const user = userEvent.setup();
      seed([
        ...Array.from({ length: 5 }, (_, i) =>
          model({ id: `accent-${i}`, name: `Model ${i}` }, { status: INSTALLED }),
        ),
        model({ id: "accented", name: "Modèle Français" }, { status: INSTALLED }),
      ]);
      render(<Library />);
      await user.type(screen.getByRole("textbox", { name: /search models/i }), "modele");
      expect(modelRows()).toHaveLength(1);
    });

    it("filters out models that are slow from disk and offers a way back when nothing matches", async () => {
      const user = userEvent.setup();
      seed([
        ...Array.from({ length: 4 }, (_, i) =>
          model({ id: `ok-${i}`, name: `OK ${i}` }, { status: INSTALLED }),
        ),
        model({ id: "disk", name: "Disk Model" }, { status: INSTALLED, fit: "diskSlow" }),
      ]);
      render(<Library />);
      await user.click(screen.getByRole("button", { name: "Fits this Mac" }));
      expect(modelRows()).toHaveLength(4);
      expect(modelRows().map((r) => r.textContent).join(" ")).not.toContain("Disk Model");

      await user.type(screen.getByRole("textbox", { name: /search models/i }), "nothing-matches");
      const empty = within(section("Your models")).getByRole("status");
      expect(empty).toHaveTextContent(/no models match/i);
      await user.click(within(empty).getByRole("button", { name: /clear search and filters/i }));
      expect(modelRows()).toHaveLength(5);
    });

    it("sorts each section by name", async () => {
      const user = userEvent.setup();
      seed([
        model({ id: "z", name: "Zeta" }, { status: INSTALLED, favorite: true }),
        model({ id: "a", name: "Alpha" }, { status: INSTALLED }),
        ...Array.from({ length: 3 }, (_, i) =>
          model({ id: `m-${i}`, name: `Middle ${i}` }, { status: INSTALLED }),
        ),
      ]);
      render(<Library />);
      expect(modelRows()[0]).toHaveTextContent("Zeta");
      await user.selectOptions(screen.getByRole("combobox", { name: "Sort by" }), "name");
      expect(modelRows()[0]).toHaveTextContent("Alpha");
      await user.selectOptions(screen.getByRole("combobox", { name: "Sort by" }), "recommended");
      expect(modelRows()[0]).toHaveTextContent("Zeta");
    });
  });

  describe("row actions", () => {
    it("opens a row's overflow menu, closes on Escape, and returns focus", async () => {
      const user = userEvent.setup();
      render(<Library />);
      const trigger = screen.getByRole("button", { name: "More actions for Gemma 4 E4B" });
      expect(trigger).toHaveAttribute("aria-expanded", "false");
      await user.click(trigger);
      expect(trigger).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByRole("button", { name: "Remove Gemma 4 E4B" })).toBeInTheDocument();
      await user.keyboard("{Escape}");
      expect(trigger).toHaveAttribute("aria-expanded", "false");
      expect(trigger).toHaveFocus();
    });

    it("confirms a removal in a dialog", async () => {
      const user = userEvent.setup();
      render(<Library />);
      await user.click(screen.getByRole("button", { name: "More actions for Gemma 4 E4B" }));
      await user.click(screen.getByRole("button", { name: "Remove Gemma 4 E4B" }));
      expect(screen.getByRole("alertdialog")).toHaveTextContent(/Remove Gemma 4 E4B\?/);
    });

    it("deleting the last model leaves the Catalog-pointing empty state", async () => {
      const user = userEvent.setup();
      seed([model({ id: "only", name: "Only Model" }, { status: INSTALLED })]);
      getModels.mockResolvedValue([]);
      render(<Library />);
      await user.click(screen.getByRole("button", { name: "More actions for Only Model" }));
      await user.click(screen.getByRole("button", { name: "Remove Only Model" }));
      const dialog = screen.getByRole("alertdialog");
      await user.click(within(dialog).getByRole("button", { name: "Remove" }));
      await waitFor(() =>
        expect(screen.getByRole("button", { name: "Open the Catalog" })).toBeInTheDocument(),
      );
      expect(deleteModel).toHaveBeenCalledWith("only");
    });

    it("deleting the running model is still possible from its row menu", async () => {
      const user = userEvent.setup();
      seed([model({ id: "running", name: "Running Model" }, { status: INSTALLED })], {
        engine: {
          type: "running",
          data: { modelId: "running", port: 1, diskSlow: false, autoUnloadAt: null },
        },
      });
      getModels.mockResolvedValue([]);
      render(<Library />);
      const row = rowFor("Running Model");
      expect(row).toHaveTextContent("✓ In use");
      await user.click(within(row).getByRole("button", { name: "More actions for Running Model" }));
      await user.click(screen.getByRole("button", { name: "Remove Running Model" }));
      const dialog = screen.getByRole("alertdialog");
      await user.click(within(dialog).getByRole("button", { name: "Remove" }));
      await waitFor(() => expect(deleteModel).toHaveBeenCalledWith("running"));
    });
  });

  describe("the fit verdict", () => {
    it("explains itself on hover and to a screen reader", () => {
      render(<Library />);
      const row = rowFor("Gemma 4 E4B");
      const fit = row.querySelector(".model-fit")!;
      expect(fit).toHaveAttribute("title", expect.stringContaining("Perfect fit"));
      expect(fit).toHaveAttribute("title", expect.stringContaining("memory to spare"));
      expect(fit).toHaveTextContent("Perfect fit");
      expect(fit.querySelector("svg")).toBeInTheDocument();
    });

    it("marks a perfect fit with an extra bolt", () => {
      render(<Library />);
      const glyphs = (name: string) => rowFor(name).querySelectorAll(".model-fit svg").length;
      expect(glyphs("Gemma 4 E4B")).toBe(2);
      expect(glyphs("Gemma 4 E2B")).toBe(1);
    });

    it("explains every level in a legend beside the first section", async () => {
      const user = userEvent.setup();
      render(<Library />);
      await user.click(screen.getByRole("button", { name: /what do the fit icons mean/i }));
      const legend = screen.getByRole("dialog");
      for (const label of [
        "Perfect fit",
        "Good fit",
        "A bit snug",
        "Runs slowly from disk",
        "Too big for this Mac",
      ]) {
        expect(legend).toHaveTextContent(label);
      }
      expect(legend.querySelectorAll(".fit-legend li")).toHaveLength(5);
      expect(legend.querySelector(".model-fit-bolt")).toBeInTheDocument();
    });
  });

  describe("the quantization explainer", () => {
    beforeEach(() => {
      seed([
        model({ id: "repo-q4", name: "Repo", groupId: "org/repo", source: "huggingFace" }, { status: INSTALLED }),
        model(
          { id: "repo-q8", name: "Repo", groupId: "org/repo", quant: "Q8_0", source: "huggingFace" },
          { status: INSTALLED },
        ),
      ]);
    });

    it("sits next to the word it explains and opens in plain language", async () => {
      const user = userEvent.setup();
      render(<Library />);
      const trigger = screen.getByRole("button", { name: /what is a quantization/i });
      await user.click(trigger);
      const pop = screen.getByRole("dialog");
      expect(pop).toHaveTextContent(/saving a photo at a smaller file size/i);
      expect(pop).toHaveTextContent(/Q4 is squeezed more than Q8/i);
    });

    it("closes on Escape and gives focus back to the icon", async () => {
      const user = userEvent.setup();
      render(<Library />);
      const trigger = screen.getByRole("button", { name: /what is a quantization/i });
      await user.click(trigger);
      expect(trigger).toHaveAttribute("aria-expanded", "true");
      await user.keyboard("{Escape}");
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(trigger).toHaveFocus();
    });
  });

  it("'Go to chat' on the model in use closes the More dialog onto the chat", async () => {
    const user = userEvent.setup();
    seed(undefined, {
      engine: {
        type: "running",
        data: { modelId: "gemma-e4b", port: 1, diskSlow: false, autoUnloadAt: null },
      },
      moreDialogPage: "library",
      view: "improve",
    });
    render(<Library />);
    await user.click(within(rowFor("Gemma 4 E4B")).getByRole("button", { name: "Go to chat" }));
    expect(useStore.getState().moreDialogPage).toBeNull();
    expect(useStore.getState().view).toBe("chat");
  });

  it("puts memory and the Finder shortcut on one line", async () => {
    const user = userEvent.setup();
    render(<Library />);
    expect(screen.getByText(/available memory: 12 GB/i)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /show downloads in finder/i }));
    expect(openModelsFolder).toHaveBeenCalledOnce();
  });

  it("hides 'Add your own model' until Settings turns it on, then shows it last", () => {
    const { container } = render(<Library />);
    expect(screen.queryByRole("heading", { name: "Add your own model" })).toBeNull();
    act(() =>
      useStore.setState({
        settings: { autoLoadOnStartup: true, customModelsEnabled: true } as unknown as Settings,
      }),
    );
    const heading = screen.getByRole("heading", { level: 2, name: "Add your own model" });
    expect(container.querySelector(".library-col")?.lastElementChild).toContainElement(heading);
  });
});

describe("Use this model while another model is loading", () => {
  it("keeps the button enabled, so a load in flight can be redirected", async () => {
    const user = userEvent.setup();
    seed(
      [
        model(
          { id: "gemma-e2b", name: "Gemma 4 E2B", publisher: "Google", curated: true },
          { status: INSTALLED, fit: "perfect" },
        ),
        model(
          { id: "gemma-e4b", name: "Gemma 4 E4B", publisher: "Google", curated: true },
          { status: INSTALLED, fit: "perfect" },
        ),
      ],
      {
        engine: { type: "starting", data: { modelId: "gemma-e4b", progressPercent: null } },
        engineBusy: true,
      },
    );
    startEngine.mockReturnValue(new Promise<never>(() => {}));
    render(<Library />);

    const loadingRow = rowFor("Gemma 4 E4B");
    expect(within(loadingRow).queryByRole("button", { name: "Use this model" })).toBeNull();
    const otherRow = rowFor("Gemma 4 E2B");
    const use = within(otherRow).getByRole("button", { name: "Use this model" });
    expect(use).toBeEnabled();
    await user.click(use);
    expect(useStore.getState().engine).toMatchObject({
      type: "starting",
      data: { modelId: "gemma-e2b" },
    });
    expect(useStore.getState().engineBusy).toBe(true);
  });
});
