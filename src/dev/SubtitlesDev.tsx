/**
 * Dev-блок субтитров (только debug-сборка): выбор стиля, по клипу — «Превью субтитров»
 * (ASS в `preview/`, кроп 9:16 540×960 с вшитыми субтитрами) и команда mpv для проверки
 * файла поверх видео со вшитыми шрифтами.
 */
import { useEffect, useState } from "react";

import { errorText } from "../lib/format";
import {
  exportSubtitlePreview,
  getJobResult,
  listSubtitleStyles,
  openPath,
  runPipeline,
  subtitleFontsDir,
  type ClipsFile,
  type SubtitlePreview,
  type SubtitleStyleId,
  type StyleOption,
} from "../lib/ipc";

const quote = (p: string) => `"${p}"`;

/** Команда mpv: видео без субтитров + ASS + папка вшитых шрифтов. */
const mpvCommand = (p: SubtitlePreview, fontsDir: string) =>
  `mpv ${quote(p.video)} --sub-file=${quote(p.ass)} --sub-fonts-dir=${quote(fontsDir)}`;

export function SubtitlesDev({
  jobId,
  jobStyle,
  running,
}: {
  jobId: string;
  /** `JobOptions.subtitleStyle` задачи. */
  jobStyle: string;
  /** Задача сейчас обрабатывается — перезапуск этапа недоступен. */
  running: boolean;
}) {
  const [styles, setStyles] = useState<(StyleOption & { id: SubtitleStyleId })[]>([]);
  const [style, setStyle] = useState<SubtitleStyleId | null>(null);
  const [file, setFile] = useState<ClipsFile | null>(null);
  const [fontsDir, setFontsDir] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [result, setResult] = useState<{ clipId: string; preview: SubtitlePreview } | null>(null);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    Promise.all([
      listSubtitleStyles(),
      getJobResult(jobId).then((r) => r.clips),
      subtitleFontsDir(),
    ])
      .then(([s, c, f]) => {
        if (cancelled) return;
        // Пресеты (без «Без субтитров»: превью стиля показывает субтитры).
        const presets = s.filter((x): x is typeof x & { id: SubtitleStyleId } => x.id !== "none");
        setStyles(presets);
        const fromJob = presets.find((x) => x.id === jobStyle) ?? presets.find((x) => x.isDefault);
        setStyle(fromJob?.id ?? null);
        setFile(c);
        setFontsDir(f);
      })
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [jobId, jobStyle]);

  const preview = async (clipId: string) => {
    if (!style) return;
    setBusy(clipId);
    setError(null);
    setCopied(false);
    try {
      const p = await exportSubtitlePreview(jobId, clipId, style);
      setResult({ clipId, preview: p });
      await openPath(p.videoWithSubs);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
    }
  };

  const regenerate = async () => {
    setError(null);
    try {
      await runPipeline(jobId, "subtitles");
    } catch (err) {
      setError(errorText(err));
    }
  };

  const command = result ? mpvCommand(result.preview, fontsDir) : null;
  const copy = () => {
    if (!command) return;
    navigator.clipboard
      .writeText(command)
      .then(() => setCopied(true))
      .catch(() => setCopied(false));
  };

  return (
    <section className="rounded-2xl border border-amber-500/30 bg-zinc-900/80 p-4 text-sm select-text">
      <header className="mb-3 flex flex-wrap items-center gap-3">
        <h3 className="font-medium text-amber-300">dev: субтитры</h3>
        <label className="flex items-center gap-2 text-xs text-zinc-400">
          стиль превью
          <select
            value={style ?? ""}
            onChange={(e) => setStyle(e.target.value as SubtitleStyleId)}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-2 py-1 text-xs text-zinc-200"
          >
            {styles.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name} — {s.font}
                {s.isDefault ? " (по умолчанию)" : ""}
              </option>
            ))}
          </select>
        </label>
        {style && (
          <span
            className="inline-block h-3 w-3 rounded-full border border-zinc-600"
            style={{ background: styles.find((s) => s.id === style)?.accent }}
            title="цвет акцента"
          />
        )}
        <button
          type="button"
          disabled={running}
          onClick={() => void regenerate()}
          className="btn-secondary ml-auto px-2 py-1 text-xs disabled:opacity-50"
          title={`subs/<clipId>.ass стилем задачи (${jobStyle})`}
        >
          Перезапустить этап «субтитры»
        </button>
      </header>
      {error && <p className="mb-2 text-red-300">{error}</p>}
      {file && (
        <div className="flex flex-wrap gap-2">
          {file.clips.map((c) => (
            <button
              key={c.id}
              type="button"
              disabled={busy !== null || !style}
              onClick={() => void preview(c.id)}
              className="btn-secondary px-2 py-1 text-xs disabled:opacity-50"
            >
              {busy === c.id ? `${c.id}: готовлю…` : `Превью субтитров ${c.id}`}
            </button>
          ))}
        </div>
      )}
      {result && command && (
        <div className="mt-3 rounded-lg border border-zinc-800 p-2 text-xs">
          <p className="mb-1 text-zinc-400">
            Проверка в mpv ({result.clipId}): видео без субтитров + ASS + вшитые шрифты
          </p>
          <p className="font-mono break-all text-violet-300">{command}</p>
          <button type="button" onClick={copy} className="btn-secondary mt-2 px-2 py-1 text-xs">
            {copied ? "Скопировано" : "Скопировать"}
          </button>
        </div>
      )}
      <p className="mt-2 text-xs text-zinc-500">
        Рамка безопасной зоны на превью — переменная окружения REELS_SUBS_SAFEZONE=1 при запуске
        приложения.
      </p>
    </section>
  );
}
