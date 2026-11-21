/**
 * Dev-блоки выбора моментов (только debug-сборка):
 * - «Ключи AI» — маска, ввод, проверка и удаление ключей Gemini и Groq (онбординг и экран
 *   настроек этапа 10 будут вызывать те же команды);
 * - таблица клипов готовой задачи с кнопкой «Превью» (быстрый перекод фрагмента 360p).
 */
import { useEffect, useState } from "react";

import { errorText } from "../lib/format";
import {
  exportClipPreview,
  getApiKeys,
  getClips,
  getTranscript,
  openPath,
  setApiKey,
  testApiKey,
  type ApiKeyCheck,
  type ApiKeyStatus,
  type ClipProvider,
  type ClipsFile,
  type LlmProvider,
  type Transcript,
} from "../lib/ipc";

const PROVIDERS: { id: LlmProvider; name: string; url: string; hint: string }[] = [
  {
    id: "gemini",
    name: "Gemini",
    url: "https://aistudio.google.com/apikey",
    hint: "основной источник; бесплатный ключ в Google AI Studio",
  },
  {
    id: "groq",
    name: "Groq",
    url: "https://console.groq.com/keys",
    hint: "запасной источник; бесплатный ключ в консоли Groq",
  },
];

export function ApiKeysDev() {
  const [keys, setKeys] = useState<ApiKeyStatus[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);

  useEffect(() => {
    let cancelled = false;
    getApiKeys()
      .then((k) => !cancelled && setKeys(k))
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [version]);

  return (
    <div className="mt-5 flex flex-col gap-3 border-t border-zinc-800 pt-4">
      <h3 className="font-medium text-zinc-300">Ключи AI</h3>
      {error && <p className="text-red-300">{error}</p>}
      {PROVIDERS.map((p) => (
        <KeyRow
          key={p.id}
          provider={p}
          status={keys?.find((k) => k.provider === p.id) ?? null}
          onChanged={() => setVersion((v) => v + 1)}
        />
      ))}
      <p className="text-xs text-zinc-500">
        Ключи хранятся в Windows Credential Manager (служба ReelsMaker). В облако уходит только
        текст транскрипта; на бесплатном тарифе Gemini Google может использовать его для улучшения
        своих продуктов.
      </p>
    </div>
  );
}

function KeyRow({
  provider,
  status,
  onChanged,
}: {
  provider: (typeof PROVIDERS)[number];
  status: ApiKeyStatus | null;
  onChanged: () => void;
}) {
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState<"save" | "test" | "delete" | null>(null);
  const [check, setCheck] = useState<ApiKeyCheck | null>(null);
  const [error, setError] = useState<string | null>(null);

  const act = async (kind: "save" | "test" | "delete", action: () => Promise<void>) => {
    setBusy(kind);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
    }
  };

  const save = () =>
    act("save", async () => {
      await setApiKey(provider.id, input);
      setInput("");
      setCheck(null);
      onChanged();
    });
  const test = () =>
    act("test", async () => {
      setCheck(null);
      setCheck(await testApiKey(provider.id));
    });
  const remove = () =>
    act("delete", async () => {
      await setApiKey(provider.id, null);
      setCheck(null);
      onChanged();
    });

  return (
    <div className="rounded-xl border border-zinc-800 p-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="w-16 font-medium text-zinc-200">{provider.name}</span>
        <span className="font-mono text-xs text-zinc-400">
          {status?.set ? status.masked : "не задан"}
          {status?.fromEnv && (
            <span className="ml-2 rounded bg-amber-500/20 px-1.5 py-0.5 text-amber-200">
              из окружения
            </span>
          )}
        </span>
        <input
          type="password"
          value={input}
          onChange={(e) => setInput(e.target.value)}
          placeholder="вставьте ключ"
          autoComplete="off"
          spellCheck={false}
          aria-label={`Ключ ${provider.name}`}
          className="ml-auto w-56 rounded-lg border border-zinc-700 bg-zinc-950 px-2 py-1 font-mono text-xs"
        />
        <button
          type="button"
          disabled={busy !== null || !input.trim()}
          onClick={() => void save()}
          className="btn-secondary px-2 py-1 text-xs disabled:opacity-50"
        >
          {busy === "save" ? "Сохраняю…" : "Сохранить"}
        </button>
        <button
          type="button"
          disabled={busy !== null || !status?.set}
          onClick={() => void test()}
          className="btn-secondary px-2 py-1 text-xs disabled:opacity-50"
        >
          {busy === "test" ? "Проверяю…" : "Проверить"}
        </button>
        <button
          type="button"
          disabled={busy !== null || !status?.set || status.fromEnv}
          onClick={() => void remove()}
          className="btn-secondary px-2 py-1 text-xs disabled:opacity-50"
        >
          Удалить
        </button>
      </div>
      <UrlLine label={provider.hint} url={provider.url} />
      {check && (
        <p className={`mt-1 text-xs ${check.ok ? "text-emerald-400" : "text-red-300"}`}>
          {check.message}
        </p>
      )}
      {error && <p className="mt-1 text-xs text-red-300">{error}</p>}
    </div>
  );
}

/** Ссылка текстом + копирование (внешний браузер без плагина opener не открыть). */
function UrlLine({ label, url }: { label: string; url: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    navigator.clipboard
      .writeText(url)
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      })
      .catch(() => setCopied(false));
  };
  return (
    <p className="mt-1 flex items-baseline gap-2 text-xs">
      <span className="shrink-0 text-zinc-500">{label}:</span>
      <span className="font-mono break-all text-violet-300">{url}</span>
      <button
        type="button"
        onClick={copy}
        className="shrink-0 cursor-pointer text-zinc-400 hover:text-zinc-200"
      >
        {copied ? "скопировано" : "копировать"}
      </button>
    </p>
  );
}

const PROVIDER_LABELS: Record<ClipProvider, { text: string; className: string }> = {
  gemini: { text: "Gemini", className: "text-sky-300" },
  groq: { text: "Groq", className: "text-orange-300" },
  heuristic: { text: "без AI", className: "text-zinc-400" },
};

const clock = (t: number) => {
  const s = Math.max(0, t);
  const m = Math.floor(s / 60);
  return `${String(m).padStart(2, "0")}:${(s - m * 60).toFixed(1).padStart(4, "0")}`;
};

/** Первое и последнее предложение текста клипа (по словам транскрипта). */
function edges(t: Transcript, startWord: number, endWord: number): [string, string] {
  const words = t.words.slice(startWord, endWord + 1).map((w) => w.w);
  const isEnd = (w: string) => /[.!?…]["»”')\]]*$/.test(w);
  const firstEnd = words.findIndex(isEnd);
  const first = words.slice(0, firstEnd >= 0 ? firstEnd + 1 : Math.min(words.length, 12));
  let lastStart = words.length - 1;
  while (lastStart > 0 && !isEnd(words[lastStart - 1] ?? "")) lastStart--;
  const last = words.slice(Math.max(lastStart, words.length - 25));
  return [first.join(" "), last.join(" ")];
}

/** Для задачи с готовым выбором моментов: таблица клипов, причина без AI, превью. */
export function ClipsDev({ jobId }: { jobId: string }) {
  const [file, setFile] = useState<ClipsFile | null>(null);
  const [transcript, setTranscript] = useState<Transcript | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    Promise.all([getClips(jobId), getTranscript(jobId)])
      .then(([c, t]) => {
        if (cancelled) return;
        setFile(c);
        setTranscript(t);
      })
      .catch((err: unknown) => !cancelled && setError(errorText(err)));
    return () => {
      cancelled = true;
    };
  }, [jobId]);

  const preview = async (clipId: string) => {
    setBusy(clipId);
    setError(null);
    try {
      const path = await exportClipPreview(jobId, clipId);
      await openPath(jobId, path);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <section className="rounded-2xl border border-amber-500/30 bg-zinc-900/80 p-4 text-sm select-text">
      <header className="mb-3 flex flex-wrap items-center gap-3">
        <h3 className="font-medium text-amber-300">dev: моменты</h3>
        {file && (
          <span className="text-xs text-zinc-400">
            {file.clips.length} клипов · частей {file.meta.chunks} · источники:{" "}
            {file.meta.providers.map((p) => PROVIDER_LABELS[p].text).join(", ")}
            {file.meta.models.length > 0 && ` · ${file.meta.models.join(", ")}`} · промпт{" "}
            {file.meta.promptVersion}
          </span>
        )}
      </header>
      {file?.meta.fallbackReason && (
        <p className="mb-3 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-amber-100">
          {file.meta.fallbackReason}
        </p>
      )}
      {error && <p className="mb-2 text-red-300">{error}</p>}
      {file && transcript && (
        <table className="w-full text-left text-xs">
          <thead className="text-zinc-500">
            <tr>
              <th className="py-1 pr-2 font-normal">#</th>
              <th className="py-1 pr-2 font-normal">Время</th>
              <th className="py-1 pr-2 font-normal">Длит.</th>
              <th className="py-1 pr-2 font-normal">Score</th>
              <th className="py-1 pr-2 font-normal">Источник</th>
              <th className="py-1 pr-2 font-normal">Заголовок / хук / текст</th>
              <th className="py-1 font-normal" />
            </tr>
          </thead>
          <tbody>
            {file.clips.map((c, i) => {
              const [first, last] = edges(transcript, c.startWord, c.endWord);
              const prov = PROVIDER_LABELS[c.provider];
              return (
                <tr key={c.id} className="border-t border-zinc-800 align-top">
                  <td className="py-1.5 pr-2 tabular-nums">{i + 1}</td>
                  <td className="py-1.5 pr-2 font-mono whitespace-nowrap tabular-nums">
                    {clock(c.start)}–{clock(c.end)}
                  </td>
                  <td className="py-1.5 pr-2 whitespace-nowrap tabular-nums">
                    {(c.end - c.start).toFixed(1)} с
                  </td>
                  <td className="py-1.5 pr-2 tabular-nums">{c.score}</td>
                  <td className={`py-1.5 pr-2 ${prov.className}`}>{prov.text}</td>
                  <td className="py-1.5 pr-2">
                    <p className="font-medium text-zinc-100">{c.title}</p>
                    <p className="text-zinc-300">{c.hook}</p>
                    <p className="mt-1 text-zinc-500">
                      <span className="text-zinc-400">начало:</span> {first}
                    </p>
                    <p className="text-zinc-500">
                      <span className="text-zinc-400">конец:</span> {last}
                    </p>
                    <p className="mt-1 text-zinc-500 italic">{c.reason}</p>
                  </td>
                  <td className="py-1">
                    <button
                      type="button"
                      disabled={busy !== null}
                      onClick={() => void preview(c.id)}
                      className="btn-secondary px-2 py-1 text-xs disabled:opacity-50"
                    >
                      {busy === c.id ? "Готовлю…" : "Превью"}
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </section>
  );
}
