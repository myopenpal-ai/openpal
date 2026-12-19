import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { api } from "../../lib/api";
import {
  estimateAnswerDuration,
  FIT_BADGE,
  fitLabel,
  formatBytes,
  formatTokensPerSec,
  totalModelSizeBytes,
} from "../../lib/format";
import { estimateTokensPerSec } from "../../lib/speedEstimate";
import Markdown from "../../components/Markdown";
import type {
  FitLevel,
  HfFileRef,
  HfModelDetails,
  HfQuantPicker,
  InterestModelInfo,
} from "../../lib/types";
import { useStore } from "../../state/store";

const REVISION = "main";

const FIT_ORDER: Record<FitLevel, number> = {
  perfect: 0,
  good: 1,
  tight: 2,
  diskSlow: 3,
  tooBig: 4,
};

function splitRepoId(repoId: string): { owner: string; name: string } {
  const slash = repoId.indexOf("/");
  return slash === -1
    ? { owner: repoId, name: repoId }
    : { owner: repoId.slice(0, slash), name: repoId.slice(slash + 1) };
}

function formatCount(n: number | null): string {
  if (n === null) return "-";
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${Math.round(n / 1000)}K`;
  return String(n);
}

function sameRef(a: HfFileRef, b: HfFileRef): boolean {
  return a.repoId === b.repoId && a.revision === b.revision && a.filePath === b.filePath;
}

export default function ModelPage({
  repoId,
  onBack,
  interest,
  onAddInterest,
  onRemoveInterest,
  onDownload,
}: {
  repoId: string;
  onBack: () => void;
  interest: InterestModelInfo[];
  onAddInterest: (entry: HfFileRef) => Promise<void>;
  onRemoveInterest: (entry: HfFileRef) => Promise<void>;
  onDownload: (entry: HfFileRef) => void;
}) {
  const { t } = useTranslation();
  const hardware = useStore((s) => s.report)?.hardware;

  const [details, setDetails] = useState<HfModelDetails | null>(null);
  const [detailsError, setDetailsError] = useState<string | null>(null);
  const [loadingDetails, setLoadingDetails] = useState(true);
  const [detailsRetry, setDetailsRetry] = useState(0);

  const [picker, setPicker] = useState<HfQuantPicker | null>(null);
  const [pickerError, setPickerError] = useState<string | null>(null);
  const [loadingPicker, setLoadingPicker] = useState(true);
  const [pickerRetry, setPickerRetry] = useState(0);

  const [readme, setReadme] = useState<string | null>(null);
  const [readmeError, setReadmeError] = useState<string | null>(null);
  const [loadingReadme, setLoadingReadme] = useState(false);

  const [busyPath, setBusyPath] = useState<string | null>(null);

  const alive = useRef(true);
  const detailSeq = useRef(0);
  const pickerSeq = useRef(0);
  const readmeSeq = useRef(0);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  // Every fetch is stamped with a sequence that advances on retry/remount.
  // Tauri invokes are not cancellable, so a stale response must never land
  // after a newer request or after navigating away.
  useEffect(() => {
    const seq = ++detailSeq.current;
    setLoadingDetails(true);
    setDetailsError(null);
    setDetails(null);
    void api
      .getHfModelDetails(repoId)
      .then((d) => {
        if (alive.current && seq === detailSeq.current) setDetails(d);
      })
      .catch((err: unknown) => {
        if (alive.current && seq === detailSeq.current) setDetailsError(String(err));
      })
      .finally(() => {
        if (alive.current && seq === detailSeq.current) setLoadingDetails(false);
      });
  }, [repoId, detailsRetry]);

  useEffect(() => {
    const seq = ++pickerSeq.current;
    setLoadingPicker(true);
    setPickerError(null);
    setPicker(null);
    void api
      .getHfQuantPicker(repoId, REVISION)
      .then((p) => {
        if (alive.current && seq === pickerSeq.current) setPicker(p);
      })
      .catch((err: unknown) => {
        if (alive.current && seq === pickerSeq.current) setPickerError(String(err));
      })
      .finally(() => {
        if (alive.current && seq === pickerSeq.current) setLoadingPicker(false);
      });
  }, [repoId, pickerRetry]);

  useEffect(() => {
    readmeSeq.current += 1;
    setReadme(null);
    setReadmeError(null);
    setLoadingReadme(false);
  }, [repoId]);

  const loadReadme = () => {
    if (readme !== null || loadingReadme) return;
    const seq = ++readmeSeq.current;
    setLoadingReadme(true);
    setReadmeError(null);
    void api
      .getHfModelReadme(repoId, REVISION)
      .then((text) => {
        if (alive.current && seq === readmeSeq.current) setReadme(text);
      })
      .catch((err: unknown) => {
        if (alive.current && seq === readmeSeq.current) setReadmeError(String(err));
      })
      .finally(() => {
        if (alive.current && seq === readmeSeq.current) setLoadingReadme(false);
      });
  };

  const { owner: fallbackOwner, name } = splitRepoId(repoId);
  const owner = details?.author ?? fallbackOwner;
  const gated = details?.gated ?? false;

  const sortedOptions = useMemo(() => {
    if (!picker) return [];
    const withSpeed = picker.options.map((opt) => {
      const speed = hardware
        ? estimateTokensPerSec(
            {
              sizeBytes: opt.file.sizeBytes,
              extraShards: opt.file.extraShards,
              moe: opt.moe,
              activeParamsB: opt.activeParamsB,
              paramsB: opt.paramsB,
            },
            hardware,
            opt.fit,
          )
        : 0;
      return { opt, speed };
    });
    return withSpeed.sort((a, b) => {
      const fit = FIT_ORDER[a.opt.fit] - FIT_ORDER[b.opt.fit];
      if (fit !== 0) return fit;
      if (b.speed !== a.speed) return b.speed - a.speed;
      return totalModelSizeBytes(a.opt.file) - totalModelSizeBytes(b.opt.file);
    });
  }, [picker, hardware]);

  const toggleInterest = async (ref: HfFileRef, saved: boolean) => {
    setBusyPath(ref.filePath);
    try {
      if (saved) await onRemoveInterest(ref);
      else await onAddInterest(ref);
    } finally {
      if (alive.current) setBusyPath(null);
    }
  };

  return (
    <div className="model-page">
      <button className="btn-quiet model-page-back" onClick={onBack}>
        {t("discover.backToBrowse")}
      </button>

      <header className="model-page-head">
        <div className="model-page-title">
          <h1 title={repoId}>{name}</h1>
          <span className="discover-card-owner">{t("discover.byOwner", { owner })}</span>
        </div>

        <div className="discover-card-chips">
          {details?.pipelineTag && <span className="badge badge-neutral">{details.pipelineTag}</span>}
          {details?.license && <span className="badge badge-neutral">{details.license}</span>}
          {details?.gguf?.architecture && (
            <span className="badge badge-neutral">{details.gguf.architecture}</span>
          )}
          {details?.downloads != null && (
            <span className="badge badge-neutral">
              {t("discover.downloadsCount", { count: formatCount(details.downloads) })}
            </span>
          )}
          {details?.likes != null && (
            <span className="badge badge-neutral">♥ {formatCount(details.likes)}</span>
          )}
        </div>

        <div className="model-page-meta">
          {details?.gguf?.totalParams != null && (
            <span>{t("discover.paramsValue", { count: (details.gguf.totalParams / 1e9).toFixed(1) })}</span>
          )}
          {details?.gguf?.contextLength != null && (
            <span>{t("discover.contextShort", { count: details.gguf.contextLength.toLocaleString() })}</span>
          )}
          <button
            className="btn-quiet"
            onClick={() => void api.openLink(`https://huggingface.co/${repoId}`)}
          >
            {t("discover.openOnHf")}
          </button>
        </div>

        {gated && <p className="model-page-gated">{t("discover.gatedNotice")}</p>}
        {detailsError && (
          <div className="model-error" role="alert">
            <span>{detailsError}</span>
            <button className="btn-quiet" onClick={() => setDetailsRetry((n) => n + 1)}>
              {t("discover.retry")}
            </button>
          </div>
        )}
        {loadingDetails && !details && !detailsError && (
          <p className="discover-status" role="status">
            {t("discover.loadingGeneric")}
          </p>
        )}
      </header>

      <section className="model-page-files" aria-labelledby="model-files-heading">
        <div className="model-page-section-head">
          <h2 id="model-files-heading">{t("discover.filesHeading")}</h2>
          {picker && picker.options.length > 0 && (
            <span className="settings-hf-file-meta">
              {t("discover.filesCount", { count: picker.options.length })}
            </span>
          )}
        </div>

        {gated ? (
          <div className="discover-state-panel" role="status">
            <p>{t("discover.gatedPanel")}</p>
            <button
              className="btn-quiet"
              onClick={() => void api.openLink(`https://huggingface.co/${repoId}`)}
            >
              {t("discover.openOnHf")}
            </button>
          </div>
        ) : loadingPicker ? (
          <p className="discover-status" role="status">
            {t("discover.looking")}
          </p>
        ) : pickerError ? (
          <div className="discover-state-panel" role="alert">
            <p className="model-page-panel-title">{t("discover.filesErrorHeading")}</p>
            <p>{pickerError}</p>
            <div className="discover-state-actions">
              <button className="btn-quiet" onClick={() => setPickerRetry((n) => n + 1)}>
                {t("discover.retry")}
              </button>
              <button
                className="btn-quiet"
                onClick={() => void api.openLink(`https://huggingface.co/${repoId}`)}
              >
                {t("discover.openOnHf")}
              </button>
            </div>
          </div>
        ) : !picker || picker.options.length === 0 ? (
          <div className="discover-state-panel" role="status">
            <p>{t("discover.noUsableFiles")}</p>
            <button
              className="btn-quiet"
              onClick={() => void api.openLink(`https://huggingface.co/${repoId}`)}
            >
              {t("discover.openOnHf")}
            </button>
          </div>
        ) : (
          <div className="model-quant-list" role="list">
            {sortedOptions.map(({ opt, speed }) => {
              const ref = { repoId: picker.repoId, revision: picker.revision, filePath: opt.file.path };
              const saved = interest.some((e) => sameRef(e, ref));
              const duration = speed > 0 ? estimateAnswerDuration(speed) : null;
              const preselected = opt.file.path === picker.preselectPath;
              return (
                <div
                  key={opt.file.path}
                  className={`model-quant-row${preselected ? " is-preselected" : ""}`}
                  role="listitem"
                  title={opt.file.path}
                >
                  <div className="model-quant-main">
                    <span className="model-quant-label">{opt.file.quant}</span>
                    <span className="model-quant-fact">{formatBytes(totalModelSizeBytes(opt.file))}</span>
                    {opt.file.extraShards && opt.file.extraShards.length > 0 && (
                      <span className="model-quant-fact">
                        {t("discover.filesCount", { count: opt.file.extraShards.length + 1 })}
                      </span>
                    )}
                    <span className={`badge ${FIT_BADGE[opt.fit]}`} title={opt.why}>
                      {fitLabel(opt.fit)}
                    </span>
                    {opt.paramsB > 0 && (
                      <span className="model-quant-fact">{opt.paramsB.toFixed(1)}B</span>
                    )}
                    {speed > 0 && (
                      <span className="model-quant-fact">
                        {formatTokensPerSec(speed)}
                        {duration ? ` · ${t("discover.longAnswerShort", { duration })}` : ""}
                      </span>
                    )}
                    {!opt.precise && (
                      <span className="discover-card-fit-hint">{t("discover.moeUncertain")}</span>
                    )}
                  </div>
                  <div className="model-quant-actions">
                    <button
                      className="btn-quiet"
                      disabled={busyPath !== null}
                      aria-pressed={saved}
                      title={saved ? t("interest.remove") : undefined}
                      onClick={() => void toggleInterest(ref, saved)}
                    >
                      {saved ? t("discover.interest.saved") : t("discover.interest.add")}
                    </button>
                    <button
                      className="btn-quiet"
                      disabled={opt.fit === "tooBig" || gated}
                      onClick={() => onDownload(ref)}
                    >
                      {t("discover.download")}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      <details
        className="model-page-readme"
        onToggle={(e) => (e.target as HTMLDetailsElement).open && loadReadme()}
      >
        <summary>{t("discover.modelCardSummary")}</summary>
        {loadingReadme ? (
          <p className="discover-status" role="status">
            {t("discover.loadingGeneric")}
          </p>
        ) : readmeError ? (
          <p className="model-error" role="alert">
            {readmeError}
          </p>
        ) : readme !== null ? (
          readme.trim() ? (
            <Markdown>{readme}</Markdown>
          ) : (
            <p className="discover-status" role="status">
              {t("discover.noModelCard")}
            </p>
          )
        ) : null}
      </details>
    </div>
  );
}
