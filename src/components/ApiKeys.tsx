/**
 * Ключи AI (Gemini, Groq): маска, ввод, проверка, удаление, ссылка на бесплатный ключ.
 * Один блок для настроек, мастера первого запуска и dev-панели.
 */
import { useRef, useState } from "react";

import { checkText, useApiKeys } from "../hooks/useApiKeys";
import { errorText } from "../lib/format";
import {
  openUrl,
  setApiKey,
  testApiKey,
  type ApiKeyCheck,
  type ApiKeyStatus,
  type LlmProvider,
} from "../lib/ipc";
import { t } from "../lib/strings";
import { Badge, Button, Dialog } from "../ui";

const KEY_URLS: Record<LlmProvider, string> = {
  gemini: "https://aistudio.google.com/apikey",
  groq: "https://console.groq.com/keys",
};

const NAMES: Record<LlmProvider, string> = { gemini: "Gemini", groq: "Groq" };

const hint = (p: LlmProvider) => (p === "gemini" ? t.keys.geminiHint : t.keys.groqHint);

interface PanelProps {
  /** Ключ сохранили или удалили. */
  onChanged?: (provider: LlmProvider) => void;
  /** Результат проверки (мастер показывает его в итоге). */
  onChecked?: (provider: LlmProvider, check: ApiKeyCheck) => void;
  /** Показать примечания про облако, регионы и хранение. */
  notes?: boolean;
  /** Какие ключи показать (по умолчанию оба). */
  providers?: readonly LlmProvider[];
}

/** Поля ключей без рамки (настройки, мастер, dev-панель). */
export function ApiKeysPanel({
  onChanged,
  onChecked,
  notes = true,
  providers = ["gemini", "groq"],
}: PanelProps) {
  const { keys, error, reload } = useApiKeys();
  return (
    <div className="flex flex-col gap-3 text-sm">
      {error && <p className="text-red-300">{error}</p>}
      {providers.map((p) => (
        <KeyRow
          key={p}
          provider={p}
          status={keys?.find((k) => k.provider === p) ?? null}
          onChanged={() => {
            reload();
            onChanged?.(p);
          }}
          onChecked={(c) => onChecked?.(p, c)}
        />
      ))}
      {notes && <KeyNotes />}
    </div>
  );
}

/** Что уходит в облако, регионы, где хранятся ключи. */
export function KeyNotes() {
  return (
    <ul className="text-dim flex list-disc flex-col gap-1 pl-5 text-xs">
      <li>{t.keys.cloud}</li>
      <li>{t.keys.training}</li>
      <li>{t.keys.regions}</li>
      <li>{t.keys.storage}</li>
    </ul>
  );
}

function KeyRow({
  provider,
  status,
  onChanged,
  onChecked,
}: {
  provider: LlmProvider;
  status: ApiKeyStatus | null;
  onChanged: () => void;
  onChecked: (c: ApiKeyCheck) => void;
}) {
  const [input, setInput] = useState("");
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState<"save" | "test" | "delete" | null>(null);
  const [check, setCheck] = useState<ApiKeyCheck | null>(null);
  const [error, setError] = useState<string | null>(null);

  const isSet = !!status?.set;
  const fromEnv = !!status?.fromEnv;
  const showInput = !fromEnv && (!isSet || editing);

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

  const runCheck = async () => {
    setCheck(null);
    const c = await testApiKey(provider);
    setCheck(c);
    onChecked(c);
  };

  // «Сохранить» сразу проверяет ключ: пользователь видит, работает ли он.
  const save = () =>
    act("save", async () => {
      await setApiKey(provider, input.trim());
      setInput("");
      setEditing(false);
      onChanged();
      await runCheck();
    });
  const remove = () =>
    act("delete", async () => {
      await setApiKey(provider, null);
      setCheck(null);
      setEditing(false);
      onChanged();
    });

  return (
    <div className="border-line rounded-xl border p-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-fg w-16 font-medium">{NAMES[provider]}</span>
        {provider === "groq" && <Badge>{t.keys.optional}</Badge>}
        <span className="text-muted font-mono text-xs">
          {isSet ? status?.masked : t.keys.notSet}
        </span>
        <button
          type="button"
          onClick={() =>
            void openUrl(KEY_URLS[provider]).catch((err: unknown) => setError(errorText(err)))
          }
          className="text-accent-300 hover:text-accent-200 ml-auto cursor-pointer text-xs"
        >
          {t.keys.getKey}
        </button>
      </div>
      <p className="text-dim mt-1 text-xs">{hint(provider)}</p>
      {fromEnv && <p className="mt-1 text-xs text-amber-300">{t.keys.fromEnv}</p>}
      <div className="mt-2 flex flex-wrap items-center gap-2">
        {showInput ? (
          <>
            <input
              type="password"
              value={input}
              onChange={(e) => setInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && input.trim() && !busy) void save();
              }}
              placeholder={isSet ? t.keys.placeholderNew : t.keys.placeholderEmpty}
              aria-label={NAMES[provider]}
              autoComplete="off"
              spellCheck={false}
              className="border-line bg-surface-0 min-w-0 flex-1 rounded-lg border px-2 py-1.5 font-mono text-xs select-text"
            />
            <Button
              kind="primary"
              size="sm"
              disabled={busy !== null || !input.trim()}
              onClick={() => void save()}
            >
              {busy === "save" ? t.keys.saving : t.keys.save}
            </Button>
            {editing && (
              <Button
                kind="ghost"
                size="sm"
                disabled={busy !== null}
                onClick={() => {
                  setEditing(false);
                  setInput("");
                }}
              >
                {t.keys.cancel}
              </Button>
            )}
          </>
        ) : (
          <>
            <Button
              size="sm"
              disabled={busy !== null || !isSet}
              onClick={() => void act("test", runCheck)}
            >
              {busy === "test" ? t.keys.checking : t.keys.check}
            </Button>
            {!fromEnv && (
              <>
                <Button size="sm" disabled={busy !== null} onClick={() => setEditing(true)}>
                  {t.keys.change}
                </Button>
                <Button
                  kind="ghost"
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => void remove()}
                >
                  {t.keys.delete}
                </Button>
              </>
            )}
          </>
        )}
      </div>
      {check && (
        <p
          role="status"
          className={`mt-2 text-xs ${check.ok ? "text-emerald-400" : "text-red-300"}`}
        >
          {checkText(check)}
        </p>
      )}
      {error && <p className="mt-2 text-xs text-red-300">{error}</p>}
    </div>
  );
}

/** Окно с ключами (экран роликов: «Повторить с AI» без ключей). */
export function KeysDialog({
  onClose,
  intro,
}: {
  /** `changed` — ключи сохраняли или удаляли. */
  onClose: (changed: boolean) => void;
  intro?: string;
}) {
  const changed = useRef(false);
  return (
    <Dialog
      title={t.keys.title}
      className="w-[min(40rem,92vw)]"
      onClose={() => onClose(changed.current)}
      footer={
        <Button kind="primary" onClick={() => onClose(changed.current)}>
          {t.keys.done}
        </Button>
      }
    >
      {intro && <p className="mb-4 text-amber-200">{intro}</p>}
      <ApiKeysPanel onChanged={() => (changed.current = true)} />
    </Dialog>
  );
}
