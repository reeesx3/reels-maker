/**
 * Dev-панель: рендерится только при `import.meta.env.DEV` (см. Import.tsx), в release-сборку
 * не попадает. Показывает HwInfo, проверку энкодеров и метаданные ffprobe для выбранного файла.
 */
import { useEffect, useState, type ReactNode } from "react";

import {
  errorText,
  formatBitrate,
  formatBytes,
  formatDateTime,
  formatDuration,
  formatFps,
  formatMb,
} from "../lib/format";
import { ApiKeysPanel } from "../components/ApiKeysDialog";
import { getHwInfo, probeFile, type HwInfo, type SourceInfo } from "../lib/ipc";
import { useAppStore } from "../store/app";
import { WhisperDev } from "./WhisperDev";

type ProbeState = { path: string; info: SourceInfo } | { path: string; error: string };

export function DevPanel({ sourcePath }: { sourcePath: string | null }) {
  const hwInfo = useAppStore((s) => s.hwInfo);
  const setHwInfo = useAppStore((s) => s.setHwInfo);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const [probe, setProbe] = useState<ProbeState | null>(null);

  useEffect(() => {
    if (!sourcePath) return;
    let cancelled = false;
    probeFile(sourcePath)
      .then((info) => !cancelled && setProbe({ path: sourcePath, info }))
      .catch((err: unknown) => !cancelled && setProbe({ path: sourcePath, error: errorText(err) }));
    return () => {
      cancelled = true;
    };
  }, [sourcePath]);

  const refresh = async () => {
    setRefreshing(true);
    setRefreshError(null);
    try {
      setHwInfo(await getHwInfo(true));
    } catch (err) {
      setRefreshError(errorText(err));
    } finally {
      setRefreshing(false);
    }
  };

  const currentProbe = probe && probe.path === sourcePath ? probe : null;

  return (
    <section className="w-full max-w-3xl rounded-2xl border border-amber-500/30 bg-zinc-900/80 p-5 text-sm select-text">
      <header className="mb-4 flex items-center gap-3">
        <h2 className="font-semibold text-amber-300">Dev-панель</h2>
        <span className="text-xs text-zinc-500">только debug-сборка</span>
        {hwInfo?.forcedCpu && (
          <span className="rounded-md bg-amber-500/20 px-2 py-0.5 font-mono text-xs text-amber-200">
            REELS_HW_FORCE_CPU=1
          </span>
        )}
        <button
          type="button"
          onClick={() => void refresh()}
          disabled={refreshing}
          className="btn-secondary ml-auto py-1.5 disabled:cursor-wait disabled:opacity-60"
        >
          {refreshing ? "Проверяю…" : "Перепроверить"}
        </button>
      </header>

      {refreshError && <p className="mb-3 text-red-300">{refreshError}</p>}
      {hwInfo ? <HwCard hw={hwInfo} /> : <p className="text-zinc-400">Определяю железо…</p>}
      {hwInfo && <WhisperDev hw={hwInfo} />}
      <div className="mt-5 border-t border-zinc-800 pt-4">
        <h3 className="mb-2 font-medium text-zinc-300">Ключи AI</h3>
        <ApiKeysPanel />
      </div>

      {sourcePath && (
        <div className="mt-5 border-t border-zinc-800 pt-4">
          <h3 className="mb-2 font-medium text-zinc-300">ffprobe</h3>
          {!currentProbe ? (
            <p className="text-zinc-400">Читаю метаданные…</p>
          ) : "error" in currentProbe ? (
            <p className="text-red-300">{currentProbe.error}</p>
          ) : (
            <ProbeTable info={currentProbe.info} />
          )}
        </div>
      )}
    </section>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-zinc-500">{label}</dt>
      <dd className="text-zinc-200">{children}</dd>
    </>
  );
}

const Mark = ({ ok }: { ok: boolean }) =>
  ok ? <span className="text-emerald-400">да</span> : <span className="text-red-400">нет</span>;

function HwCard({ hw }: { hw: HwInfo }) {
  return (
    <div className="flex flex-col gap-4">
      <dl className="grid grid-cols-[10rem_1fr] gap-x-4 gap-y-1.5">
        <Row label="ОС">
          {hw.os} {hw.osVersion} · {hw.arch}
        </Row>
        <Row label="CPU">
          {hw.cpu.name} · {hw.cpu.physicalCores} физ. / {hw.cpu.logicalCores} лог. ядер
        </Row>
        <Row label="RAM">
          {formatMb(hw.ramTotalMb)} (свободно {formatMb(hw.ramAvailableMb)})
        </Row>
        <Row label="GPU">
          {hw.gpus.length === 0 ? (
            <span className="text-zinc-400">нет</span>
          ) : (
            <ul className="flex flex-col gap-0.5">
              {hw.gpus.map((g) => (
                <li key={`${g.name}-${g.driverVersion}`}>
                  {g.name}{" "}
                  <span className="text-zinc-500">
                    · {g.vendor} · {g.integrated ? "встроенная" : "дискретная"} · VRAM{" "}
                    {formatMb(g.dedicatedVramMb)}
                    {g.driverVersion && ` · драйвер ${g.driverVersion}`}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </Row>
        <Row label="Vulkan">
          <Mark ok={hw.vulkanAvailable} />
        </Row>
        <Row label="ffmpeg">
          {hw.ffmpeg.found ? (
            <>
              {hw.ffmpeg.version} · libass <Mark ok={hw.ffmpeg.hasLibass} /> · libx264{" "}
              <Mark ok={hw.ffmpeg.hasLibx264} />
            </>
          ) : (
            <span className="text-red-300">{hw.ffmpeg.error}</span>
          )}
        </Row>
        <Row label="whisper-cli">
          {hw.whisper.found ? (
            (hw.whisper.version ?? "найден (версия неизвестна)")
          ) : (
            <span className="text-red-300">{hw.whisper.error}</span>
          )}
        </Row>
        <Row label="Лучший энкодер">
          <span className="font-mono text-violet-300">{hw.bestEncoder ?? "—"}</span>
        </Row>
        <Row label="Модель whisper">
          <span className="font-mono text-violet-300">{hw.recommendedModel}</span>
          <span className="block text-xs text-zinc-400">{hw.modelReason}</span>
        </Row>
        <Row label="Проверено">
          {hw.detectedAt ? formatDateTime(hw.detectedAt) : "—"}
          {hw.fromCache && <span className="text-zinc-500"> · из кэша hw.json</span>}
        </Row>
      </dl>

      {hw.encoders.length > 0 && (
        <table className="w-full text-left">
          <thead className="text-xs text-zinc-500">
            <tr>
              <th className="py-1 font-normal">Энкодер</th>
              <th className="py-1 font-normal">Результат</th>
              <th className="py-1 text-right font-normal">мс</th>
            </tr>
          </thead>
          <tbody>
            {hw.encoders.map((e) => (
              <tr key={e.name} className="border-t border-zinc-800 align-top">
                <td className="py-1.5 pr-4 font-mono">{e.name}</td>
                <td className="py-1.5 pr-4">
                  {e.ok ? (
                    <span className="text-emerald-400">работает</span>
                  ) : (
                    <span className="text-red-300">{e.error ?? "ошибка"}</span>
                  )}
                </td>
                <td className="py-1.5 text-right tabular-nums">{e.ms}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

function ProbeTable({ info }: { info: SourceInfo }) {
  return (
    <dl className="grid grid-cols-[10rem_1fr] gap-x-4 gap-y-1.5">
      <Row label="Длительность">
        {formatDuration(info.durationSec)}{" "}
        <span className="text-zinc-500">({info.durationSec} с)</span>
      </Row>
      <Row label="Кадр">
        {info.width}×{info.height}
        {info.rotation !== 0 && (
          <>
            {" "}
            · поворот {info.rotation}° → на экране {info.displayWidth}×{info.displayHeight}
          </>
        )}
      </Row>
      <Row label="FPS">{formatFps(info.fps)}</Row>
      <Row label="Видео">
        {info.videoCodec}
        {info.pixFmt && ` · ${info.pixFmt}`}
      </Row>
      <Row label="Битрейт">{info.bitrate ? formatBitrate(info.bitrate) : "—"}</Row>
      <Row label="Размер">{formatBytes(info.sizeBytes)}</Row>
      <Row label="Аудио">
        {info.audio
          ? `${info.audio.codec} · ${info.audio.sampleRate} Гц · ${info.audio.channels} кан.`
          : "нет"}
      </Row>
    </dl>
  );
}
