import type { JobResultItem } from "../../lib/ipc";
import { t } from "../../lib/strings";
import { Button, Dialog } from "../../ui";

/** «Добавить клип» — заготовка: панель транскрипта (поиск, выбор слов, превью) — следующий шаг. */
export function TranscriptPanel({
  onClose,
}: {
  jobId: string;
  clips: readonly JobResultItem[];
  onClose: () => void;
  onAdded: (clipId: string) => void;
}) {
  return (
    <Dialog
      title={t.transcript.title}
      onClose={onClose}
      footer={<Button onClick={onClose}>{t.app.close}</Button>}
    >
      {t.transcript.pick}
    </Dialog>
  );
}
