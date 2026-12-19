import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { api } from "../lib/api";
import { FIT_BADGE, roughFitLabel } from "../lib/format";
import CustomModelMetadataDialog from "../components/CustomModelMetadataDialog";
import type {
  CustomModelPrefill,
  HfFileRef,
  HfModelSummary,
  HfSortKey,
  InterestModelInfo,
} from "../lib/types";
import { useStore } from "../state/store";
import ModelPage from "./discover/ModelPage";
import {
  activeFilterCount,
  EMPTY_FILTERS,
  isRepoId,
  matchesFilters,
  quantOptions,
  serverSearchQuery,
  SORT_OPTIONS,
  toggleQuant,
  type DiscoverFilters,
} from "./discover/filters";

const SEARCH_DEBOUNCE_MS = 400;

const LICENSE_SUGGESTIONS = [
  "apache-2.0",
  "mit",
  "llama3.2",
  "llama3.1",
  "gemma",
  "cc-by-4.0",
  "other",
];

function formatCount(n: number | null): string {
  if (n === null) return "-";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${Math.round(n / 1000)}K`;
  return String(n);
}

function splitRepoId(repoId: string): { owner: string; name: string } {
  const slash = repoId.indexOf("/");
  return slash === -1
    ? { owner: repoId, name: repoId }
    : { owner: repoId.slice(0, slash), name: repoId.slice(slash + 1) };
}

function formatDate(iso: string | null): string {
  if (!iso) return "-";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "-";
  return date.toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
}

function isEditableTarget(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    target.closest("input, textarea, select, [contenteditable='true']") !== null
  );
}

export default function Discover() {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<HfSortKey>("trending");
  const [filters, setFilters] = useState<DiscoverFilters>(EMPTY_FILTERS);
  const [view, setView] = useState<"table" | "cards">("table");
  const [results, setResults] = useState<HfModelSummary[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loadMoreError, setLoadMoreError] = useState<string | null>(null);
  const [retryTick, setRetryTick] = useState(0);
  const [activeIndex, setActiveIndex] = useState(0);
  const [openRepoId, setOpenRepoId] = useState<string | null>(null);
  const [interestOpen, setInterestOpen] = useState(false);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [interest, setInterest] = useState<InterestModelInfo[]>([]);
  const [prefill, setPrefill] = useState<CustomModelPrefill | null>(null);

  const refreshModels = useStore((s) => s.refreshModels);
  const startDownload = useStore((s) => s.startDownload);
  const setNotice = useStore((s) => s.setNotice);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);
  const searchRef = useRef<HTMLInputElement | null>(null);
  const filterButtonRef = useRef<HTMLButtonElement | null>(null);
  const filterPopoverRef = useRef<HTMLDivElement | null>(null);
  const restoreScrollRef = useRef<number | null>(null);

  const refreshInterest = async () => {
    try {
      setInterest(await api.listInterestModels());
    } catch (err: unknown) {
      setNotice(String(err));
    }
  };

  useEffect(() => {
    void api.listInterestModels().then(setInterest).catch((err: unknown) => setNotice(String(err)));
  }, [setNotice]);

  const addInterest = async (entry: HfFileRef) => {
    try {
      await api.addInterestModel(entry);
      await refreshInterest();
    } catch (err: unknown) {
      setNotice(String(err));
    }
  };

  const removeInterest = async (entry: HfFileRef) => {
    try {
      await api.removeInterestModel(entry);
      await refreshInterest();
    } catch (err: unknown) {
      setNotice(String(err));
    }
  };

  const downloadFromInterest = async (entry: HfFileRef) => {
    try {
      setPrefill(await api.previewHfCustomModel(entry));
    } catch (err: unknown) {
      setNotice(String(err));
    }
  };

  const { author: authorFilter, license: licenseFilter } = filters;

  // Tauri invokes aren't cancellable. Every search/page fetch is stamped with
  // a sequence token and stale responses are dropped. Client-side filter
  // changes are deliberately not dependencies here: they never fetch.
  const requestSeq = useRef(0);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    const seq = ++requestSeq.current;
    setLoading(true);
    setError(null);
    setLoadMoreError(null);
    setLoadingMore(false);
    setActiveIndex(0);
    const timer = window.setTimeout(() => {
      const serverFilters: DiscoverFilters = {
        ...EMPTY_FILTERS,
        author: authorFilter,
        license: licenseFilter,
      };
      void api
        .searchHfHub(serverSearchQuery(query, sort, serverFilters, null))
        .then((page) => {
          if (!alive.current || seq !== requestSeq.current) return;
          setResults(page.models);
          setNextCursor(page.nextCursor);
        })
        .catch((err: unknown) => {
          if (!alive.current || seq !== requestSeq.current) return;
          setResults([]);
          setNextCursor(null);
          setError(String(err));
        })
        .finally(() => {
          if (!alive.current || seq !== requestSeq.current) return;
          setLoading(false);
        });
    }, SEARCH_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [query, sort, authorFilter, licenseFilter, retryTick]);

  const loadMore = () => {
    if (loadingMore || loading || !nextCursor) return;
    setLoadingMore(true);
    setLoadMoreError(null);
    const seq = ++requestSeq.current;
    const serverFilters: DiscoverFilters = {
      ...EMPTY_FILTERS,
      author: authorFilter,
      license: licenseFilter,
    };
    void api
      .searchHfHub(serverSearchQuery(query, sort, serverFilters, nextCursor))
      .then((page) => {
        if (!alive.current || seq !== requestSeq.current) return;
        setResults((prev) => [...prev, ...page.models]);
        setNextCursor(page.nextCursor);
      })
      .catch((err: unknown) => {
        if (!alive.current || seq !== requestSeq.current) return;
        setLoadMoreError(String(err));
      })
      .finally(() => {
        if (!alive.current || seq !== requestSeq.current) return;
        setLoadingMore(false);
      });
  };

  const visibleResults = useMemo(
    () => results.filter((m) => matchesFilters(m, filters)),
    [results, filters],
  );
  const quants = useMemo(() => quantOptions(results), [results]);
  const licenses = useMemo(() => {
    const all = new Set(LICENSE_SUGGESTIONS);
    for (const m of results) if (m.license) all.add(m.license);
    if (filters.license) all.add(filters.license);
    return [...all].sort();
  }, [results, filters.license]);

  useEffect(() => {
    setActiveIndex((i) => Math.min(i, Math.max(0, visibleResults.length - 1)));
  }, [visibleResults.length]);

  // Infinite scroll: one sentinel below the rows; suspended while a model
  // page is open. If client-side filters hide every loaded row, the explicit
  // "Load more" button below is the only way to widen — we never auto-fetch
  // page after page looking for a match.
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    const node = sentinelRef.current;
    if (!node || openRepoId) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries[0]?.isIntersecting) loadMore();
      },
      { rootMargin: "600px" },
    );
    observer.observe(node);
    return () => observer.disconnect();
  });

  const openModel = (repoId: string, index?: number) => {
    restoreScrollRef.current = scrollRef.current?.scrollTop ?? 0;
    if (index !== undefined) setActiveIndex(index);
    setFiltersOpen(false);
    setOpenRepoId(repoId);
  };

  const goBack = () => setOpenRepoId(null);

  useLayoutEffect(() => {
    if (!openRepoId && restoreScrollRef.current !== null) {
      if (scrollRef.current) scrollRef.current.scrollTop = restoreScrollRef.current;
      restoreScrollRef.current = null;
      listRef.current?.focus({ preventScroll: true });
    }
  }, [openRepoId]);

  useEffect(() => {
    const onKeyDown = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        // A metadata dialog stacked on top owns Escape; don't navigate the
        // browser underneath it. MoreDialog listens in the bubble phase and
        // stops Escape from reaching window listeners, so handling a popover
        // or the model-page back action has to happen in the capture phase.
        if (prefill) return;
        if (filtersOpen) {
          e.preventDefault();
          e.stopPropagation();
          setFiltersOpen(false);
          filterButtonRef.current?.focus();
          return;
        }
        if (openRepoId) {
          e.preventDefault();
          e.stopPropagation();
          goBack();
        }
        return;
      }
      if (
        e.key === "/" &&
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey &&
        !filtersOpen &&
        !openRepoId &&
        !isEditableTarget(e.target)
      ) {
        e.preventDefault();
        searchRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [filtersOpen, openRepoId, prefill]);

  useEffect(() => {
    if (!filtersOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (
        target &&
        !filterPopoverRef.current?.contains(target) &&
        !filterButtonRef.current?.contains(target)
      ) {
        setFiltersOpen(false);
      }
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [filtersOpen]);

  const moveActive = (next: number) => {
    if (visibleResults.length === 0) return;
    const clamped = Math.max(0, Math.min(next, visibleResults.length - 1));
    setActiveIndex(clamped);
    window.requestAnimationFrame(() => {
      document.getElementById(`discover-row-${clamped}`)?.scrollIntoView?.({ block: "nearest" });
    });
  };

  const onListKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      moveActive(activeIndex + 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      moveActive(activeIndex - 1);
    } else if (e.key === "Home") {
      e.preventDefault();
      moveActive(0);
    } else if (e.key === "End") {
      e.preventDefault();
      moveActive(visibleResults.length - 1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const model = visibleResults[activeIndex];
      if (model) openModel(model.repoId, activeIndex);
    }
  };

  const onSearchKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" && visibleResults.length > 0) {
      e.preventDefault();
      modelFocusList();
    } else if (e.key === "Enter" && isRepoId(query)) {
      e.preventDefault();
      openModel(query.trim());
    }
  };

  const modelFocusList = () => {
    setActiveIndex(0);
    listRef.current?.focus();
  };

  const onSearchPaste = (e: ClipboardEvent<HTMLInputElement>) => {
    const pasted = e.clipboardData.getData("text");
    if (isRepoId(pasted)) {
      e.preventDefault();
      openModel(pasted.trim());
    }
  };

  const activeFilters = activeFilterCount(filters);
  const selected = visibleResults[activeIndex] ?? null;
  const serverFilterActive = filters.author.trim() !== "" || filters.license !== "";
  const clientFilterActive =
    filters.minParams.trim() !== "" ||
    filters.maxParams.trim() !== "" ||
    filters.minSize.trim() !== "" ||
    filters.maxSize.trim() !== "" ||
    filters.quants.length > 0 ||
    filters.fitOnly ||
    filters.vision ||
    filters.moe;

  return (
    <div className="discover">
      <div className="discover-scroll" ref={scrollRef}>
        <div className="discover-col">
          {openRepoId ? (
            <ModelPage
              key={openRepoId}
              repoId={openRepoId}
              onBack={goBack}
              interest={interest}
              onAddInterest={addInterest}
              onRemoveInterest={removeInterest}
              onDownload={(entry) => void downloadFromInterest(entry)}
            />
          ) : (
            <>
              <header className="discover-head">
                <h1>{t("discover.title")}</h1>
                <p>{t("discover.subtitle")}</p>
              </header>

              <div className="discover-controls">
                <input
                  ref={searchRef}
                  className="discover-search"
                  type="text"
                  aria-label={t("discover.searchLabel")}
                  placeholder={t("discover.searchPlaceholder")}
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  onKeyDown={onSearchKeyDown}
                  onPaste={onSearchPaste}
                />
                <select
                  className="settings-select"
                  aria-label={t("discover.sortLabel")}
                  value={sort}
                  onChange={(e) => setSort(e.target.value as HfSortKey)}
                >
                  {SORT_OPTIONS.map((key) => (
                    <option key={key} value={key}>
                      {t(`discover.sort.${key}`)}
                    </option>
                  ))}
                </select>
                <div className="discover-filter-anchor">
                  <button
                    ref={filterButtonRef}
                    className={`btn-quiet discover-filters-button${filtersOpen ? " is-open" : ""}`}
                    aria-expanded={filtersOpen}
                    aria-controls="discover-filters"
                    onClick={() => setFiltersOpen((open) => !open)}
                  >
                    {t("discover.filters")}
                    {activeFilters > 0 && (
                      <span className="discover-count-badge">{activeFilters}</span>
                    )}
                  </button>
                  {filtersOpen && (
                    <FilterPopover
                      ref={filterPopoverRef}
                      filters={filters}
                      onChange={setFilters}
                      onClear={() => setFilters(EMPTY_FILTERS)}
                      licenses={licenses}
                      quants={quants}
                    />
                  )}
                </div>
                <button
                  className={`btn-quiet discover-interest-button${interestOpen ? " is-open" : ""}`}
                  aria-expanded={interestOpen}
                  onClick={() => setInterestOpen((open) => !open)}
                >
                  {t("discover.savedButton", { count: interest.length })}
                </button>
                <div className="discover-view-toggle" role="group" aria-label={t("discover.view.label")}>
                  <button
                    className={view === "table" ? "is-active" : ""}
                    aria-pressed={view === "table"}
                    onClick={() => setView("table")}
                  >
                    {t("discover.view.compact")}
                  </button>
                  <button
                    className={view === "cards" ? "is-active" : ""}
                    aria-pressed={view === "cards"}
                    onClick={() => setView("cards")}
                  >
                    {t("discover.view.cards")}
                  </button>
                </div>
              </div>

              {activeFilters > 0 && (
                <div className="discover-active-filters">
                  <span>{t("discover.activeFilters", { count: activeFilters })}</span>
                  <button className="btn-quiet" onClick={() => setFilters(EMPTY_FILTERS)}>
                    {t("discover.clearFilters")}
                  </button>
                </div>
              )}

              {interestOpen && (
                <InterestList
                  entries={interest}
                  onDownload={(entry) => void downloadFromInterest(entry)}
                  onRemove={(entry) => void removeInterest(entry)}
                />
              )}

              {error && (
                <div className="discover-state-panel" role="alert">
                  <p>{error}</p>
                  <button className="btn-quiet" onClick={() => setRetryTick((n) => n + 1)}>
                    {t("discover.retry")}
                  </button>
                </div>
              )}

              {loading ? (
                <p className="discover-status" role="status">
                  {t("discover.looking")}
                </p>
              ) : error ? null : results.length === 0 ? (
                <div className="discover-empty" role="status">
                  <p>{t("discover.emptyResults")}</p>
                </div>
              ) : visibleResults.length === 0 ? (
                <div className="discover-empty" role="status">
                  <p>{t("discover.emptyClientFilters")}</p>
                  <div className="discover-state-actions">
                    {nextCursor && (
                      <button className="btn-quiet" disabled={loadingMore} onClick={loadMore}>
                        {loadingMore ? t("discover.loadingMore") : t("discover.loadMore")}
                      </button>
                    )}
                    {activeFilters > 0 && (
                      <button className="btn-quiet" onClick={() => setFilters(EMPTY_FILTERS)}>
                        {t("discover.clearFilters")}
                      </button>
                    )}
                  </div>
                </div>
              ) : (
                <>
                  {serverFilterActive || clientFilterActive ? (
                    <p className="discover-filter-scope">{t("discover.filter.scope")}</p>
                  ) : null}
                  <div
                    ref={listRef}
                    className="discover-results"
                    role="listbox"
                    aria-label={t("discover.resultsLabel")}
                    aria-activedescendant={
                      selected ? `discover-row-${activeIndex}` : undefined
                    }
                    tabIndex={0}
                    onKeyDown={onListKeyDown}
                  >
                    {view === "table" ? (
                      <ResultTable
                        results={visibleResults}
                        activeIndex={activeIndex}
                        onOpen={openModel}
                        onHover={setActiveIndex}
                      />
                    ) : (
                      <ResultCards
                        results={visibleResults}
                        activeIndex={activeIndex}
                        onOpen={openModel}
                        onHover={setActiveIndex}
                      />
                    )}
                  </div>
                  <div ref={sentinelRef} className="discover-sentinel" />
                  {loadingMore && (
                    <p className="discover-status" role="status">
                      {t("discover.loadingMore")}
                    </p>
                  )}
                  {loadMoreError && (
                    <div className="discover-state-panel" role="alert">
                      <p>{loadMoreError}</p>
                      <button className="btn-quiet" onClick={loadMore}>
                        {t("discover.retry")}
                      </button>
                    </div>
                  )}
                </>
              )}
            </>
          )}
        </div>
      </div>
      {prefill && (
        <CustomModelMetadataDialog
          prefill={prefill}
          onSaved={(id, needsDownload) => {
            setPrefill(null);
            if (needsDownload) startDownload(id);
            void refreshModels();
            void refreshInterest();
          }}
          onClose={() => setPrefill(null)}
        />
      )}
    </div>
  );
}

function FilterPopover({
  ref,
  filters,
  onChange,
  onClear,
  licenses,
  quants,
}: {
  ref: RefObject<HTMLDivElement | null>;
  filters: DiscoverFilters;
  onChange: (filters: DiscoverFilters) => void;
  onClear: () => void;
  licenses: string[];
  quants: string[];
}) {
  const { t } = useTranslation();
  const patch = (part: Partial<DiscoverFilters>) => onChange({ ...filters, ...part });

  return (
    <div
      ref={ref}
      id="discover-filters"
      className="discover-filter-popover"
      role="dialog"
      aria-label={t("discover.filters")}
    >
      <div className="discover-filter-grid">
        <label>
          <span>{t("discover.filter.author")}</span>
          <input
            type="text"
            value={filters.author}
            onChange={(e) => patch({ author: e.target.value })}
          />
        </label>
        <label>
          <span>{t("discover.filter.license")}</span>
          <select value={filters.license} onChange={(e) => patch({ license: e.target.value })}>
            <option value="">{t("discover.filter.any")}</option>
            {licenses.map((license) => (
              <option key={license} value={license}>
                {license}
              </option>
            ))}
          </select>
        </label>
        <label>
          <span>{t("discover.filter.size")} (B)</span>
          <div className="discover-range">
            <input
              type="number"
              min={0}
              step="any"
              aria-label={t("discover.filter.minParams")}
              placeholder="min"
              value={filters.minParams}
              onChange={(e) => patch({ minParams: e.target.value })}
            />
            <span>–</span>
            <input
              type="number"
              min={0}
              step="any"
              aria-label={t("discover.filter.maxParams")}
              placeholder="max"
              value={filters.maxParams}
              onChange={(e) => patch({ maxParams: e.target.value })}
            />
          </div>
        </label>
        <label>
          <span>{t("discover.filter.repoSize")} (GB)</span>
          <div className="discover-range">
            <input
              type="number"
              min={0}
              step="any"
              aria-label={t("discover.filter.minSize")}
              placeholder="min"
              value={filters.minSize}
              onChange={(e) => patch({ minSize: e.target.value })}
            />
            <span>–</span>
            <input
              type="number"
              min={0}
              step="any"
              aria-label={t("discover.filter.maxSize")}
              placeholder="max"
              value={filters.maxSize}
              onChange={(e) => patch({ maxSize: e.target.value })}
            />
          </div>
        </label>
      </div>

      <fieldset className="discover-filter-quants">
        <legend>{t("discover.filter.quant")}</legend>
        {quants.length === 0 ? (
          <span className="settings-hint">{t("discover.filter.noQuants")}</span>
        ) : (
          quants.map((quant) => (
            <label key={quant}>
              <input
                type="checkbox"
                checked={filters.quants.includes(quant)}
                onChange={() => onChange(toggleQuant(filters, quant))}
              />
              {quant}
            </label>
          ))
        )}
      </fieldset>

      <div className="discover-filter-toggles">
        <label>
          <input
            type="checkbox"
            checked={filters.fitOnly}
            onChange={(e) => patch({ fitOnly: e.target.checked })}
          />
          {t("discover.filter.fit")}
        </label>
        <label>
          <input
            type="checkbox"
            checked={filters.vision}
            onChange={(e) => patch({ vision: e.target.checked })}
          />
          {t("discover.filter.vision")}
        </label>
        <label>
          <input
            type="checkbox"
            checked={filters.moe}
            onChange={(e) => patch({ moe: e.target.checked })}
          />
          {t("discover.filter.moe")}
        </label>
      </div>

      <p className="settings-hint">{t("discover.filter.loadedHint")}</p>
      <div className="discover-filter-actions">
        <button className="btn-quiet" onClick={onClear}>
          {t("discover.clearFilters")}
        </button>
      </div>
    </div>
  );
}

function InterestList({
  entries,
  onDownload,
  onRemove,
}: {
  entries: InterestModelInfo[];
  onDownload: (entry: HfFileRef) => void;
  onRemove: (entry: HfFileRef) => void;
}) {
  const { t } = useTranslation();
  return (
    <section className="discover-interest" aria-labelledby="interest-heading">
      <h2 id="interest-heading">{t("interest.title")}</h2>
      {entries.length === 0 && <p className="settings-hint">{t("interest.empty")}</p>}
      <ul className="settings-hf-files">
        {entries.map((entry) => (
          <li key={`${entry.repoId}|${entry.revision}|${entry.filePath}`}>
            <div className="settings-hf-file-info">
              <span className="settings-hf-file-name">{entry.filePath}</span>
              <span className="settings-hf-file-meta">
                {entry.repoId} · {entry.revision}
              </span>
              {entry.downloadedModelId && (
                <span className="badge badge-neutral">{t("interest.downloaded")}</span>
              )}
            </div>
            <div className="settings-hf-file-actions">
              {!entry.downloadedModelId && (
                <button
                  className="btn-quiet"
                  onClick={() =>
                    onDownload({
                      repoId: entry.repoId,
                      revision: entry.revision,
                      filePath: entry.filePath,
                    })
                  }
                >
                  {t("interest.download")}
                </button>
              )}
              <button
                className="btn-quiet btn-danger-quiet"
                onClick={() =>
                  onRemove({
                    repoId: entry.repoId,
                    revision: entry.revision,
                    filePath: entry.filePath,
                  })
                }
              >
                {t("interest.remove")}
              </button>
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

function ResultTable({
  results,
  activeIndex,
  onOpen,
  onHover,
}: {
  results: HfModelSummary[];
  activeIndex: number;
  onOpen: (repoId: string, index: number) => void;
  onHover: (index: number) => void;
}) {
  const { t } = useTranslation();
  return (
    <table className="discover-table">
      <thead>
        <tr>
          <th>{t("discover.table.model")}</th>
          <th>{t("discover.table.size")}</th>
          <th>{t("discover.table.fit")}</th>
          <th>{t("discover.table.updated")}</th>
        </tr>
      </thead>
      <tbody>
        {results.map((model, index) => {
          const { owner: fallbackOwner, name } = splitRepoId(model.repoId);
          const owner = model.author ?? fallbackOwner;
          const paramsB = model.gguf?.totalParams != null ? model.gguf.totalParams / 1e9 : null;
          const quants =
            model.quants.length > 3
              ? `${model.quants.slice(0, 3).join(", ")} +${model.quants.length - 3}`
              : model.quants.join(", ");
          return (
            <tr
              key={model.repoId}
              id={`discover-row-${index}`}
              role="option"
              aria-selected={index === activeIndex}
              className={index === activeIndex ? "is-active" : ""}
              onMouseEnter={() => onHover(index)}
              onClick={() => onOpen(model.repoId, index)}
            >
              <td>
                <div className="discover-row-name">
                  <strong title={model.repoId}>{name}</strong>
                  {model.gated && <span className="badge badge-tight">{t("discover.gatedBadge")}</span>}
                  {model.vision && <span className="badge badge-neutral">{t("discover.visionBadge")}</span>}
                  {model.moe && <span className="badge badge-neutral">{t("discover.moeBadge")}</span>}
                </div>
                <span className="discover-row-sub">
                  {owner} · ⬇ {formatCount(model.downloads)} · ♥ {formatCount(model.likes)}
                </span>
              </td>
              <td>
                <span>{paramsB != null ? `${paramsB.toFixed(1)}B` : "-"}</span>
                <span className="discover-row-sub" title={quants}>
                  {quants || "-"}
                </span>
              </td>
              <td>
                {model.fit ? (
                  <span className={`badge ${FIT_BADGE[model.fit]}`} title={model.fitWhy ?? undefined}>
                    {roughFitLabel(model.fit)}
                  </span>
                ) : (
                  "-"
                )}
              </td>
              <td className="discover-row-date">{formatDate(model.lastModified)}</td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

function ResultCards({
  results,
  activeIndex,
  onOpen,
  onHover,
}: {
  results: HfModelSummary[];
  activeIndex: number;
  onOpen: (repoId: string, index: number) => void;
  onHover: (index: number) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="discover-grid">
      {results.map((model, index) => {
        const { owner: fallbackOwner, name } = splitRepoId(model.repoId);
        const owner = model.author ?? fallbackOwner;
        return (
          <article
            key={model.repoId}
            id={`discover-row-${index}`}
            role="option"
            aria-selected={index === activeIndex}
            className={`discover-card${index === activeIndex ? " is-active" : ""}`}
            onMouseEnter={() => onHover(index)}
            onClick={() => onOpen(model.repoId, index)}
          >
            <div className="discover-card-head">
              <h2 title={model.repoId}>{name}</h2>
              {model.gated && <span className="badge badge-tight">{t("discover.gatedBadge")}</span>}
            </div>
            <p className="discover-card-owner">{owner}</p>
            <div className="discover-card-stats">
              <span>⬇ {formatCount(model.downloads)}</span>
              <span>♥ {formatCount(model.likes)}</span>
            </div>
            <div className="discover-card-chips">
              {model.fit && (
                <span className={`badge ${FIT_BADGE[model.fit]}`} title={model.fitWhy ?? undefined}>
                  {roughFitLabel(model.fit)}
                </span>
              )}
              {model.gguf?.totalParams != null && (
                <span className="badge badge-neutral">
                  {(model.gguf.totalParams / 1e9).toFixed(1)}B
                </span>
              )}
              {model.vision && <span className="badge badge-neutral">{t("discover.visionBadge")}</span>}
              {model.moe && <span className="badge badge-neutral">{t("discover.moeBadge")}</span>}
            </div>
          </article>
        );
      })}
    </div>
  );
}
