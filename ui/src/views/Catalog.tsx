import { useEffect, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import DiskSlowDialog from "../components/DiskSlowDialog";
import ProgressBar from "../components/ProgressBar";
import UseCaseProfileStrip from "../components/UseCaseProfileStrip";
import { api } from "../lib/api";
import {
  buildCatalogCards,
  CATALOG_FILTERS,
  filterCatalogCards,
  type CatalogCard,
  type CatalogFilter,
  type CatalogReason,
} from "../lib/catalog";
import {
  FIT_BADGE,
  fitLabel,
  formatBytes,
  formatEta,
  formatSpeed,
  formatTokensPerSec,
  paramsWithActiveLabel,
  releaseDateLabel,
  totalModelSizeBytes,
} from "../lib/format";
import type { ModelInfo, ModelSpec, Recommendation } from "../lib/types";
import { USE_CASE_TASK_OPTIONS } from "../lib/useCases";
import { useOnlineStatus } from "../lib/useOnlineStatus";
import { useStore } from "../state/store";

/** Greyed-out reasons and the copy each one shows. A plain record keeps the
 * `t(...)` keys literal, so the i18n type augmentation still checks them. */
const REASON_KEYS: Record<
  CatalogReason,
  "catalog.reason.tooBig" | "catalog.reason.diskSlow" | "catalog.reason.noDisk"
> = {
  tooBig: "catalog.reason.tooBig",
  diskSlow: "catalog.reason.diskSlow",
  noDisk: "catalog.reason.noDisk",
};

/** Display chips that aren't structural flags. `audio` is deliberately
 * absent: the composer cannot attach audio yet, so advertising it would
 * promise something the app can't do (CATALOG_V2.md §7, ticket #193). */
const CAPABILITY_KEYS: Record<
  string,
  "catalog.capability.reasoning" | "catalog.capability.toolUse" | "catalog.capability.multilingual"
> = {
  reasoning: "catalog.capability.reasoning",
  toolUse: "catalog.capability.toolUse",
  multilingual: "catalog.capability.multilingual",
};

/** "128k" / "1M" / "8192" — a context window for the advanced disclosure. */
function contextValue(tokens: number): string {
  if (tokens >= 1_048_576) return `${Math.round(tokens / 1_048_576)}M`;
  if (tokens >= 1024) return `${Math.round(tokens / 1024)}k`;
  return `${tokens}`;
}

/** The host shown beside a benchmark link's attribution, e.g.
 * "artificialanalysis.ai"; the raw URL when it doesn't parse. */
function hostOf(url: string): string {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return url;
  }
}

/** The catalog's quant/size line: the variant the card represents, in the
 * user's words plus what it costs on disk. */
function VariantLine({ model }: { model: ModelInfo }) {
  const { t } = useTranslation();
  return (
    <p className="catalog-variant">
      {t("catalog.variantLine", {
        quant: model.spec.quant,
        size: formatBytes(totalModelSizeBytes(model.spec)),
      })}
    </p>
  );
}

function InLibraryBadge() {
  const { t } = useTranslation();
  return <span className="badge badge-good">{t("catalog.inLibrary")}</span>;
}

/**
 * The Catalog page: every official curated model, one card per model group,
 * with the plain-language reason a card can't be installed here. Technical
 * detail lives behind each card's disclosure. It reads the backend's
 * recommendation verbatim (via `lib/catalog.ts`) instead of re-ranking.
 */
export default function Catalog() {
  const { t } = useTranslation();
  const models = useStore((s) => s.models);
  const booted = useStore((s) => s.booted);
  const modelsError = useStore((s) => s.modelsError);
  const report = useStore((s) => s.report);
  const refreshModels = useStore((s) => s.refreshModels);
  const refreshReport = useStore((s) => s.refreshReport);
  const [filter, setFilter] = useState<CatalogFilter>("bestFits");
  const online = useOnlineStatus();
  const heroTitleId = useId();

  // Free disk space and the ranking are a boot-time snapshot; re-read them
  // when the page opens so "not enough disk space" isn't stale after an
  // earlier download. A failure changes nothing (the last good report stands).
  useEffect(() => {
    void refreshReport().catch(() => {});
  }, [refreshReport]);

  const cards = useMemo(
    () => buildCatalogCards(models, report?.recommendation, report?.hardware ?? null),
    [models, report],
  );
  const shown = useMemo(() => filterCatalogCards(cards, filter), [cards, filter]);
  const heroCard = cards.find((c) => c.recommended) ?? null;

  const loading = !booted && models.length === 0 && modelsError === null;
  const failed = modelsError !== null && cards.length === 0;

  return (
    <div className="catalog">
      <div className="catalog-scroll">
        <div className="catalog-col">
          <header className="catalog-head">
            <h1>{t("catalog.title")}</h1>
            <p>{t("catalog.subtitle")}</p>
          </header>

          <section className="catalog-hero" aria-labelledby={heroTitleId}>
            <h2 id={heroTitleId}>{t("catalog.hero.title")}</h2>
            <UseCaseProfileStrip showLabel={false} />
            {heroCard ? (
              <HeroModel
                card={heroCard}
                recommendation={report?.recommendation ?? null}
                chip={report?.hardware.chip ?? ""}
              />
            ) : (
              !loading &&
              !failed && <p className="catalog-hero-none">{t("catalog.hero.noPick")}</p>
            )}
          </section>

          {!online && (
            <p className="catalog-offline" role="status">
              {t("catalog.offline")}
            </p>
          )}

          {loading ? (
            <p className="catalog-status" role="status" aria-busy="true">
              {t("catalog.loading")}
            </p>
          ) : failed ? (
            <div className="catalog-status" role="alert">
              <p>{t("catalog.error")}</p>
              <button type="button" className="btn-quiet" onClick={() => void refreshModels()}>
                {t("catalog.retry")}
              </button>
            </div>
          ) : cards.length === 0 ? (
            <p className="catalog-status" role="status">
              {t("catalog.empty")}
            </p>
          ) : (
            <>
              <div className="catalog-toolbar">
                <div
                  className="catalog-filters"
                  role="group"
                  aria-label={t("catalog.filter.label")}
                >
                  {CATALOG_FILTERS.map((f) => (
                    <button
                      key={f}
                      type="button"
                      className={`model-filter-chip${filter === f ? " is-active" : ""}`}
                      aria-pressed={filter === f}
                      onClick={() => setFilter(f)}
                    >
                      {f === "bestFits"
                        ? t("catalog.filter.bestFits")
                        : t("catalog.filter.all")}
                    </button>
                  ))}
                </div>
                <p className="catalog-count" role="status">
                  {t("catalog.count", { count: shown.length })}
                </p>
              </div>

              {shown.length === 0 ? (
                <div className="catalog-status" role="status">
                  <p>{t("catalog.emptyFiltered")}</p>
                  <button type="button" className="btn-quiet" onClick={() => setFilter("all")}>
                    {t("catalog.showAll")}
                  </button>
                </div>
              ) : (
                <ul className="catalog-list">
                  {shown.map((card) => (
                    <li key={card.key}>
                      <CatalogCardView card={card} />
                    </li>
                  ))}
                </ul>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}

/** "Best for you": the backend's primary recommendation, in its own words,
 * with the variant it chose. Nothing is re-ranked here — `card` comes from
 * `Recommendation.primaryModelId`. */
function HeroModel({
  card,
  recommendation,
  chip,
}: {
  card: CatalogCard;
  recommendation: Recommendation | null;
  chip: string;
}) {
  const { t } = useTranslation();
  const { primary } = card;
  const trade = recommendation?.primaryTrade ?? null;

  return (
    <div className="catalog-hero-model">
      <div className="catalog-hero-copy">
        <h3>{primary.spec.name}</h3>
        {recommendation?.headline && (
          <p className="catalog-hero-headline">{recommendation.headline}</p>
        )}
        <p className="model-why">{primary.why}</p>
        <div className="catalog-hero-meta">
          <VariantLine model={primary} />
          {card.speed > 0 && (
            <span className="catalog-speed">
              {t("library.speedEstimateLabel", { chip })} {formatTokensPerSec(card.speed)}
            </span>
          )}
        </div>
        {trade && (
          <p className="model-quant-why">
            {t("catalog.recommendation.quantWhy", {
              quant: t(
                trade.lighterThanDefault
                  ? "catalog.recommendation.lighterVersion"
                  : "catalog.recommendation.fullVersion",
              ),
            })}
          </p>
        )}
      </div>
      <div className="catalog-hero-action">
        {card.primary.status.type === "installed" && <InLibraryBadge />}
        <ReasonNote reason={card.reason} />
        <CatalogActions model={card.primary} reason={card.reason} />
        {card.reason === null && card.primary.fit === "tight" && (
          <p className="catalog-note">{t("catalog.reason.tight")}</p>
        )}
      </div>
    </div>
  );
}

/** One model group's card. Public copy stays plain-language; everything a
 * beginner shouldn't have to parse sits in the disclosure at the bottom. */
function CatalogCardView({ card }: { card: CatalogCard }) {
  const { t } = useTranslation();
  const chip = useStore((s) => s.report?.hardware.chip ?? "");
  const titleId = useId();
  const { primary } = card;
  const { spec } = primary;
  const capabilities = (spec.capabilities ?? [])
    .filter((c) => c in CAPABILITY_KEYS)
    .map((c) => CAPABILITY_KEYS[c]);

  return (
    <article
      className={`catalog-card${card.reason ? " is-unavailable" : ""}${
        card.recommended ? " is-recommended" : ""
      }`}
      aria-labelledby={titleId}
    >
      <header className="catalog-card-head">
        <h2 id={titleId}>{spec.name}</h2>
        <div className="catalog-card-badges">
          {card.recommended && <span className="model-flag">{t("catalog.recommendedFlag")}</span>}
          {card.reason === null && (
            <span className={`badge ${FIT_BADGE[primary.fit]}`}>{fitLabel(primary.fit)}</span>
          )}
          {primary.status.type === "installed" && <InLibraryBadge />}
        </div>
      </header>

      <p className="model-desc">{spec.description}</p>

      {(spec.vision || capabilities.length > 0) && (
        <div className="model-chips catalog-chips">
          {spec.vision && (
            <span className="badge badge-accent">{t("library.readsImages")}</span>
          )}
          {capabilities.map((key) => (
            <span key={key} className="badge badge-neutral">
              {t(key)}
            </span>
          ))}
        </div>
      )}

      <TaskBars spec={spec} />

      <div className="catalog-card-meta">
        <VariantLine model={primary} />
        {card.speed > 0 && (
          <span className="catalog-speed">
            {t("library.speedEstimateLabel", { chip })} {formatTokensPerSec(card.speed)}
          </span>
        )}
      </div>

      <div className="catalog-card-action">
        <ReasonNote reason={card.reason} />
        <CatalogActions model={primary} reason={card.reason} />
        {card.reason === null && primary.fit === "tight" && (
          <p className="catalog-note">{t("catalog.reason.tight")}</p>
        )}
      </div>

      <AdvancedDetails card={card} />
    </article>
  );
}

/** The greyed card's primary message. `null` reason renders nothing. */
function ReasonNote({ reason }: { reason: CatalogReason | null }) {
  const { t } = useTranslation();
  return reason ? <p className="catalog-reason">{t(REASON_KEYS[reason])}</p> : null;
}

/**
 * The action(s) a card offers for its chosen variant. A blocked card never
 * shows a plain download: memory gets a link to the disk-offload setting,
 * missing disk space gets the reason alone, and the opt-in disk-streamed
 * tier keeps a deliberately quiet "download anyway" (with its consent
 * dialog) because the user already turned that mode on.
 */
function CatalogActions({
  model,
  reason,
}: {
  model: ModelInfo;
  reason: CatalogReason | null;
}) {
  const { t } = useTranslation();
  const diskOffload = useStore((s) => s.settings?.diskOffload ?? false);
  const setMoreDialogPage = useStore((s) => s.setMoreDialogPage);
  const online = useOnlineStatus();

  if (reason === "tooBig") {
    return diskOffload ? null : (
      <button
        type="button"
        className="btn-quiet catalog-offload-link"
        onClick={() => setMoreDialogPage("advanced")}
      >
        {t("catalog.reason.enableOffload")}
      </button>
    );
  }
  if (reason === "noDisk") return null;
  return (
    <DownloadControl model={model} secondary={reason === "diskSlow"} disabled={!online} />
  );
}

/**
 * Download/resume/cancel for a card's chosen variant. Mirrors the Models
 * page's download semantics (including the disk-streamed confirmation)
 * without its use/remove actions — those belong where the model lives.
 */
function DownloadControl({
  model,
  secondary = false,
  disabled = false,
}: {
  model: ModelInfo;
  secondary?: boolean;
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  const downloads = useStore((s) => s.downloads);
  const downloadErrors = useStore((s) => s.downloadErrors);
  const startDownload = useStore((s) => s.startDownload);
  const cancelDownload = useStore((s) => s.cancelDownload);
  const [confirmingSlow, setConfirmingSlow] = useState(false);
  const { spec } = model;
  const progress = downloads[spec.id];
  const error = downloadErrors[spec.id];
  const partial = model.status.type === "partiallyDownloaded";

  if (model.status.type === "installed") return null;

  const download = () => {
    if (model.fit === "diskSlow" && !partial) setConfirmingSlow(true);
    else startDownload(spec.id);
  };

  return (
    <div className="catalog-download">
      {error && (
        <p className="model-error" role="alert">
          {error}
        </p>
      )}
      {progress ? (
        <>
          <ProgressBar
            className="model-progress"
            barClassName="model-progress-bar"
            value={
              progress.totalBytes > 0 ? progress.receivedBytes / progress.totalBytes : 0
            }
            label={t("library.downloadProgressAriaLabel", { name: spec.name })}
          />
          <span className="model-progress-text">
            {t("library.downloadProgressOf", {
              received: formatBytes(progress.receivedBytes),
              total: formatBytes(progress.totalBytes || totalModelSizeBytes(spec)),
            })}
            {progress.bytesPerSec > 0 && <> · {formatSpeed(progress.bytesPerSec)}</>}
            {progress.etaSeconds > 0 && <> · {formatEta(progress.etaSeconds)}</>}
          </span>
          <button
            type="button"
            className="btn-quiet btn-danger-quiet"
            aria-label={t("library.cancelDownloadAriaLabel", { name: spec.name })}
            onClick={() => void cancelDownload(spec.id)}
          >
            {t("common.cancel")}
          </button>
        </>
      ) : (
        <button
          type="button"
          className={secondary ? "btn-quiet" : "btn-ghost"}
          disabled={disabled}
          title={disabled ? t("catalog.offline") : undefined}
          onClick={download}
        >
          {partial
            ? t("library.resumeDownload")
            : `${t("catalog.download")} · ${formatBytes(totalModelSizeBytes(spec))}`}
        </button>
      )}
      {confirmingSlow && (
        <DiskSlowDialog
          model={model}
          onConfirm={() => {
            setConfirmingSlow(false);
            startDownload(spec.id);
          }}
          onCancel={() => setConfirmingSlow(false)}
        />
      )}
    </div>
  );
}

/** Plain-language task bars from the catalog's curated `taskScores`. The bar
 * is decorative; the score is also in an `sr-only` sentence. */
function TaskBars({ spec }: { spec: ModelSpec }) {
  const { t } = useTranslation();
  const scored = USE_CASE_TASK_OPTIONS.filter(
    (option) => spec.taskScores[option.task] != null,
  );
  if (scored.length === 0) return null;

  return (
    <div className="catalog-tasks">
      <span className="catalog-tasks-label">{t("catalog.tasks.label")}</span>
      <ul>
        {scored.map((option) => {
          const score = spec.taskScores[option.task] ?? 0;
          const label = t(option.labelKey);
          return (
            <li key={option.task}>
              <span className="catalog-task-name">{label}</span>
              <span className="catalog-task-bar" aria-hidden="true">
                <span style={{ width: `${Math.min(100, Math.max(0, score))}%` }} />
              </span>
              <span className="sr-only">
                {t("catalog.tasks.score", { label, score })}
              </span>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** The collapsed "Technical details" disclosure: params, context, license,
 * release date, the whole quant ladder (with per-file MTP status), and
 * benchmark *source links* — never scores. A button (rather than `<details>`)
 * so the open state, focus and expanded semantics are all explicitly ours. */
function AdvancedDetails({ card }: { card: CatalogCard }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const bodyId = useId();
  const { primary, variants } = card;
  const { spec } = primary;
  const released = releaseDateLabel(spec.releaseDate);

  return (
    <div className="catalog-advanced">
      <button
        type="button"
        className="catalog-advanced-toggle"
        aria-expanded={open}
        aria-controls={bodyId}
        onClick={() => setOpen((prev) => !prev)}
      >
        <span className="catalog-advanced-chevron" aria-hidden="true">
          ▸
        </span>
        {t("catalog.advanced.show")}
      </button>
      {open && (
        <div id={bodyId} className="catalog-advanced-body">
        <dl className="catalog-facts">
          <div>
            <dt>{t("catalog.advanced.params")}</dt>
            <dd>{paramsWithActiveLabel(spec)}</dd>
          </div>
          <div>
            <dt>{t("catalog.advanced.context")}</dt>
            <dd>
              {t("catalog.advanced.contextValue", {
                value: contextValue(spec.contextMax),
              })}
            </dd>
          </div>
          <div>
            <dt>{t("catalog.advanced.license")}</dt>
            <dd>{spec.license}</dd>
          </div>
          <div>
            <dt>{t("catalog.advanced.released")}</dt>
            <dd>{released || t("catalog.advanced.unknown")}</dd>
          </div>
        </dl>

        <div className="catalog-ladder">
          <h3>{t("catalog.advanced.quantizations")}</h3>
          <ul>
            {variants.map((variant) => (
              <li key={variant.spec.id}>
                <span className="catalog-ladder-quant">{variant.spec.quant}</span>
                <span className="catalog-ladder-size">
                  {formatBytes(totalModelSizeBytes(variant.spec))}
                </span>
                {variant.spec.isDefaultVariant && (
                  <span className="badge badge-neutral">{t("catalog.advanced.default")}</span>
                )}
                {variant.spec.id === primary.spec.id && (
                  <span className="badge badge-accent">
                    {t("catalog.advanced.recommended")}
                  </span>
                )}
                <span
                  className={`catalog-mtp${variant.spec.mtp || variant.spec.mtpCompanion ? " is-on" : ""}`}
                  title={t(
                    variant.spec.mtp || variant.spec.mtpCompanion
                      ? "catalog.advanced.mtpOnTitle"
                      : "catalog.advanced.mtpOffTitle",
                  )}
                >
                  {t(
                    variant.spec.mtp || variant.spec.mtpCompanion
                      ? "catalog.advanced.mtpOn"
                      : "catalog.advanced.mtpOff",
                  )}
                </span>
              </li>
            ))}
          </ul>
        </div>

        {(spec.benchmarks?.length ?? 0) > 0 && (
          <div className="catalog-benchmarks">
            <h3>{t("catalog.advanced.benchmarks")}</h3>
            <ul>
              {(spec.benchmarks ?? []).map((benchmark) => (
                <li key={`${benchmark.url}:${benchmark.modelVersion}`}>
                  <button
                    type="button"
                    className="catalog-benchmark-link"
                    title={benchmark.name}
                    onClick={() => void api.openLink(benchmark.url)}
                  >
                    {t("catalog.benchmarks.source", {
                      source: `${benchmark.source} (${hostOf(benchmark.url)})`,
                    })}
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>
      )}
    </div>
  );
}
