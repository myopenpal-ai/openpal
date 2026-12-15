import { expect, test, type Page } from "@playwright/test";
import { mockTauriIpc } from "./support/tauriMock";
import { freshInstallResponses } from "./support/fixtures";

/**
 * Live voice typing in the composer, driven end to end: the mic starts a
 * dictation, the plugin streams `partial`/`final` events back over the Tauri
 * Channel, and only the finals may land in the draft — a partial is a preview
 * (the strip under the composer), so a revised hypothesis can never duplicate
 * or retract text the user already sees.
 *
 * The plugin's own side of this contract is covered by
 * `plugins/speech/tests/test_ws.py`; this spec plays the backend's part for the
 * half that only exists in the UI.
 */

interface Harness {
  calls: { cmd: string; args: Record<string, unknown> }[];
  stream: { send: (event: unknown) => void; end: () => void } | null;
}

async function openComposerWithVoice(page: Page) {
  const base = freshInstallResponses();
  await mockTauriIpc(page, {
    ...base,
    get_settings: {
      ...(base.get_settings as Record<string, unknown>),
      onboardingCompleted: true,
      userName: "Ada",
      language: "en",
    },
    get_engine_status: {
      type: "running",
      data: { modelId: "tiny", port: 8080, diskSlow: false, autoUnloadAt: null },
    },
    // The mic button only exists once a `stt` plugin is installed, and is only
    // usable once that plugin is enabled, set up and its service is running.
    list_plugins: [
      {
        id: "speech",
        name: "Voice",
        description: "Read aloud and voice typing",
        version: "0.9.0",
        author: "OpenPal",
        capabilities: ["tts", "stt"],
        enabled: true,
        setup: { type: "ready" },
        service: { type: "running", data: { port: 8090 } },
        hasChat: false,
        experimental: false,
      },
    ],
    stop_dictation: null,
  });

  // tauriMock.ts has no Channel wire protocol, so this adds the minimum the
  // `@tauri-apps/api` Channel needs (same shape as injection-review.spec.ts).
  // `transcribe_speech` stays pending until the test ends the stream.
  await page.addInitScript(() => {
    type Frame = { index: number; message?: unknown; end?: boolean };
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown) => Promise<unknown>;
          transformCallback: (callback: (frame: Frame) => void) => number;
          unregisterCallback: (id: number) => void;
        };
      }
    ).__TAURI_INTERNALS__;
    const callbacks = new Map<number, (frame: Frame) => void>();
    let nextId = 1;
    internals.transformCallback = (callback) => {
      const id = nextId++;
      callbacks.set(id, callback);
      return id;
    };
    internals.unregisterCallback = (id) => void callbacks.delete(id);

    const harness: Harness = { calls: [], stream: null };
    (window as unknown as { __e2e: Harness }).__e2e = harness;

    const invoke = internals.invoke;
    internals.invoke = (cmd, args) => {
      harness.calls.push({ cmd, args: JSON.parse(JSON.stringify(args ?? {})) });
      if (cmd !== "transcribe_speech") return invoke(cmd, args);
      const channel = (args as { onEvent: { id: number } }).onEvent.id;
      let index = 0;
      return new Promise((resolve) => {
        harness.stream = {
          send: (message) => callbacks.get(channel)?.({ index: index++, message }),
          end: () => {
            callbacks.get(channel)?.({ index: index++, end: true });
            resolve(null);
          },
        };
      });
    };
  });

  await page.goto("/");
  await expect(page.getByRole("heading", { name: /Hi, Ada/ })).toBeVisible();
}

const harness = (page: Page) =>
  page.evaluate(() => (window as unknown as { __e2e: Harness }).__e2e);

const emit = (page: Page, event: unknown) =>
  page.evaluate((e) => (window as unknown as { __e2e: Harness }).__e2e.stream!.send(e), event);

const endStream = (page: Page) =>
  page.evaluate(() => (window as unknown as { __e2e: Harness }).__e2e.stream!.end());

const mic = (page: Page) => page.getByRole("button", { name: /Type by talking|Listening/ });
const composer = (page: Page) => page.getByRole("textbox", { name: "Message" });

test("a dictation shows its partial in the strip and types only the final", async ({ page }) => {
  await openComposerWithVoice(page);

  await mic(page).click();
  await expect.poll(async () => (await harness(page)).stream !== null).toBe(true);
  // The command carries no text: the plugin decides what it heard.
  expect((await harness(page)).calls.some((c) => c.cmd === "transcribe_speech")).toBe(true);

  // The mic now reads as recording, and the strip says something before any
  // word arrives (a silent strip would look broken for the first second).
  await expect(page.getByRole("button", { name: "Listening (click to stop)" })).toBeVisible();
  await expect(page.getByText("Hearing you…")).toBeVisible();

  await emit(page, { type: "ready", data: { model: "base", language: "en", sampleRate: 16000 } });
  await emit(page, { type: "vad", data: { speech: true, level: 0.2 } });
  await emit(page, { type: "partial", data: { text: "hello there my", stable: 2 } });

  // Two words agreed by two decodes are solid; the rest is still in flux.
  await expect(page.locator(".composer-dictation-stable")).toHaveText("hello there");
  await expect(page.locator(".composer-dictation-volatile")).toHaveText("my");
  // Nothing of that preview is in the message yet.
  await expect(composer(page)).toHaveValue("");

  await emit(page, { type: "final", data: { seg: 0, text: "Hello there." } });
  await expect(composer(page)).toHaveValue("Hello there.");
  // The preview cleared for that segment, so the strip falls back to its
  // idle line rather than showing the text the draft already has.
  await expect(page.getByText("Hearing you…")).toBeVisible();

  // A revised partial must not touch the draft.
  await emit(page, { type: "partial", data: { text: "my friend", stable: 0 } });
  await expect(composer(page)).toHaveValue("Hello there.");

  await emit(page, { type: "final", data: { seg: 1, text: "How are you?" } });
  await expect(composer(page)).toHaveValue("Hello there. How are you?");

  // The stop button asks the plugin to finish, then the session ends by itself.
  await mic(page).click();
  await expect
    .poll(async () => (await harness(page)).calls.filter((c) => c.cmd === "stop_dictation").length)
    .toBe(1);

  await emit(page, {
    type: "done",
    data: { reason: "silence", text: "Hello there. How are you?" },
  });
  await endStream(page);

  // The button resets and the strip is gone. `done` carries the whole
  // transcript, and the UI must NOT append it: it would duplicate the finals.
  await expect(page.getByRole("button", { name: "Type by talking" })).toBeVisible();
  await expect(page.locator(".composer-dictation")).toHaveCount(0);
  await expect(composer(page)).toHaveValue("Hello there. How are you?");
});

test("a dictation that ends itself after silence resets the composer", async ({ page }) => {
  await openComposerWithVoice(page);

  await mic(page).click();
  await expect.poll(async () => (await harness(page)).stream !== null).toBe(true);
  await emit(page, { type: "ready", data: { model: "base", language: "en", sampleRate: 16000 } });
  await emit(page, { type: "final", data: { seg: 0, text: "Note to self." } });
  await expect(composer(page)).toHaveValue("Note to self.");

  // The plugin's own auto-finish: the user never touched the mic again, so
  // the button has to come back on its own.
  await emit(page, { type: "done", data: { reason: "silence", text: "Note to self." } });
  await endStream(page);
  await expect(page.getByRole("button", { name: "Type by talking" })).toBeVisible();
  await expect(composer(page)).toHaveValue("Note to self.");
});

test("a failed dictation leaves the draft alone and resets the button", async ({ page }) => {
  await openComposerWithVoice(page);

  await composer(page).fill("Already typed");
  await mic(page).click();
  await expect.poll(async () => (await harness(page)).stream !== null).toBe(true);

  // What the backend does when the microphone never opened: the command
  // rejects, and the composer must simply go back to how it was.
  await endStream(page);
  await expect(page.getByRole("button", { name: "Type by talking" })).toBeVisible();
  await expect(page.locator(".composer-dictation")).toHaveCount(0);
  await expect(composer(page)).toHaveValue("Already typed");
});
