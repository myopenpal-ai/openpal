import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "../i18n";
import CloudDowngradeNotice from "./CloudDowngradeNotice";

describe("CloudDowngradeNotice", () => {
  it("renders nothing when not visible", () => {
    const { container } = render(
      <CloudDowngradeNotice
        visible={false}
        servedModelName="Fast Cloud"
        resetLabel={null}
        onDismiss={vi.fn()}
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it("names the model and the reset time when both are known", () => {
    render(
      <CloudDowngradeNotice
        visible
        servedModelName="Fast Cloud"
        resetLabel="Dec 1, 12:00 AM"
        onDismiss={vi.fn()}
      />,
    );
    const notice = screen.getByRole("status");
    expect(notice).toHaveTextContent(/this reply used Fast Cloud/i);
    expect(notice).toHaveTextContent(/resets Dec 1, 12:00 AM/i);
  });

  it("says only what it knows when there is no reset instant yet", () => {
    render(
      <CloudDowngradeNotice visible servedModelName="Fast Cloud" resetLabel={null} onDismiss={vi.fn()} />,
    );
    const notice = screen.getByRole("status");
    expect(notice).toHaveTextContent(/this reply used Fast Cloud/i);
    expect(notice).not.toHaveTextContent(/resets/i);
  });

  it("still announces an unnamed model rather than staying silent", () => {
    render(<CloudDowngradeNotice visible servedModelName={null} resetLabel={null} onDismiss={vi.fn()} />);
    expect(screen.getByRole("status")).toHaveTextContent(
      /a different model than the one you picked/i,
    );
  });

  it("dismisses through its own labelled button", async () => {
    const user = userEvent.setup();
    const onDismiss = vi.fn();
    render(
      <CloudDowngradeNotice visible servedModelName="Fast Cloud" resetLabel={null} onDismiss={onDismiss} />,
    );
    await user.click(
      screen.getByRole("button", { name: /dismiss the note about which model answered/i }),
    );
    expect(onDismiss).toHaveBeenCalledOnce();
  });
});
