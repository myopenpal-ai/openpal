import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import i18n from "../i18n";
import CloudBetaNotice from "./CloudBetaNotice";

const RETENTION_KEY = "chatView.cloudBeta.retention";

describe("CloudBetaNotice", () => {
  beforeEach(() => {
    void i18n.changeLanguage("en");
  });

  afterEach(() => {
    // Back to "the sentence doesn't exist yet", the shipped state.
    i18n.addResource("en", "translation", RETENTION_KEY, "");
  });

  it("renders nothing when not visible", () => {
    const { container } = render(<CloudBetaNotice visible={false} />);
    expect(container).toBeEmptyDOMElement();
  });

  it("shows the beta label alone while the retention sentence doesn't exist", () => {
    render(<CloudBetaNotice visible />);
    const notice = screen.getByRole("note");
    expect(notice.textContent?.trim()).toBe("Cloud chat is in beta.");
  });

  it("adds the retention sentence once it exists, with no code change", () => {
    i18n.addResource(
      "en",
      "translation",
      RETENTION_KEY,
      "Cloud replies are kept for 30 days.",
    );
    render(<CloudBetaNotice visible />);
    const notice = screen.getByRole("note");
    expect(notice).toHaveTextContent(/Cloud chat is in beta\./);
    expect(notice).toHaveTextContent(/kept for 30 days/);
  });

  it("has no dismiss control and no link — a bare chip with a dead target is worse than neither", () => {
    render(<CloudBetaNotice visible />);
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.queryByRole("link")).toBeNull();
  });
});
