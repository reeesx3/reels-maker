/**
 * Ключи AI (Gemini, Groq): маска, ввод, проверка, удаление, ссылка на бесплатный ключ.
 * Диалог открывается из шапки Import и с экрана результатов («Повторить с AI»); dev-панель
 * показывает тот же блок встроенным (`ApiKeysPanel`). Онбординг и настройки — этап 10.
 */
import { useEffect, useRef, useState } from "react";

import { errorText } from "../lib/format";
import {
  getApiKeys,
  openUrl,
  setApiKey,
  testApiKey,
  type ApiKeyCheck,
  type ApiKeyStatus,
  type LlmProvider,
} from "../lib/ipc";

const PROVIDERS: { id: LlmProvider; name: string; url: string; hint: string }[] = [
  {
    id: "gemini",
    name: "Gemini",
    url: "https://aistudio.google.com/apikey",
    hint: "Основной. Ключ — в Google AI Studio",
  },
  {
    id: "groq",
    name: "Groq",
    url: "https://console.groq.com/keys",
    hint: "Запасной, если Gemini недоступен. Ключ — в консоли Groq",
  },
];

/** Подсказка к результату проверки ключа. */
const CHECK_HINTS: Record<ApiKeyCheck["code"], string> = {
  ok: "",
  invalid_key: "Скопируйте ключ заново со страницы получения ключа.",
  region: "Сервис недоступен в вашей стране — моменты будет выбирать программа без AI.",
  quota: "Лимит бесплатного тарифа на сегодня исчерпан — попробуйте позже.",
  network: "Проверьте подключение к интернету.",
  other: "",
};

interface ApiKeysDialogProps {
  /** `changed` — ключи сохраняли или удаляли. */
  onClose: (changed: boolean) => void;
  /** Текст над полями (например, почему открыт диалог). */
  intro?: string;
}

export function ApiKeysDialog({ onClose, intro }: ApiKeysDialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const changed = useRef(false);

  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
  }, []);

  return (
    <dialog
      ref={ref}
      onClose={() => onClose(changed.current)}
      onClick={(e) => {
        if (e.target === e.currentTarget) e.currentTarget.close();
      }}
      className="m-auto max-h-[85vh] w-[min(40rem,92vw)] overflow-hidden rounded-2xl border border-zinc-700 bg-zinc-900 p-0 text-zinc-100 backdrop:bg-black/60"
    >
      <div className="flex max-h-[85vh] flex-col">
        <header className="flex items-center gap-3 border-b border-zinc-800 px-6 py-4">
          <h2 className="text-lg font-semibold">Ключи AI</h2>
          <button
            type="button"
            onClick={() => ref.current?.close()}
            className="btn-secondary ml-auto py-1.5"
          >
            Готово
          </button>
        </header>
        <div className="overflow-y-auto px-6 py-5">
          {intro && <p className="mb-4 text-sm text-amber-200">{intro}</p>}
          <ApiKeysPanel onChanged={() => (changed.current = true)} />
        </div>
      </div>
    </dialog>
  );
}

/** Поля ключей без рамки диалога (диалог и dev-панель). */
export function ApiKeysPanel({ onChanged }: { onChanged?: () => void }) {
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
    <div className="flex flex-col gap-3 text-sm">
      <p className="text-zinc-300">
        Ключ нужен, чтобы лучшие моменты выбирал AI. Ключи бесплатные. Без ключа моменты выбирает
        сама программа — по речи, хуже.
      </p>
      {error && <p className="text-red-300">{error}</p>}
      {PROVIDERS.map((p) => (
        <KeyRow
          key={p.id}
          provider={p}
          status={keys?.find((k) => k.provider === p.id) ?? null}
          onChanged={() => {
            setVersion((v) => v + 1);
            onChanged?.();
          }}
        />
      ))}
      <ul className="flex list-disc flex-col gap-1 pl-5 text-xs text-zinc-400">
        <li>В облако уходит только текст расшифровки речи, аудио и видео — нет.</li>
        <li>
          На бесплатном тарифе Gemini Google может использовать присланный текст для улучшения своих
          продуктов.
        </li>
        <li>
          Gemini недоступен в России и Беларуси, Groq — в России, Китае и ряде других стран. Тогда
          моменты выбирает программа без AI.
        </li>
        <li>Ключи хранятся в Диспетчере учётных данных Windows.</li>
      </ul>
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

  // «Сохранить» сразу проверяет ключ: пользователь видит, работает ли он.
  const save = () =>
    act("save", async () => {
      await setApiKey(provider.id, input.trim());
      setInput("");
      setCheck(null);
      onChanged();
      setCheck(await testApiKey(provider.id));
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
        <span className="w-16 font-medium text-zinc-100">{provider.name}</span>
        <span className="font-mono text-xs text-zinc-400">
          {status?.set ? status.masked : "не задан"}
          {status?.fromEnv && (
            <span className="ml-2 rounded bg-amber-500/20 px-1.5 py-0.5 text-amber-200">
              из окружения
            </span>
          )}
        </span>
        <button
          type="button"
          onClick={() =>
            void openUrl(provider.url).catch((err: unknown) => setError(errorText(err)))
          }
          className="ml-auto cursor-pointer text-xs text-violet-300 hover:text-violet-200"
        >
          Получить бесплатный ключ ↗
        </button>
      </div>
      <p className="mt-1 text-xs text-zinc-500">{provider.hint}</p>
      <div className="mt-2 flex flex-wrap items-center gap-2">
        <input
          type="password"
          value={input}
          onChange={(e) => setInput(e.target.value)}
          placeholder={status?.set ? "новый ключ" : "вставьте ключ"}
          autoComplete="off"
          spellCheck={false}
          className="min-w-0 flex-1 rounded-lg border border-zinc-700 bg-zinc-950 px-2 py-1.5 font-mono text-xs select-text"
        />
        <button
          type="button"
          disabled={busy !== null || !input.trim()}
          onClick={() => void save()}
          className="btn-primary px-3 py-1.5 text-xs disabled:opacity-50"
        >
          {busy === "save" ? "Сохраняю…" : "Сохранить"}
        </button>
        <button
          type="button"
          disabled={busy !== null || !status?.set}
          onClick={() => void test()}
          className="btn-secondary px-3 py-1.5 text-xs disabled:opacity-50"
        >
          {busy === "test" ? "Проверяю…" : "Проверить"}
        </button>
        <button
          type="button"
          disabled={busy !== null || !status?.set || status.fromEnv}
          onClick={() => void remove()}
          className="btn-secondary px-3 py-1.5 text-xs disabled:opacity-50"
        >
          Удалить
        </button>
      </div>
      {check && (
        <p className={`mt-2 text-xs ${check.ok ? "text-emerald-400" : "text-red-300"}`}>
          {check.ok ? "Ключ работает" : check.message}
          {!check.ok && CHECK_HINTS[check.code] && ` ${CHECK_HINTS[check.code]}`}
        </p>
      )}
      {error && <p className="mt-2 text-xs text-red-300">{error}</p>}
    </div>
  );
}
