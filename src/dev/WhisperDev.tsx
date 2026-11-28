/**
 * Dev-блоки распознавания речи (только debug-сборка): модели whisper, устройства Vulkan,
 * выбор бэкенда и `whisper-gpu.json`; для готовой задачи — экспорт SRT по словам и
 * первые слова с таймкодами.
 */
import { useEffect, useState } from "react";

import { errorText, formatBytes } from "../lib/format";
import {
  deleteModel,
  downloadModel,
  exportTranscriptSrt,
  getTranscript,
  importModel,
  listModels,
  onModelProgress,
  pickModelFile,
  resetWhisperGpu,
  whisperGpuInfo,
  type HwInfo,
  type ModelInfo,
  type ModelProgress,
  type Transcript,
  type WhisperGpuInfo,
} from "../lib/ipc";

const PHASE_LABELS: Record<ModelProgress["phase"], string> = {
  waiting: "ждёт другую загрузку",
  download: "скачивание",
  verify: "проверка SHA256",
  done: "готово",
  cancelled: "отменено",
  error: "ошибка",
};

const hex4 = (n: number) => `0x${n.toString(16).toUpperCase().padStart(4, "0")}`;

export function WhisperDev({ hw }: { hw: HwInfo }) {
  const [models, setModels] = useState<ModelInfo[] | null>(null);
  const [gpu, setGpu] = useState<WhisperGpuInfo | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [progress, setProgress] = useState<ModelProgress | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Увеличивается после каждого действия — список моделей и состояние GPU перечитываются.
  const [version, setVersion] = useState(0);

  useEffect(() => {
    let cancelled = false;
    Promise.all([listModels(), whisperGpuInfo()])
      .then(([m, g]) => {
        if (cancelled) return;
        setModels(m);
        setGpu(g);
      })
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [hw, version]);

  useEffect(() => {
    const unlisten = onModelProgress(setProgress);
    return () => {
      void unlisten.then((f) => f());
    };
  }, []);

  const act = async (key: string, action: () => Promise<unknown>) => {
    setBusy(key);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
      setProgress(null);
      setVersion((v) => v + 1);
    }
  };

  const importFile = async (id: string) => {
    const path = await pickModelFile();
    if (path) await importModel(id, path);
  };

  return (
    <div className="mt-5 flex flex-col gap-4 border-t border-zinc-800 pt-4">
      <h3 className="font-medium text-zinc-300">Распознавание речи</h3>
      {error && <p className="text-red-300">{error}</p>}

      {models && (
        <table className="w-full text-left">
          <thead className="text-xs text-zinc-500">
            <tr>
              <th className="py-1 font-normal">Модель</th>
              <th className="py-1 font-normal">Размер</th>
              <th className="py-1 font-normal">Состояние</th>
              <th className="py-1 font-normal" />
            </tr>
          </thead>
          <tbody>
            {models.map((m) => {
              const live = busy === `dl-${m.id}` && progress?.modelId === m.id ? progress : null;
              return (
                <tr key={m.id} className="border-t border-zinc-800 align-top">
                  <td className="py-1.5 pr-4 font-mono">
                    {m.id}
                    {m.recommended && <span className="ml-2 text-xs text-violet-300">выбрана</span>}
                  </td>
                  <td className="py-1.5 pr-4 tabular-nums">{formatBytes(m.sizeBytes)}</td>
                  <td className="py-1.5 pr-4">
                    {live ? (
                      <span className="text-amber-200 tabular-nums">
                        {PHASE_LABELS[live.phase]}{" "}
                        {live.total > 0 && `${Math.floor((live.done * 100) / live.total)} %`}
                      </span>
                    ) : m.installed ? (
                      <span className="text-emerald-400">установлена</span>
                    ) : (
                      <span className="text-zinc-500">нет</span>
                    )}
                  </td>
                  <td className="flex justify-end gap-2 py-1">
                    {!m.installed && (
                      <button
                        type="button"
                        disabled={busy !== null}
                        onClick={() => void act(`dl-${m.id}`, () => downloadModel(m.id))}
                        className="btn-secondary px-2 py-1 text-xs disabled:opacity-50"
                      >
                        Скачать
                      </button>
                    )}
                    <button
                      type="button"
                      disabled={busy !== null}
                      onClick={() => void act(`imp-${m.id}`, () => importFile(m.id))}
                      className="btn-secondary px-2 py-1 text-xs disabled:opacity-50"
                    >
                      {busy === `imp-${m.id}` ? "Проверка…" : "Указать файл"}
                    </button>
                    {m.installed && (
                      <button
                        type="button"
                        disabled={busy !== null}
                        onClick={() => void act(`del-${m.id}`, () => deleteModel(m.id))}
                        className="btn-secondary px-2 py-1 text-xs disabled:opacity-50"
                      >
                        Удалить
                      </button>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}

      <div>
        <h4 className="mb-1 text-xs text-zinc-500">Устройства Vulkan (GGML_VK_VISIBLE_DEVICES)</h4>
        {hw.vulkanDevices.length === 0 ? (
          <p className="text-zinc-400">нет</p>
        ) : (
          <table className="w-full text-left">
            <tbody>
              {hw.vulkanDevices.map((d) => (
                <tr
                  key={d.index}
                  className={`border-t border-zinc-800 ${gpu?.deviceIndex === d.index ? "text-violet-200" : ""}`}
                >
                  <td className="py-1 pr-3 font-mono">{d.index}</td>
                  <td className="py-1 pr-3">{d.name}</td>
                  <td className="py-1 pr-3 text-zinc-400">{d.type}</td>
                  <td className="py-1 pr-3 font-mono text-xs text-zinc-500">
                    {hex4(d.vendorId)}:{hex4(d.deviceId)}
                  </td>
                  <td className="py-1 font-mono text-xs text-zinc-500">{d.luid ?? "—"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>

      {gpu && (
        <dl className="grid grid-cols-[10rem_1fr] gap-x-4 gap-y-1.5">
          <dt className="text-zinc-500">Бэкенд ({gpu.model})</dt>
          <dd className="text-zinc-200">{gpu.choice}</dd>
          <dt className="text-zinc-500">whisper-gpu.json</dt>
          <dd className="text-zinc-200">
            {gpu.record ? (
              <>
                <span className={gpu.recordApplies ? "text-amber-200" : "text-zinc-500"}>
                  {gpu.record.mode === "cpu" ? "GPU отключена" : "без матричных ядер"}
                  {!gpu.recordApplies && " (не действует: другое железо или модель)"}
                </span>
                <span className="block text-xs text-zinc-400">{gpu.record.reason}</span>
              </>
            ) : (
              <span className="text-zinc-500">записи нет</span>
            )}
            <button
              type="button"
              disabled={busy !== null || !gpu.record}
              onClick={() => void act("gpu-reset", resetWhisperGpu)}
              className="btn-secondary mt-1 block px-2 py-1 text-xs disabled:opacity-50"
            >
              Перепроверить GPU
            </button>
          </dd>
        </dl>
      )}
    </div>
  );
}

const fmtSec = (s: number) => s.toFixed(2);

/** Для задачи с готовой транскрипцией: экспорт SRT по словам и первые 30 слов. */
export function TranscriptDev({ jobId }: { jobId: string }) {
  const [transcript, setTranscript] = useState<Transcript | null>(null);
  const [srtPath, setSrtPath] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    getTranscript(jobId)
      .then((t) => !cancelled && setTranscript(t))
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [jobId]);

  const exportSrt = async () => {
    setError(null);
    try {
      setSrtPath(await exportTranscriptSrt(jobId));
    } catch (err) {
      setError(errorText(err));
    }
  };

  return (
    <section className="rounded-2xl border border-amber-500/30 bg-zinc-900/80 p-4 text-sm select-text">
      <header className="mb-3 flex items-center gap-3">
        <h3 className="font-medium text-amber-300">dev: транскрипция</h3>
        {transcript && (
          <span className="text-xs text-zinc-400">
            {transcript.language} · {transcript.model} · {transcript.backend} ·{" "}
            {transcript.words.length} слов
          </span>
        )}
        <button
          type="button"
          onClick={() => void exportSrt()}
          className="btn-secondary ml-auto px-2 py-1 text-xs"
        >
          Экспорт SRT по словам
        </button>
      </header>
      {error && <p className="text-red-300">{error}</p>}
      {srtPath && <p className="mb-2 font-mono text-xs break-all text-zinc-400">{srtPath}</p>}
      {transcript && (
        <ol className="grid grid-cols-[repeat(auto-fill,minmax(9rem,1fr))] gap-x-4 gap-y-0.5 font-mono text-xs">
          {transcript.words.slice(0, 30).map((w) => (
            <li key={w.i} title={`p = ${w.p.toFixed(2)}`}>
              <span className="text-zinc-500">
                {fmtSec(w.start)}–{fmtSec(w.end)}
              </span>{" "}
              <span className="text-zinc-100">{w.w}</span>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}
