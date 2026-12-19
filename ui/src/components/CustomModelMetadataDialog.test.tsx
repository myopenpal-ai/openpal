import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "../i18n";
import CustomModelMetadataDialog from "./CustomModelMetadataDialog";
import type { CustomModelPrefill } from "../lib/types";

const { saveCustomModel, attachCustomModelMmproj, attachCustomModelMtpFile } = vi.hoisted(() => ({
  saveCustomModel: vi.fn().mockResolvedValue("custom-1"),
  attachCustomModelMmproj: vi.fn(),
  attachCustomModelMtpFile: vi.fn(),
}));
vi.mock("../lib/api", () => ({
  api: { saveCustomModel, attachCustomModelMmproj, attachCustomModelMtpFile },
}));

function prefill(overrides: Partial<CustomModelPrefill> = {}): CustomModelPrefill {
  return {
    draftId: "draft-1",
    editing: false,
    needsDownload: true,
    detected: {
      source: "https://huggingface.co/o/r/resolve/main/q4.gguf",
      sizeBytes: 1024,
      sha256: "abc123",
      quant: "Q4_K_M",
      paramsB: 8,
      moe: true,
      activeParamsB: 2,
      contextMax: 32768,
      architecture: "qwen3moe",
    },
    editable: {
      name: "Qwen3 8B",
      description: "A model",
      publisher: "o",
      family: "Qwen",
      license: "MIT",
      releaseDate: "2025-03-14",
      capabilityTags: ["reasoning"],
      taskTags: ["coding"],
      mtpModelId: null,
      vision: false,
    },
    hasMmproj: false,
    ...overrides,
  };
}

describe("CustomModelMetadataDialog", () => {
  beforeEach(() => {
    saveCustomModel.mockClear();
    attachCustomModelMmproj.mockClear();
    attachCustomModelMtpFile.mockClear();
  });

  it("shows detected fields as read-only text and blocks vision without a projector", async () => {
    const user = userEvent.setup();
    render(
      <CustomModelMetadataDialog prefill={prefill()} onSaved={vi.fn()} onClose={vi.fn()} />,
    );
    expect(screen.getByText("Detected from the file")).toBeInTheDocument();
    expect(screen.getByText("qwen3moe")).toBeInTheDocument();
    expect(screen.queryByDisplayValue("qwen3moe")).toBeNull();
    const vision = screen.getByRole("checkbox", { name: "Understands images" });
    expect(vision).toBeDisabled();
    expect(screen.getByText(/Add the model's vision projector file/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save & continue" }));
    expect(saveCustomModel).toHaveBeenCalledWith(
      "draft-1",
      expect.objectContaining({ vision: false, capabilityTags: ["reasoning"] }),
    );
  });

  it("attaches a projector and then allows vision to be enabled", async () => {
    const user = userEvent.setup();
    attachCustomModelMmproj.mockResolvedValue(
      prefill({
        hasMmproj: true,
        mmprojName: "mmproj.gguf",
        editable: { ...prefill().editable, vision: true },
      }),
    );
    render(
      <CustomModelMetadataDialog prefill={prefill()} onSaved={vi.fn()} onClose={vi.fn()} />,
    );
    await user.click(screen.getByRole("button", { name: /Add vision projector file/ }));
    expect(await screen.findByRole("checkbox", { name: "Understands images" })).toBeEnabled();
  });

  it("marks a linked draft as experimental and warns when the engine cannot use it", () => {
    render(
      <CustomModelMetadataDialog
        prefill={prefill({
          mtpEngineSupported: false,
          editable: { ...prefill().editable, mtpModelId: "other-model" },
        })}
        onSaved={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    expect(screen.getByText(/MTP support is experimental/)).toBeInTheDocument();
    expect(screen.getByText(/current engine cannot use MTP/)).toBeInTheDocument();
  });
});
