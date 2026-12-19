import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "../i18n";
import Discover from "./Discover";
import { useStore } from "../state/store";
import type {
  HfModelDetails,
  HfModelSummary,
  HfQuantPicker,
  SystemReport,
} from "../lib/types";

const apiMocks = vi.hoisted(() => ({
  searchHfHub: vi.fn(),
  getHfModelDetails: vi.fn(),
  getHfQuantPicker: vi.fn(),
  getHfModelReadme: vi.fn(),
  openLink: vi.fn().mockResolvedValue(undefined),
  listInterestModels: vi.fn(),
  addInterestModel: vi.fn(),
  removeInterestModel: vi.fn(),
  previewHfCustomModel: vi.fn(),
}));
const { searchHfHub, getHfModelDetails, getHfQuantPicker, getHfModelReadme, listInterestModels, addInterestModel, previewHfCustomModel } =
  apiMocks;

vi.mock("../lib/api", () => ({ api: apiMocks }));
vi.mock("../components/CustomModelMetadataDialog", () => ({
  default: ({ onClose }: { onClose: () => void }) => (
    <div role="dialog" aria-label="Meta editor">
      <button onClick={onClose}>Close editor</button>
    </div>
  ),
}));

const GiB = 1024 ** 3;

const HARDWARE = {
  chip: "Apple M2",
  isAppleSilicon: true,
  totalRamBytes: 16 * GiB,
  availableRamBytes: 12 * GiB,
  cpuCores: 8,
  hasMetal: true,
  freeDiskBytes: 500 * GiB,
  osVersion: "14.0",
};

function summary(overrides: Partial<HfModelSummary> & { repoId: string }): HfModelSummary {
  return {
    author: overrides.repoId.split("/")[0],
    pipelineTag: "text-generation",
    libraryName: "gguf",
    quants: ["Q4_K_M"],
    vision: false,
    moe: false,
    downloads: 10_000,
    likes: 100,
    license: "mit",
    gated: false,
    lastModified: "2026-12-01T00:00:00.000Z",
    gguf: {
      totalParams: 8_000_000_000,
      architecture: "llama",
      contextLength: 32768,
      totalFileSize: 5 * GiB,
    },
    fit: "good",
    fitWhy: "Fits.",
    ...overrides,
  };
}

const ALPHA = summary({
  repoId: "org/alpha-GGUF",
  quants: ["Q4_K_M", "Q8_0"],
  vision: true,
});
const BETA = summary({
  repoId: "org/beta-GGUF",
  quants: ["Q8_0"],
  moe: true,
  license: "apache-2.0",
  fit: "tooBig",
  gguf: {
    totalParams: 70_000_000_000,
    architecture: "qwen3moe",
    contextLength: 32768,
    totalFileSize: 70 * GiB,
  },
});
const GAMMA = summary({
  repoId: "org/gamma-GGUF",
  fit: "perfect",
  gguf: {
    totalParams: 4_000_000_000,
    architecture: "qwen3",
    contextLength: 32768,
    totalFileSize: 3 * GiB,
  },
});
const MODELS = [ALPHA, BETA, GAMMA];

const ALPHA_DETAILS: HfModelDetails = {
  repoId: ALPHA.repoId,
  author: "org",
  pipelineTag: "text-generation",
  downloads: 10_000,
  likes: 100,
  license: "mit",
  gated: false,
  lastModified: ALPHA.lastModified,
  createdAt: "2026-01-01T00:00:00.000Z",
  tags: ["gguf", "vision"],
  gguf: ALPHA.gguf,
};

const PICKER: HfQuantPicker = {
  repoId: ALPHA.repoId,
  revision: "main",
  options: [
    {
      file: { path: "alpha-Q8_0.gguf", sizeBytes: 8 * GiB, quant: "Q8_0", sha256: null },
      fit: "tooBig",
      why: "Too large for RAM.",
      paramsB: 8,
      moe: false,
      precise: true,
    },
    {
      file: {
        path: "alpha-Q4_K_M-00001-of-00002.gguf",
        sizeBytes: 4 * GiB,
        quant: "Q4_K_M",
        sha256: null,
        extraShards: [{ path: "alpha-Q4_K_M-00002-of-00002.gguf", sizeBytes: 1 * GiB, sha256: null }],
      },
      fit: "good",
      why: "Fits in RAM.",
      paramsB: 8,
      moe: false,
      precise: true,
    },
  ],
  preselectPath: null,
};

class FakeIntersectionObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
  takeRecords() {
    return [];
  }
}

beforeAll(() => {
  vi.stubGlobal("IntersectionObserver", FakeIntersectionObserver);
  Element.prototype.scrollIntoView = vi.fn();
  useStore.setState({ report: { hardware: HARDWARE } as SystemReport });
});

beforeEach(() => {
  Object.values(apiMocks).forEach((fn) => fn.mockClear());
  searchHfHub.mockResolvedValue({ models: MODELS, nextCursor: null });
  getHfModelDetails.mockResolvedValue(ALPHA_DETAILS);
  getHfQuantPicker.mockResolvedValue(PICKER);
  getHfModelReadme.mockResolvedValue("# Readme\nHello from the model card.");
  listInterestModels.mockResolvedValue([]);
  addInterestModel.mockResolvedValue(null);
  apiMocks.removeInterestModel.mockResolvedValue(null);
  apiMocks.openLink.mockResolvedValue(undefined);
  previewHfCustomModel.mockResolvedValue({ draftId: "draft", needsDownload: true });
});

async function renderLoaded() {
  render(<Discover />);
  await screen.findByText("alpha-GGUF");
}

describe("Discover", () => {
  it("opens as a dense table and can switch to cards", async () => {
    const user = userEvent.setup();
    await renderLoaded();
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(within(screen.getByRole("listbox")).getAllByRole("option")).toHaveLength(3);
    await user.click(screen.getByRole("button", { name: "Cards" }));
    expect(screen.queryByRole("table")).toBeNull();
    expect(screen.getByRole("option", { name: /alpha-GGUF/ })).toBeInTheDocument();
  });

  it("applies client-side filters to loaded results without another Hub request", async () => {
    const user = userEvent.setup();
    await renderLoaded();
    expect(searchHfHub).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: /Filters/ }));
    await user.click(screen.getByRole("checkbox", { name: "Understands images" }));
    expect(screen.queryByText("beta-GGUF")).toBeNull();
    expect(screen.queryByText("gamma-GGUF")).toBeNull();
    expect(screen.getByText("alpha-GGUF")).toBeInTheDocument();

    await user.click(screen.getByRole("checkbox", { name: "Efficient MoE" }));
    expect(screen.getByText(/No loaded results match these filters/)).toBeInTheDocument();
    expect(screen.queryByText("alpha-GGUF")).toBeNull();
    expect(searchHfHub).toHaveBeenCalledTimes(1);
  });

  it("sends author and license to the Hub as server-side filters", async () => {
    const user = userEvent.setup();
    await renderLoaded();
    await user.click(screen.getByRole("button", { name: /Filters/ }));
    await user.type(screen.getByLabelText("Author"), "unsloth");
    await user.selectOptions(screen.getByLabelText("License"), "apache-2.0");
    await waitFor(
      () =>
        expect(searchHfHub).toHaveBeenLastCalledWith(
          expect.objectContaining({ author: "unsloth", license: "apache-2.0" }),
        ),
      { timeout: 2000 },
    );
  });

  it("opens a pasted repo directly and restores filters and scroll on back", async () => {
    const user = userEvent.setup();
    await renderLoaded();
    await user.click(screen.getByRole("button", { name: /Filters/ }));
    await user.click(screen.getByRole("checkbox", { name: "Fits my Mac" }));
    expect(screen.queryByText("beta-GGUF")).toBeNull();

    const scroll = document.querySelector(".discover-scroll") as HTMLDivElement;
    scroll.scrollTop = 123;
    const input = screen.getByRole("textbox", { name: "Search models" });
    fireEvent.paste(input, { clipboardData: { getData: () => "org/alpha-GGUF" } });

    expect(await screen.findByRole("heading", { level: 1, name: "alpha-GGUF" })).toBeInTheDocument();
    expect(getHfModelDetails).toHaveBeenCalledWith("org/alpha-GGUF");
    expect(searchHfHub).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: /Back to Browse/ }));
    expect(screen.queryByText("beta-GGUF")).toBeNull();
    expect(screen.getByText("alpha-GGUF")).toBeInTheDocument();
    expect(scroll.scrollTop).toBe(123);
  });

  it("supports slash focus, arrow navigation, Enter to open, and Escape to go back", async () => {
    await renderLoaded();
    fireEvent.keyDown(document.body, { key: "/" });
    const input = screen.getByRole("textbox", { name: "Search models" });
    expect(input).toHaveFocus();

    fireEvent.keyDown(input, { key: "ArrowDown" });
    const list = screen.getByRole("listbox", { name: "Models" });
    expect(list).toHaveFocus();
    fireEvent.keyDown(list, { key: "ArrowDown" });
    expect(screen.getByRole("option", { name: /beta-GGUF/ })).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(list, { key: "Enter" });
    expect(await screen.findByRole("heading", { level: 1, name: "beta-GGUF" })).toBeInTheDocument();

    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(await screen.findByRole("table")).toBeInTheDocument();
  });

  it("closes the filter popover with Escape and returns focus to its trigger", async () => {
    const user = userEvent.setup();
    await renderLoaded();
    const trigger = screen.getByRole("button", { name: /Filters/ });
    await user.click(trigger);
    expect(screen.getByRole("dialog", { name: "Filters" })).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Filters" })).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it("compacts the model page, sorts quant rows by fit, lazy-loads the README, and hands Download to the editor", async () => {
    const user = userEvent.setup();
    await renderLoaded();
    await user.click(screen.getByRole("option", { name: /alpha-GGUF/ }));
    expect(await screen.findByRole("heading", { level: 1, name: "alpha-GGUF" })).toBeInTheDocument();
    await waitFor(() => expect(screen.getAllByRole("listitem")).toHaveLength(2));

    const rows = screen.getAllByRole("listitem");
    expect(within(rows[0]).getByText("Q4_K_M")).toBeInTheDocument();
    expect(within(rows[0]).getByRole("button", { name: "Download" })).toBeEnabled();
    expect(within(rows[1]).getByText("Q8_0")).toBeInTheDocument();
    expect(within(rows[1]).getByRole("button", { name: "Download" })).toBeDisabled();
    expect(getHfModelReadme).not.toHaveBeenCalled();

    await user.click(screen.getByText("Model card"));
    await waitFor(() => expect(getHfModelReadme).toHaveBeenCalledWith("org/alpha-GGUF", "main"));
    expect(await screen.findByText(/Hello from the model card/)).toBeInTheDocument();

    await user.click(within(rows[1]).getByRole("button", { name: "Save for later" }));
    expect(addInterestModel).toHaveBeenCalledWith({
      repoId: "org/alpha-GGUF",
      revision: "main",
      filePath: "alpha-Q8_0.gguf",
    });

    await user.click(within(rows[0]).getByRole("button", { name: "Download" }));
    expect(previewHfCustomModel).toHaveBeenCalledWith({
      repoId: "org/alpha-GGUF",
      revision: "main",
      filePath: "alpha-Q4_K_M-00001-of-00002.gguf",
    });
    expect(await screen.findByRole("dialog", { name: "Meta editor" })).toBeInTheDocument();
  });

  it("shows a clear gated state without a Download action", async () => {
    const user = userEvent.setup();
    searchHfHub.mockResolvedValue({ models: [ALPHA], nextCursor: null });
    getHfModelDetails.mockResolvedValue({ ...ALPHA_DETAILS, gated: true });
    await renderLoaded();
    await user.click(screen.getByRole("option", { name: /alpha-GGUF/ }));
    expect(await screen.findByText(/requires accepting a license/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Download" })).toBeNull();
    expect(screen.getAllByRole("button", { name: "Open on huggingface.co" }).length).toBeGreaterThan(0);
  });

  it("shows an incomplete-shard file error with Retry and recovers", async () => {
    const user = userEvent.setup();
    getHfQuantPicker.mockRejectedValueOnce(
      "This model's files are split into multiple parts, but OpenPal couldn't find a complete set.",
    );
    await renderLoaded();
    await user.click(screen.getByRole("option", { name: /alpha-GGUF/ }));
    expect(await screen.findByText(/couldn't find a complete set/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect((await screen.findAllByRole("button", { name: "Download" })).length).toBeGreaterThan(0);
  });

  it("shows the saved-interest panel with Download and Remove actions", async () => {
    const user = userEvent.setup();
    listInterestModels.mockResolvedValue([
      {
        repoId: "org/alpha-GGUF",
        revision: "main",
        filePath: "alpha-Q4_K_M.gguf",
      },
    ]);
    await renderLoaded();
    await user.click(screen.getByRole("button", { name: /Saved \(1\)/ }));
    expect(screen.getByText("alpha-Q4_K_M.gguf")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Download" }));
    expect(previewHfCustomModel).toHaveBeenCalledWith({
      repoId: "org/alpha-GGUF",
      revision: "main",
      filePath: "alpha-Q4_K_M.gguf",
    });
  });
});
