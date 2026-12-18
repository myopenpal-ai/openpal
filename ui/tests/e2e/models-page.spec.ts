import { expect, test, type Page } from "@playwright/test";
import { mockTauriIpc } from "./support/tauriMock";
import { freshInstallResponses } from "./support/fixtures";

/**
 * The Models page's compact list exists because the table it replaced could
 * not fit: thirteen `white-space: nowrap` columns inside a content column
 * that is 746px wide in the shipped window and 546px at its minimum. jsdom
 * has no layout engine, so the unit tests can assert the structure but not
 * the thing the user actually complained about. These run in a real browser
 * and measure it.
 *
 * The window sizes below are not arbitrary — `crates/app/tauri.conf.json`
 * ships 1100x740 with `minWidth: 900`, so 900 is the narrowest the page can
 * ever be asked to render, and the widths in library.css are chosen against
 * exactly these numbers.
 */

function spec(over: Record<string, unknown> & { id: string; name: string }) {
  return {
    family: "Test",
    description: "A model used by the layout regression test.",
    strengths: [],
    url: "https://example.com/model.gguf",
    fileName: "model.gguf",
    sizeBytes: 4_590_807_392,
    quant: "Q4_K_M",
    sha256: null,
    paramsB: 8,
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
    releaseDate: "2025-08-01",
    publisher: "Google",
    ...over,
  };
}

function installed(sizeBytes = 4_590_807_392) {
  return { type: "installed", data: { path: "/m/a.gguf", sizeBytes } };
}

/** Deliberately the worst realistic case for width: capability chips, long
 * capability labels, a quant group, a custom row with Edit info, a partial
 * download, and a model the user never downloaded (which must not appear). */
const MODELS = [
  {
    spec: spec({
      id: "gemma-4-e2b",
      name: "Gemma 4 E2B",
      curated: true,
      qualityScore: 30,
      vision: true,
      capabilities: ["reasoning", "toolUse", "multilingual"],
      mtp: true,
    }),
    status: installed(),
    fit: "perfect",
    why: "Fits easily in your memory.",
    isRecommended: true,
    favorite: true,
  },
  {
    spec: spec({
      id: "gemma-4-e4b-q4",
      name: "Gemma 4 E4B",
      curated: true,
      qualityScore: 68,
      vision: true,
      capabilities: ["reasoning", "toolUse"],
      mtp: true,
      groupId: "gemma-4-e4b",
      isDefaultVariant: true,
    }),
    status: installed(),
    fit: "perfect",
    why: "Fits easily in your memory.",
    isRecommended: false,
    favorite: false,
  },
  {
    spec: spec({
      id: "gemma-4-e4b-q8",
      name: "Gemma 4 E4B",
      curated: true,
      qualityScore: 68,
      vision: true,
      capabilities: ["reasoning", "toolUse"],
      mtp: false,
      groupId: "gemma-4-e4b",
      isDefaultVariant: false,
      quant: "Q8_0",
      sizeBytes: 8_000_000_000,
    }),
    status: installed(8_000_000_000),
    fit: "good",
    why: "Fits comfortably.",
    isRecommended: false,
    favorite: false,
  },
  {
    spec: spec({
      id: "gpt-oss-20b",
      name: "GPT-OSS 20B",
      publisher: "OpenAI",
      curated: true,
      moe: true,
      paramsB: 21,
      activeParamsB: 4,
      quant: "MXFP4",
      sizeBytes: 11_800_000_000,
      qualityScore: 72,
    }),
    status: installed(11_800_000_000),
    fit: "diskSlow",
    why: "Bigger than your memory.",
    isRecommended: false,
    favorite: false,
  },
  {
    spec: spec({
      id: "qwen-hf",
      name: "Qwen3.6 27B Instruct",
      publisher: "Alibaba (Qwen team)",
      source: "huggingFace",
      groupId: "qwen/Qwen3.6-27B",
      license: "Apache 2.0",
      qualityScore: 60,
      vision: true,
      capabilities: ["reasoning", "multilingual"],
      mtp: true,
    }),
    status: installed(),
    fit: "tight",
    why: "A bit snug.",
    isRecommended: false,
    favorite: false,
  },
  {
    spec: spec({
      id: "partial-download",
      name: "Partial Download",
      publisher: "Tiny Team",
    }),
    status: { type: "partiallyDownloaded", data: { receivedBytes: 1_000_000_000 } },
    fit: "good",
    why: "Fits comfortably.",
    isRecommended: false,
    favorite: false,
  },
  {
    spec: spec({
      id: "never-downloaded",
      name: "Never Downloaded",
      curated: true,
    }),
    status: { type: "notInstalled" },
    fit: "perfect",
    why: "Fits easily.",
    isRecommended: false,
    favorite: false,
  },
];

async function openModelsPage(
  page: Page,
  language: "en" | "fr",
  models: unknown[] = MODELS,
  overrides: Record<string, unknown> = {},
) {
  const base = freshInstallResponses();
  await mockTauriIpc(page, {
    ...base,
    get_settings: {
      ...(base.get_settings as Record<string, unknown>),
      onboardingCompleted: true,
      userName: "Ada",
      language,
    },
    get_models: models,
    ...overrides,
  });
  await page.goto("/");
  // The Models page lives behind the sidebar's overflow menu, and these
  // labels are themselves translated. It opens as a page of the More dialog.
  const modelsLabel = language === "fr" ? "Modèles" : "Models";
  await page.getByRole("button", { name: language === "fr" ? "Plus" : "More", exact: true }).click();
  await page.getByRole("button", { name: modelsLabel }).click();
  // Scoped to the dialog: the chat stays mounted underneath, heading and all.
  const dialog = page.getByRole("dialog", { name: modelsLabel });
  await expect(dialog.getByRole("heading", { level: 1 })).toBeVisible();
  return dialog;
}

/** An explainer popover — told apart from the More dialog the page sits in,
 * which is a `dialog` too. */
function infoPopover(page: Page) {
  return page.getByRole("dialog").and(page.locator(".info-pop"));
}

/** What a horizontal scrollbar would actually be caused by. `.library-scroll`
 * is the scroll container; the document is the backstop. */
async function overflow(page: Page) {
  return page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>(".library-scroll")!;
    const col = document.querySelector<HTMLElement>(".library-col")!;
    const rows = [...document.querySelectorAll<HTMLElement>(".model-row")];
    const pad = getComputedStyle(col);
    return {
      document: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      scroller: scroller.scrollWidth - scroller.clientWidth,
      worstRow: Math.max(0, ...rows.map((r) => r.scrollWidth - r.clientWidth)),
      // The content box, not `clientWidth` — that includes the column's own
      // 36px of side padding, which is not space a row can use.
      contentWidth:
        col.clientWidth - parseFloat(pad.paddingLeft) - parseFloat(pad.paddingRight),
      rowCount: rows.length,
    };
  });
}

for (const language of ["en", "fr"] as const) {
  test(`the models list never scrolls sideways, at any window size (${language})`, async ({
    page,
  }) => {
    await openModelsPage(page, language);

    // The default shipped window.
    await page.setViewportSize({ width: 1100, height: 740 });
    let m = await overflow(page);
    expect(m.rowCount).toBeGreaterThan(0);
    expect(m.document, "document overflows at the default window").toBeLessThanOrEqual(0);
    expect(m.scroller, "the models list overflows at the default window").toBeLessThanOrEqual(0);
    expect(m.worstRow, "a row overflows at the default window").toBeLessThanOrEqual(0);
    // Guards the width budget documented at the top of library.css: 788px is
    // the `max-width` cap, reached only above a 1142px window, so the default
    // window must come in under it.
    expect(m.contentWidth).toBeLessThanOrEqual(788);
    expect(m.contentWidth).toBeGreaterThan(600);

    // The narrowest the window can ever be (tauri.conf.json minWidth).
    await page.setViewportSize({ width: 900, height: 740 });
    m = await overflow(page);
    expect(m.document, "document overflows at the minimum window").toBeLessThanOrEqual(0);
    expect(m.scroller, "the models list overflows at the minimum window").toBeLessThanOrEqual(0);
    expect(m.worstRow, "a row overflows at the minimum window").toBeLessThanOrEqual(0);

    // And everywhere in between, which is where the breakpoints live.
    for (const width of [1000, 960, 920]) {
      await page.setViewportSize({ width, height: 740 });
      m = await overflow(page);
      expect(m.scroller, `the models list overflows at ${width}px`).toBeLessThanOrEqual(0);
      expect(m.worstRow, `a row overflows at ${width}px`).toBeLessThanOrEqual(0);
    }
  });
}

test("the page shows installed official models, downloads, and Customs — never not-installed entries", async ({
  page,
}) => {
  const dialog = await openModelsPage(page, "en");
  expect(await page.locator("table").count()).toBe(0);
  await expect(page.getByRole("radio")).toHaveCount(0);

  await expect(dialog.getByRole("heading", { level: 2, name: "Your models" })).toBeVisible();
  await expect(dialog.getByRole("heading", { level: 2, name: "Downloading" })).toBeVisible();
  await expect(dialog.getByRole("heading", { level: 2, name: "Customs" })).toBeVisible();
  await expect(dialog.getByText("Never Downloaded")).toHaveCount(0);

  // Top-level rows: the E4B quant group, E2B, GPT-OSS and the Qwen custom row,
  // plus the one partial download in its own section.
  await expect(dialog.locator(".model-list > .model-row")).toHaveCount(5);
});

test("capability chips show verified capabilities and withhold audio", async ({ page }) => {
  const dialog = await openModelsPage(page, "en");
  const row = dialog.locator(".model-row", { hasText: "Gemma 4 E2B" });
  await expect(row.getByText("Understands images")).toBeVisible();
  await expect(row.getByText("Reasoning")).toBeVisible();
  await expect(row.getByText("Can use tools")).toBeVisible();
  await expect(row.getByText("Multilingual")).toBeVisible();
  await expect(row.getByText("Faster with MTP")).toBeVisible();
  await expect(dialog.getByText("Understands audio")).toHaveCount(0);
});

test("a multi-quantization group collapses into one row and expands on demand, with MTP per variant", async ({
  page,
}) => {
  const dialog = await openModelsPage(page, "en");
  const group = dialog.locator(".model-row-group");
  await expect(group).toHaveCount(1);
  await expect(group).toContainText("2 quantizations");
  await expect(group).not.toContainText("Faster with MTP");

  // Installed-only groups start collapsed; the ladder opens on demand.
  await expect(page.locator(".model-row-quants")).toHaveCount(0);
  await dialog.getByRole("button", { name: /show the 2 quantizations/i }).click();
  await expect(page.locator(".model-row-quants .model-row")).toHaveCount(2);
  const q4 = dialog.locator(".model-row-quant", { hasText: "Q4_K_M" });
  const q8 = dialog.locator(".model-row-quant", { hasText: "Q8_0" });
  await expect(q4).toContainText("Faster with MTP");
  await expect(q8).not.toContainText("Faster with MTP");
});

test("a partial download sits in Downloading with Resume, not under Your models", async ({
  page,
}) => {
  const dialog = await openModelsPage(page, "en");
  const downloading = dialog.locator(".library-section", { hasText: "Downloading" });
  const row = downloading.locator(".model-row", { hasText: "Partial Download" });
  await expect(row).toBeVisible();
  await expect(row.getByRole("button", { name: "Resume download" })).toBeVisible();
  await expect(
    dialog.locator(".library-section", { hasText: "Your models" }).getByText("Partial Download"),
  ).toHaveCount(0);
});

test("a Customs row's Edit info action opens the metadata editor", async ({ page }) => {
  const dialog = await openModelsPage(page, "en", MODELS, {
    open_custom_model_editor: {
      draftId: "draft-1",
      editing: true,
      needsDownload: false,
      detected: {
        source: "https://huggingface.co/o/r/resolve/main/q4.gguf",
        sizeBytes: 1024,
        quant: "Q4_K_M",
        paramsB: 8,
        moe: false,
        contextMax: 8192,
      },
      editable: {
        name: "Qwen3.6 27B Instruct",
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
    },
  });
  const row = dialog.locator(".model-row", { hasText: "Qwen3.6 27B Instruct" });
  await row.getByRole("button", { name: "Edit info" }).click();
  const editor = page.getByRole("dialog", { name: "Edit model info" });
  await expect(editor).toBeVisible();
  await editor.getByRole("button", { name: "Cancel" }).click();
  await expect(editor).toHaveCount(0);
});

test("an empty Models page points to the Catalog", async ({ page }) => {
  const dialog = await openModelsPage(page, "en", [
    MODELS.find((m) => m.spec.id === "never-downloaded"),
  ]);
  await expect(dialog.getByText("No models yet")).toBeVisible();
  await dialog.getByRole("button", { name: "Open the Catalog" }).click();
  await expect(
    page.getByRole("dialog", { name: "Catalog" }).getByRole("heading", { level: 1, name: "Catalog" }),
  ).toBeVisible();
});

test("the fit verdict is a small icon, not a block of text on every row", async ({ page }) => {
  await openModelsPage(page, "fr");
  // ~17px for the verdict glyph, ~31px when the perfect-fit bolt rides along
  // — against the ~145px "Parfaitement adapté" ran to as text.
  const box = await page.locator(".model-row .model-fit").first().boundingBox();
  expect(box!.width).toBeLessThan(40);

  // The wording is one click away rather than gone.
  await page.getByRole("button", { name: /que signifient les icônes/i }).click();
  const legend = infoPopover(page);
  await expect(legend).toContainText("Parfaitement adapté");
  await expect(legend.locator(".fit-legend li")).toHaveCount(5);
  // The bolt that marks the fastest picks is explained here too.
  await expect(legend.locator(".model-fit-bolt")).toHaveCount(1);
});

test("a disk-streamed model explains on hover that it doesn't fit in memory", async ({ page }) => {
  await openModelsPage(page, "en");
  const row = page.locator(".model-row", { hasText: "GPT-OSS 20B" });
  const title = await row.locator(".model-fit").getAttribute("title");
  expect(title).toMatch(/doesn't fit in your memory/i);
  expect(title).toMatch(/can still be used/i);
  expect(title).toMatch(/far slower/i);
});

test("an explainer opened from below the fold stays open, fully on screen", async ({ page }) => {
  await openModelsPage(page, "en");
  // A short window leaves the group row below the fold, so clicking its "i"
  // makes the browser scroll it into view first. That scroll used to reach
  // the close-on-scroll listener and shut the panel in the same breath it
  // opened — invisible to jsdom, which has no scrolling.
  await page.setViewportSize({ width: 1100, height: 520 });
  await page.getByRole("button", { name: /what is a quantization/i }).click();

  const panel = infoPopover(page);
  await expect(panel).toBeVisible();
  await expect(panel).toContainText(/smaller file size/i);
  // Painted on top, not merely present: the Models page sits in the More
  // dialog, so the panel (portalled to <body>) must layer above that too.
  const onTop = await panel.evaluate((el) => {
    const r = el.getBoundingClientRect();
    return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
  });
  expect(onTop, "the explainer is hidden behind the More dialog").toBe(true);

  // These triggers sit at the end of a row, inches from the right edge, so
  // an unclamped panel loses most of its text off-screen.
  const box = (await panel.boundingBox())!;
  const viewport = page.viewportSize()!;
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.y).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(viewport.width);
  expect(box.y + box.height).toBeLessThanOrEqual(viewport.height);
});

test("Escape closes an open explainer, not the More dialog around the page", async ({ page }) => {
  await openModelsPage(page, "en");
  await page.getByRole("button", { name: /what is a quantization/i }).click();
  await expect(infoPopover(page)).toBeVisible();

  await page.keyboard.press("Escape");
  await expect(infoPopover(page)).toHaveCount(0);
  await expect(page.getByRole("dialog", { name: "Models" })).toBeVisible();

  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("a row's actions menu paints above the More dialog it opens from", async ({ page }) => {
  await openModelsPage(page, "en");
  await page.getByRole("button", { name: /more actions for/i }).first().click();

  const menu = page.locator(".model-row-menu");
  await expect(menu).toBeVisible();
  const onTop = await menu.evaluate((el) => {
    const r = el.getBoundingClientRect();
    return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
  });
  expect(onTop, "the row menu is hidden behind the More dialog").toBe(true);
});
