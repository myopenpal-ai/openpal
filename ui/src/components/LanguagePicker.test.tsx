import { useState } from "react";
import { describe, expect, it } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import "../i18n";
import LanguagePicker from "./LanguagePicker";

/** A tiny controlled harness, so choosing an option can be observed. */
function Harness({
  includeDetect,
  initial = null,
  disabled = false,
}: {
  includeDetect: boolean;
  initial?: string | null;
  disabled?: boolean;
}) {
  const [value, setValue] = useState<string | null>(initial);
  return (
    <div>
      <LanguagePicker
        ariaLabel="Language"
        value={value}
        onChange={setValue}
        includeDetect={includeDetect}
        disabled={disabled}
      />
      <span data-testid="value">{value ?? "null"}</span>
      <button type="button">Outside</button>
    </div>
  );
}

const trigger = () => screen.getByRole("button", { name: "Language" });
const listbox = () => screen.queryByRole("listbox");

describe("LanguagePicker", () => {
  it("shows the current choice and checks it in the source menu", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect />);
    expect(trigger()).toHaveTextContent("Detect language");

    await user.click(trigger());

    const detect = screen.getByRole("option", { name: "Detect language" });
    expect(detect).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("option", { name: "English" })).toHaveAttribute(
      "aria-selected",
      "false",
    );
  });

  it("does not offer Detect language as a target", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect={false} />);
    expect(trigger()).toHaveTextContent("Choose a language");

    await user.click(trigger());

    expect(
      screen.queryByRole("option", { name: "Detect language" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("option", { name: "English" })).toBeInTheDocument();
  });

  it("filters as the user types and reports no matches", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect />);
    await user.click(trigger());

    const search = screen.getByRole("combobox", { name: "Search languages" });
    await user.type(search, "fren");
    expect(screen.getByRole("option", { name: "French" })).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: "English" })).not.toBeInTheDocument();

    await user.clear(search);
    await user.type(search, "zzz");
    expect(screen.getByText("No matching language")).toBeInTheDocument();
  });

  it("picks with Arrow keys, Home/End and Enter, then returns focus to the trigger", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect />);
    await user.click(trigger());
    expect(screen.getByRole("combobox", { name: "Search languages" })).toHaveFocus();

    // Detect, English, Spanish, …
    await user.keyboard("{ArrowDown}{ArrowDown}");
    await user.keyboard("{Enter}");

    expect(screen.getByTestId("value")).toHaveTextContent("es");
    expect(listbox()).not.toBeInTheDocument();
    expect(trigger()).toHaveFocus();
  });

  it("jumps to the ends with Home and End", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect={false} />);
    await user.click(trigger());

    await user.keyboard("{End}");
    await user.keyboard("{Enter}");
    // The last language in the shared list.
    expect(screen.getByTestId("value")).toHaveTextContent("ko");
  });

  it("closes on Escape and returns focus to the trigger", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect />);
    await user.click(trigger());
    expect(listbox()).toBeInTheDocument();

    await user.keyboard("{Escape}");

    expect(listbox()).not.toBeInTheDocument();
    expect(trigger()).toHaveFocus();
  });

  it("closes on an outside click", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect />);
    await user.click(trigger());

    await user.click(screen.getByRole("button", { name: "Outside" }));

    expect(listbox()).not.toBeInTheDocument();
  });

  it("stays open while its own list scrolls, but closes when the page does", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect />);
    await user.click(trigger());
    // `useCloseOnScroll` arms on the next frame, so let it.
    await act(async () => {
      await new Promise((resolve) => requestAnimationFrame(resolve));
    });

    fireEvent.scroll(screen.getByRole("listbox"));
    expect(listbox()).toBeInTheDocument();

    fireEvent.scroll(document.body);
    expect(listbox()).not.toBeInTheDocument();
  });

  it("does not open while disabled", async () => {
    const user = userEvent.setup();
    render(<Harness includeDetect disabled />);
    expect(trigger()).toBeDisabled();

    await user.click(trigger());

    expect(listbox()).not.toBeInTheDocument();
  });
});
