import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { beforeEach, describe, expect, it } from "vitest";
import i18n from "../i18n";
import { resetTimeLabel } from "./format";
import {
  downgradeNoticeCopy,
  SERVED_CLOUD_MODEL_BY_REASON,
  servedModelIdFor,
} from "./downgrade";

const contractDir = join(
  dirname(fileURLToPath(import.meta.url)),
  "../../../crates/core/tests/contract/v1",
);

beforeEach(() => {
  void i18n.changeLanguage("en");
});

describe("servedModelIdFor", () => {
  it("maps the one substitution the backend makes", () => {
    expect(servedModelIdFor("pro-daily-cap")).toBe("openpal/fast-cloud");
  });

  it("is null for a reason this build doesn't know, so the notice stays unnamed rather than wrong", () => {
    expect(servedModelIdFor("some-future-reason")).toBeNull();
    expect(servedModelIdFor("")).toBeNull();
    expect(servedModelIdFor(null)).toBeNull();
    expect(servedModelIdFor(undefined)).toBeNull();
  });
});

describe("SERVED_CLOUD_MODEL_BY_REASON", () => {
  // Reads the vendored contract fixture the same way styles/contrast.test.ts
  // reads CSS: the mapping is only a fallback for a backend that sends the
  // header without the stream's `model` field, but a catalog rename would
  // silently turn it into a guess, and no other test would notice.
  it("names only catalog ids the vendored catalog still offers", () => {
    const catalog = JSON.parse(
      readFileSync(join(contractDir, "cloud_models.json"), "utf8"),
    ) as { id: string }[];
    const ids = new Set(catalog.map((model) => model.id));
    for (const [reason, id] of Object.entries(SERVED_CLOUD_MODEL_BY_REASON)) {
      expect(ids.has(id), `${reason} → ${id} is not in the vendored catalog`).toBe(true);
    }
  });
});

describe("downgradeNoticeCopy", () => {
  const catalog = [
    { id: "openpal/balanced-cloud", name: "Balanced Cloud" },
    { id: "openpal/fast-cloud", name: "Fast Cloud" },
  ];
  const NOW = Date.parse("2026-12-01T00:00:00Z");
  const entry = (reason: string, servedModelId: string | null = null) => ({
    reason,
    servedModelId,
  });

  it("says nothing at all for a conversation that was never downgraded", () => {
    expect(downgradeNoticeCopy(undefined, catalog, "2026-12-02T00:00:00Z", NOW)).toEqual({
      servedModelName: null,
      resetLabel: null,
    });
  });

  it("prefers the stream's own model id over the reason table", () => {
    const copy = downgradeNoticeCopy(
      entry("pro-daily-cap", "openpal/balanced-cloud"),
      catalog,
      null,
      NOW,
    );
    expect(copy.servedModelName).toBe("Balanced Cloud");
  });

  it("falls back to the reason table when the stream didn't name its model", () => {
    expect(downgradeNoticeCopy(entry("pro-daily-cap"), catalog, null, NOW).servedModelName).toBe(
      "Fast Cloud",
    );
  });

  it("won't print a machine id for a model the catalog doesn't know", () => {
    const copy = downgradeNoticeCopy(
      entry("some-future-reason", "openpal/unknown"),
      catalog,
      null,
      NOW,
    );
    expect(copy.servedModelName).toBeNull();
  });

  it("labels the reset instant only while it is still ahead", () => {
    // Formatting itself is `format.test.ts`'s job (it pins the zone); here the
    // point is that a future instant is passed through rather than dropped.
    expect(
      downgradeNoticeCopy(entry("pro-daily-cap"), catalog, "2026-12-01T01:00:00Z", NOW).resetLabel,
    ).toBe(resetTimeLabel("2026-12-01T01:00:00Z"));
  });

  it("drops a stale instant instead of printing a reset that already happened", () => {
    expect(
      downgradeNoticeCopy(entry("pro-daily-cap"), catalog, "2026-11-30T00:00:00Z", NOW).resetLabel,
    ).toBeNull();
  });

  it("drops an unparseable instant too", () => {
    expect(
      downgradeNoticeCopy(entry("pro-daily-cap"), catalog, "not-a-date", NOW).resetLabel,
    ).toBeNull();
  });

  it("works with the catalog still loading — no name, but still a notice", () => {
    expect(downgradeNoticeCopy(entry("pro-daily-cap"), null, null, NOW)).toEqual({
      servedModelName: null,
      resetLabel: null,
    });
  });
});
