/**
 * Модели распознавания речи: список, загрузка (общая с задачами), отмена, удаление,
 * «Указать файл…». Настройки и мастер первого запуска.
 */
import { useState } from "react";

import { importFromFile, startDownload } from "../hooks/useModels";
import { errorText, formatBytes, formatBytesPair } from "../lib/format";
import { cancelModelDownload, deleteModel, type ModelInfo, type ModelProgress } from "../lib/ipc";
import { t } from "../lib/strings";
import { isActiveDownload, useDownloads } from "../store/settings";
import { toast } from "../store/toasts";
import { Button, Confirm, ProgressBar } from "../ui";

/** Ход загрузки: полоса и «120 МБ из 547 МБ». */
export function DownloadProgress({ e }: { e: ModelProgress }) {
  const pct = e.total > 0 ? (e.done / e.total) * 100 : 0;
  const text =
    e.phase === "waiting"
      ? t.settings.waiting
      : e.phase === "verify"
        ? t.settings.verifying
        : formatBytesPair(e.done, e.total);
  return (
    <div className="flex min-w-48 flex-1 flex-col gap-1">
      <ProgressBar pct={pct} />
      <span className="text-dim text-xs">{text}</span>
    </div>
  );
}

/** Кнопки модели: скачать / продолжить, отменить, удалить, указать файл. */
export function ModelActions({ model, onChanged }: { model: ModelInfo; onChanged: () => void }) {
  const live = useDownloads((s) => s.byModel[model.id]);
  const active = isActiveDownload(live) ? live : model.download;
  const [busy, setBusy] = useState<"import" | "delete" | null>(null);
  const [askDelete, setAskDelete] = useState(false);

  const run = async (kind: "import" | "delete", action: () => Promise<unknown>) => {
    setBusy(kind);
    try {
      await action();
      onChanged();
    } catch (err) {
      toast({ text: errorText(err), tone: "err" });
    } finally {
      setBusy(null);
    }
  };

  if (active && isActiveDownload(active)) {
    return (
      <div className="flex w-full flex-wrap items-center gap-2">
        <DownloadProgress e={active} />
        <Button
          size="sm"
          disabled={model.inUse}
          title={model.inUse ? t.settings.modelInUse : undefined}
          onClick={() =>
            void cancelModelDownload(model.id).catch((err: unknown) =>
              toast({ text: errorText(err), tone: "err" }),
            )
          }
        >
          {t.settings.cancelDownload}
        </Button>
      </div>
    );
  }

  const partial = !model.installed && live?.phase === "cancelled" && live.done > 0;
  return (
    <div className="flex flex-wrap items-center gap-2">
      {model.installed ? (
        <Button
          kind="ghost"
          size="sm"
          disabled={busy !== null || model.inUse}
          title={model.inUse ? t.settings.modelInUse : undefined}
          onClick={() => setAskDelete(true)}
        >
          {t.settings.deleteModel}
        </Button>
      ) : (
        <>
          <Button size="sm" disabled={busy !== null} onClick={() => void startDownload(model.id)}>
            {partial ? t.settings.resume : t.settings.download}
          </Button>
          <Button
            kind="ghost"
            size="sm"
            disabled={busy !== null}
            onClick={() => void run("import", () => importFromFile(model.id))}
          >
            {busy === "import" ? t.settings.importing : t.settings.importFile}
          </Button>
        </>
      )}
      {live?.phase === "cancelled" && live.done > 0 && !model.installed && (
        <span className="text-dim text-xs">{t.onboarding.cancelled(formatBytes(live.done))}</span>
      )}
      {askDelete && (
        <Confirm
          title={t.settings.deleteModelTitle(model.id)}
          text={t.settings.deleteModelText}
          confirm={t.settings.deleteModel}
          danger
          onAnswer={(ok) => {
            setAskDelete(false);
            if (ok) void run("delete", () => deleteModel(model.id));
          }}
        />
      )}
    </div>
  );
}
