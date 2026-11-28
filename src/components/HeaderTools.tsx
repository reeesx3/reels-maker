/**
 * Правый край шапки на всех экранах: идущая загрузка модели, настройки (⚙, Ctrl+,),
 * горячие клавиши (?).
 */
import { formatBytesPair } from "../lib/format";
import { t } from "../lib/strings";
import { useAppStore } from "../store/app";
import { isActiveDownload, useDownloads } from "../store/settings";
import { Button, Kbd } from "../ui";

function GearIcon() {
  return (
    <svg
      aria-hidden
      viewBox="0 0 24 24"
      className="size-4"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" />
      <circle cx="12" cy="12" r="3" />
    </svg>
  );
}

/** Загрузка модели в фоне: процент; клик — раздел «Распознавание речи». */
function DownloadPill() {
  const active = useDownloads((s) => Object.values(s.byModel).find(isActiveDownload));
  const openSettings = useAppStore((s) => s.openSettings);
  if (!active) return null;
  const pct = active.total > 0 ? (active.done / active.total) * 100 : 0;
  return (
    <Button
      kind="ghost"
      size="sm"
      title={formatBytesPair(active.done, active.total)}
      onClick={() => openSettings("speech")}
    >
      <span className="bg-accent-400 size-1.5 animate-pulse rounded-full" aria-hidden />
      {t.app.modelDownloading(active.modelId, pct)}
    </Button>
  );
}

export function HeaderTools({ settings = true }: { settings?: boolean }) {
  const openSettings = useAppStore((s) => s.openSettings);
  const setHelp = useAppStore((s) => s.setHelp);
  return (
    <div className="flex items-center gap-1">
      <DownloadPill />
      {settings && (
        <Button
          kind="ghost"
          size="sm"
          aria-label={t.app.settings}
          title={`${t.app.settings} (Ctrl+,)`}
          aria-keyshortcuts="Control+Comma"
          onClick={() => openSettings()}
        >
          <GearIcon />
          {t.app.settings}
        </Button>
      )}
      <Button
        kind="ghost"
        size="sm"
        aria-label={t.app.hotkeys}
        title={t.app.hotkeys}
        onClick={() => setHelp(true)}
      >
        <Kbd>?</Kbd>
      </Button>
    </div>
  );
}
