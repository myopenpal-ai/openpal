import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useCloseOnOutside, useCloseOnScroll } from "./Dropdown";
import { CheckIcon, ChevronDownIcon, SearchIcon } from "./WritingToolsIcons";
import { WRITING_TOOL_LANGUAGES } from "../lib/writingToolsLanguages";

/** Breathing room kept between the popover and the window edge. */
const EDGE = 8;
/** Space between the trigger and the popover. */
const GAP = 6;
/** The popover's tallest realistic height (search field + scrollable list),
 * used only to decide whether it opens upward. The list itself scrolls, so a
 * wrong guess never clips anything. */
const MAX_POPOVER_HEIGHT = 360;

/** One selectable row. `id` is `null` for the source picker's "Detect
 * language", which is not a real language id. */
interface LanguageOption {
  id: string | null;
  label: string;
}

/**
 * A searchable, app-styled language picker — the Translate screen's
 * replacement for the two native `<select>` elements (issue #177). The
 * trigger is a button showing the current choice; the popover is portalled to
 * `<body>` and fixed-positioned from the trigger, so the screen's scrolling
 * column can't clip it.
 *
 * Source offers "Detect language" (a `null` value); target does not
 * (`includeDetect={false}`). The current choice is checked in the list, the
 * query filters as the user types, and the popover closes on Escape or an
 * outside click and returns focus to the trigger. Inside, Arrow Up/Down move
 * the active row, Home/End jump to the ends, and Enter picks it.
 */
export default function LanguagePicker({
  ariaLabel,
  value,
  onChange,
  includeDetect,
  disabled,
}: {
  ariaLabel: string;
  value: string | null;
  onChange: (id: string | null) => void;
  includeDetect: boolean;
  disabled: boolean;
}) {
  const { t } = useTranslation();
  const listId = useId();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [pos, setPos] = useState<{
    left: number;
    width: number;
    top: number | null;
    bottom: number | null;
  } | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  const options: LanguageOption[] = includeDetect
    ? [
        { id: null, label: t("writingTools.detectLanguage") },
        ...WRITING_TOOL_LANGUAGES.map((lang) => ({ id: lang.id, label: lang.name })),
      ]
    : WRITING_TOOL_LANGUAGES.map((lang) => ({ id: lang.id, label: lang.name }));

  const needle = query.trim().toLowerCase();
  const filtered = needle
    ? options.filter((option) => option.label.toLowerCase().includes(needle))
    : options;

  const selectedLabel =
    value === null
      ? includeDetect
        ? t("writingTools.detectLanguage")
        : t("writingTools.chooseLanguage")
      : (WRITING_TOOL_LANGUAGES.find((lang) => lang.id === value)?.name ?? value);

  const close = () => {
    setOpen(false);
    setQuery("");
    triggerRef.current?.focus();
  };

  // Escape / outside-click close, with the trigger exempted because the
  // portal puts the panel outside its DOM subtree. A fixed panel has no sane
  // place to point once its anchor scrolls away, so it closes instead — but
  // scrolling the language list inside the panel is not the anchor moving.
  const panelRef = useCloseOnOutside<HTMLDivElement>(open, close, [triggerRef]);
  useCloseOnScroll(open, close, panelRef);

  // A translation starting while the popover is open disables the trigger;
  // close rather than leaving a live menu over a disabled control.
  useEffect(() => {
    if (disabled && open) {
      setOpen(false);
      setQuery("");
    }
  }, [disabled, open]);

  // Focus the search field once the panel is actually in the DOM (`pos` is
  // set by the layout effect a render after `open`, and the portal only
  // mounts then).
  useEffect(() => {
    if (open && pos) searchRef.current?.focus();
  }, [open, pos]);

  // Place the panel under the trigger (or above it when the viewport is
  // short), clamped inside the window on both axes.
  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const rect = triggerRef.current?.getBoundingClientRect();
    if (!rect) return;
    const width = rect.width;
    const left = Math.min(
      Math.max(EDGE, rect.left),
      Math.max(EDGE, window.innerWidth - width - EDGE),
    );
    const openUpward = window.innerHeight - rect.bottom < MAX_POPOVER_HEIGHT + EDGE;
    setPos({
      left,
      width,
      top: openUpward ? null : rect.bottom + GAP,
      bottom: openUpward ? window.innerHeight - rect.top + GAP : null,
    });
  }, [open]);

  const toggle = () => {
    if (disabled) return;
    if (open) {
      close();
      return;
    }
    // Start with the current choice active, so Enter re-picks what is checked.
    setActiveIndex(
      Math.max(
        0,
        options.findIndex((option) => option.id === value),
      ),
    );
    setQuery("");
    setOpen(true);
  };

  const choose = (id: string | null) => {
    onChange(id);
    setOpen(false);
    setQuery("");
    triggerRef.current?.focus();
  };

  const onSearchKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((index) => Math.min(filtered.length - 1, index + 1));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((index) => Math.max(0, index - 1));
    } else if (event.key === "Home") {
      event.preventDefault();
      setActiveIndex(0);
    } else if (event.key === "End") {
      event.preventDefault();
      setActiveIndex(Math.max(0, filtered.length - 1));
    } else if (event.key === "Enter") {
      event.preventDefault();
      const option = filtered[activeIndex];
      if (option) choose(option.id);
    }
  };

  // Keep the active row in view as the keyboard moves through a long list.
  // (`scrollIntoView` is absent in jsdom; optional-call keeps unit tests safe.)
  useEffect(() => {
    if (!open) return;
    panelRef.current
      ?.querySelector<HTMLElement>(`[data-language-index="${activeIndex}"]`)
      ?.scrollIntoView?.({ block: "nearest" });
  }, [activeIndex, open]);

  const activeOption = filtered[activeIndex];

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className="writing-tools-lang-trigger"
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={selectedLabel}
        disabled={disabled}
        onClick={toggle}
      >
        <span className="writing-tools-lang-value">{selectedLabel}</span>
        <ChevronDownIcon className="writing-tools-lang-icon" />
      </button>
      {open &&
        pos &&
        createPortal(
          <div
            ref={panelRef}
            className="writing-tools-lang-popover"
            style={{
              left: pos.left,
              width: pos.width,
              top: pos.top ?? "auto",
              bottom: pos.bottom ?? "auto",
            }}
          >
            <div className="writing-tools-lang-search-wrap">
              <SearchIcon className="writing-tools-lang-search-icon" />
              <input
                ref={searchRef}
                type="text"
                className="writing-tools-lang-search"
                role="combobox"
                aria-label={t("writingTools.searchLanguages")}
                aria-autocomplete="list"
                aria-controls={listId}
                aria-expanded
                aria-activedescendant={
                  activeOption && filtered.length > 0
                    ? `${listId}-option-${activeIndex}`
                    : undefined
                }
                placeholder={t("writingTools.searchLanguages")}
                value={query}
                onChange={(event) => {
                  setQuery(event.target.value);
                  setActiveIndex(0);
                }}
                onKeyDown={onSearchKeyDown}
              />
            </div>
            <div className="writing-tools-lang-list" id={listId} role="listbox" aria-label={ariaLabel}>
              {filtered.length === 0 ? (
                <p className="writing-tools-lang-empty" role="status">
                  {t("writingTools.noMatchingLanguage")}
                </p>
              ) : (
                filtered.map((option, index) => {
                  const selected = option.id === value;
                  return (
                    <button
                      key={option.id ?? "__detect__"}
                      type="button"
                      id={`${listId}-option-${index}`}
                      data-language-index={index}
                      className={`writing-tools-lang-option${selected ? " is-selected" : ""}${
                        index === activeIndex ? " is-active" : ""
                      }`}
                      role="option"
                      aria-selected={selected}
                      // The search field keeps focus; the row is a click target
                      // and the arrow keys drive `activeIndex`, not DOM focus.
                      tabIndex={-1}
                      onMouseEnter={() => setActiveIndex(index)}
                      onClick={() => choose(option.id)}
                    >
                      <span className="writing-tools-lang-check" aria-hidden="true">
                        {selected && <CheckIcon className="writing-tools-lang-check-icon" />}
                      </span>
                      <span className="writing-tools-lang-option-label">{option.label}</span>
                    </button>
                  );
                })
              )}
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
