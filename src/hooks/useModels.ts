import { useEffect, useState } from "react";

import { errorText } from "../lib/format";
import { downloadModel, importModel, listModels, pickModelFile, type ModelInfo } from "../lib/ipc";
import { t } from "../lib/strings";
import { isActiveDownload, useDownloads } from "../store/settings";
import { toast } from "../store/toasts";

/** Список моделей; перечитывается, когда любая загрузка закончилась. */
export function useModels() {
  const [models, setModels] = useState<ModelInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  // Отпечаток завершённых загрузок: сменился — список перечитать.
  const finished = useDownloads((s) =>
    Object.values(s.byModel)
      .filter((e) => !isActiveDownload(e))
      .map((e) => `${e.modelId}:${e.phase}:${e.done}`)
      .join("|"),
  );
  useEffect(() => {
    let cancelled = false;
    listModels()
      .then((m) => !cancelled && setModels(m))
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [version, finished]);
  return { models, error, reload: () => setVersion((v) => v + 1) };
}

/** Скачать модель; ошибка (не отмена) — тост. */
export async function startDownload(id: string): Promise<boolean> {
  try {
    await downloadModel(id);
    return true;
  } catch (err) {
    const last = useDownloads.getState().byModel[id];
    if (last?.phase !== "cancelled") {
      toast({ text: t.onboarding.failed(errorText(err)), tone: "err" });
    }
    return false;
  }
}

/** «Указать файл модели…»: выбор, проверка размера и SHA256, копирование. */
export async function importFromFile(id: string): Promise<boolean> {
  const path = await pickModelFile();
  if (!path) return false;
  await importModel(id, path);
  return true;
}
