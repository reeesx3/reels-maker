/**
 * Dev-блок рендера (только debug-сборка): запуск этапа `render`, таблица из
 * `out/render.json` (клип, статус, энкодер, время, размер, битрейт, LUFS), «Открыть ролик»
 * и «Открыть папку out». Экран результатов — этап 7.
 */
import { useEffect, useState } from "react";

import { errorText, formatBitrate, formatBytes } from "../lib/format";
import { getRenderReport, jobDir, openPath, runPipeline, type RenderReport } from "../lib/ipc";

const lufs = (v: number | null | undefined) => (v == null ? "—" : v.toFixed(1));

export function RenderDev({
  jobId,
  rendered,
  running,
}: {
  jobId: string;
  /** Этап `render` уже `done` — показать отчёт. */
  rendered: boolean;
  /** Задача сейчас обрабатывается — запуск этапа недоступен. */
  running: boolean;
}) {
  const [report, setReport] = useState<RenderReport | null>(null);
  const [dir, setDir] = useState("");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    jobDir(jobId)
      .then((d) => !cancelled && setDir(d))
      .catch(() => undefined);
    if (rendered) {
      getRenderReport(jobId)
        .then((r) => !cancelled && setReport(r))
        .catch((err: unknown) => !cancelled && setError(errorText(err)));
    }
    return () => {
      cancelled = true;
    };
  }, [jobId, rendered]);

  const run = async () => {
    setError(null);
    try {
      await runPipeline(jobId, "render");
    } catch (err) {
      setError(errorText(err));
    }
  };

  const open = (rel: string) => {
    setError(null);
    openPath(jobId, `${dir}\\${rel.replaceAll("/", "\\")}`).catch((err: unknown) =>
      setError(errorText(err)),
    );
  };

  return (
    <section className="rounded-2xl border border-amber-500/30 bg-zinc-900/80 p-4 text-sm select-text">
      <header className="mb-3 flex flex-wrap items-center gap-3">
        <h3 className="font-medium text-amber-300">dev: рендер</h3>
        {report && (
          <span className="text-xs text-zinc-400">
            {report.encoder}, пул {report.parallel}
          </span>
        )}
        <button
          type="button"
          disabled={running}
          onClick={() => void run()}
          className="btn-secondary ml-auto px-2 py-1 text-xs disabled:opacity-50"
          title='run_pipeline(jobId, "render")'
        >
          {rendered ? "Перезапустить рендер" : "Рендер"}
        </button>
        {report && (
          <button
            type="button"
            onClick={() => open("out")}
            className="btn-secondary px-2 py-1 text-xs"
          >
            Открыть папку out
          </button>
        )}
      </header>
      {error && <p className="mb-2 text-red-300">{error}</p>}
      {report && report.warnings.length > 0 && (
        <ul className="mb-2 list-disc pl-5 text-xs text-amber-200">
          {report.warnings.map((w) => (
            <li key={w}>{w}</li>
          ))}
        </ul>
      )}
      {report && (
        <table className="w-full text-left text-xs">
          <thead className="text-zinc-500">
            <tr>
              <th className="py-1">клип</th>
              <th>статус</th>
              <th>энкодер</th>
              <th>время</th>
              <th>размер</th>
              <th>битрейт</th>
              <th title="до → после, режим">LUFS</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {report.clips.map((c) => (
              <tr key={c.id} className="border-t border-zinc-800">
                <td className="py-1 font-mono">{c.id}</td>
                <td className={c.status === "done" ? "text-emerald-300" : "text-red-300"}>
                  {c.status === "done" ? "готов" : (c.error ?? "ошибка")}
                </td>
                <td>{c.encoder ?? "—"}</td>
                <td>{(c.ms / 1000).toFixed(1)} с</td>
                <td>{c.sizeBytes != null ? formatBytes(c.sizeBytes) : "—"}</td>
                <td>{c.bitrate != null ? formatBitrate(c.bitrate) : "—"}</td>
                <td>
                  {c.loudness
                    ? `${lufs(c.loudness.inputI)} → ${lufs(c.loudness.outputI)} (${c.loudness.mode})`
                    : "—"}
                </td>
                <td className="text-right">
                  {c.file && (
                    <button
                      type="button"
                      onClick={() => open(c.file ?? "")}
                      className="btn-secondary px-2 py-0.5 text-xs"
                    >
                      Открыть ролик
                    </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <p className="mt-2 text-xs text-zinc-500">
        Отладка: REELS_RENDER_ENCODER, REELS_RENDER_PARALLEL, REELS_RENDER_BREAK_HW=1,
        REELS_RENDER_FAIL=&lt;clipId&gt; при запуске приложения.
      </p>
    </section>
  );
}
