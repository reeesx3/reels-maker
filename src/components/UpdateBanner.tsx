import { useEffect, useState } from "react";

import { openUrl } from "../lib/ipc";
import { formatBytes } from "../lib/format";
import { t } from "../lib/strings";
import {
  cancelInstall,
  dismissUpdate,
  refreshUpdateState,
  startInstall,
  useUpdate,
} from "../store/update";
import { Button, ProgressBar } from "../ui";
import { cx } from "../ui/cx";

const RELEASES_URL = "https://github.com/reeesx3/reels-maker/releases";

/** Сколько строк заметок видно в свёрнутом виде. */
const NOTES_LINES = 3;

/**
 * Баннер «Доступна версия X» над любым экраном (этап 11). Не модальный: работа не
 * прерывается. Во время обработки «Обновить» неактивна (запрет проверяет и Rust).
 * «Позже» — до следующего запуска.
 */
export function UpdateBanner() {
  const s = useUpdate();
  const [expanded, setExpanded] = useState(false);
  const visible = !!s.available && (!s.dismissed || s.phase !== "idle" || !!s.error);

  // Пока баннер виден, раз в 2 с спрашиваем Rust, можно ли ставить (обработка, загрузка модели).
  useEffect(() => {
    if (!visible || s.phase !== "idle") return;
    const id = window.setInterval(() => void refreshUpdateState(), 2000);
    return () => window.clearInterval(id);
  }, [visible, s.phase]);

  if (!visible || !s.available) return null;
  const { version, currentVersion, notes } = s.available;

  if (s.error && s.phase === "idle") {
    return (
      <Shell tone="err">
        <div className="min-w-0 flex-1">
          <p className="font-semibold">{t.update.failed}</p>
          <p className="text-muted mt-1 text-sm select-text">{s.error}</p>
        </div>
        <div className="flex shrink-0 gap-2">
          <Button size="sm" onClick={() => void openUrl(RELEASES_URL)}>
            {t.update.releasesPage}
          </Button>
          <Button size="sm" onClick={dismissUpdate}>
            {t.update.close}
          </Button>
        </div>
      </Shell>
    );
  }

  if (s.phase !== "idle") {
    const pct = s.total ? (100 * s.done) / s.total : 0;
    return (
      <Shell tone="info">
        <div className="min-w-0 flex-1">
          <p className="font-semibold">
            {s.phase === "install" ? t.update.installing(version) : t.update.downloading(version)}
          </p>
          {s.phase === "download" && s.total ? (
            <p className="text-muted mt-1 text-sm tabular-nums">
              {t.update.progress(formatBytes(s.done), formatBytes(s.total))}
            </p>
          ) : null}
        </div>
        <div className="flex w-64 shrink-0 items-center gap-3">
          <ProgressBar pct={s.phase === "install" ? 100 : pct} className="flex-1" />
          {s.phase === "download" && (
            <Button size="sm" onClick={() => void cancelInstall()}>
              {t.update.cancel}
            </Button>
          )}
        </div>
      </Shell>
    );
  }

  const lines = notes.split("\n");
  const long = lines.length > NOTES_LINES || notes.length > 300;
  const blocked = !!s.blockedMessage;
  return (
    <Shell tone="info">
      <div className="min-w-0 flex-1">
        <p className="font-semibold">
          {t.update.available(version)}{" "}
          <span className="text-dim text-xs font-normal">({t.update.current(currentVersion)})</span>
        </p>
        {notes && (
          <div
            className={cx(
              "text-muted mt-1 text-sm whitespace-pre-line select-text",
              expanded ? "max-h-60 overflow-y-auto pr-2" : "line-clamp-3",
            )}
          >
            {notes}
          </div>
        )}
        {long && (
          <button
            type="button"
            className="mt-1 cursor-pointer text-xs text-sky-300 hover:underline"
            onClick={() => setExpanded((v) => !v)}
          >
            {expanded ? t.update.collapse : t.update.showAll}
          </button>
        )}
      </div>
      <div className="flex shrink-0 flex-col items-end gap-1.5">
        <div className="flex gap-2">
          <Button size="sm" onClick={dismissUpdate}>
            {t.update.later}
          </Button>
          <Button
            size="sm"
            kind="primary"
            disabled={blocked}
            title={s.blockedMessage ?? undefined}
            onClick={() => void startInstall()}
          >
            {t.update.install}
          </Button>
        </div>
        <span className="text-dim max-w-72 text-right text-xs">
          {blocked ? t.update.blockedHint : t.update.restartHint}
        </span>
      </div>
    </Shell>
  );
}

function Shell({ tone, children }: { tone: "info" | "err"; children: React.ReactNode }) {
  return (
    <div className="px-4 pt-3">
      <div
        role={tone === "err" ? "alert" : "status"}
        className={cx(
          "flex items-start gap-4 rounded-xl border px-4 py-3",
          tone === "err" ? "border-red-500/40 bg-red-500/10" : "border-sky-500/40 bg-sky-500/10",
        )}
      >
        {children}
      </div>
    </div>
  );
}
