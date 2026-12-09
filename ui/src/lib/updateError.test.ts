import { describe, expect, it } from "vitest";
import { updateCheckErrorMessage } from "./updateError";

describe("updateCheckErrorMessage", () => {
  it("localises the no-package code", () => {
    expect(
      updateCheckErrorMessage({
        code: "noPackage",
        message: "There's no update package for this Mac yet. Please try again later.",
      }),
    ).toBe("There's no update package for this Mac yet. Please try again later.");
  });

  it("falls back to the Rust message for other codes", () => {
    expect(
      updateCheckErrorMessage({
        code: "other",
        message: "Couldn't check for updates. Check your internet connection and try again.",
      }),
    ).toBe("Couldn't check for updates. Check your internet connection and try again.");
  });

  it("keeps the old behaviour for plain string rejections", () => {
    expect(updateCheckErrorMessage("Cancelled.")).toBe("Cancelled.");
  });
});
