/**
 * Мастер первого запуска (этап 10): язык → ключи AI → модель распознавания → готово.
 * Каждый шаг можно пропустить; «Пропустить» и «Начать» отмечают `onboardingDone`. Повторно —
 * из настроек («Пройти настройку заново»).
 */
import { useEffect, useState } from "react";

import { ApiKeysPanel, KeyNotes } from "../components/ApiKeys";
import { DownloadProgress } from "../components/Models";
import { useApiKeys } from "../hooks/useApiKeys";
import { importFromFile, startDownload, useModels } from "../hooks/useModels";
import { errorText, formatBytes } from "../lib/format";
import { getHwInfo, type ApiKeyCheck, type HwInfo, type LlmProvider } from "../lib/ipc";
import { LANG_NAMES, t, type Lang } from "../lib/strings";
import { useAppStore } from "../store/app";
import { isActiveDownload, useDownloads, useSettings } from "../store/settings";
import { toast } from "../store/toasts";
import { Button, Segmented } from "../ui";

const STEPS = 4;

export function Onboarding() {
  const [step, setStep] = useState(0);
  const [checks, setChecks] = useState<Partial<Record<LlmProvider, ApiKeyCheck>>>({});
  const goBack = useAppStore((s) => s.goBack);

  const finish = async () => {
    try {
      await useSettings.getState().patch({ onboardingDone: true });
    } catch (err) {
      toast({ text: errorText(err), tone: "err" });
    }
    goBack();
  };

  return (
    <div className="bg-surface-0 text-fg flex h-full flex-col">
      <header className="flex items-center gap-4 px-8 pt-6">
        <h1 className="text-lg font-semibold tracking-tight">{t.app.name}</h1>
        <span className="text-dim text-sm">{t.onboarding.step(step + 1, STEPS)}</span>
        {step < STEPS - 1 && (
          <Button kind="ghost" size="sm" className="ml-auto" onClick={() => void finish()}>
            {t.onboarding.skip}
          </Button>
        )}
      </header>
      <main className="flex min-h-0 flex-1 flex-col items-center overflow-y-auto px-8 py-8">
        <div className="flex w-full max-w-2xl flex-col gap-5">
          {step === 0 && <LanguageStep />}
          {step === 1 && (
            <KeysStep onChecked={(p, c) => setChecks((prev) => ({ ...prev, [p]: c }))} />
          )}
          {step === 2 && <ModelStep />}
          {step === 3 && <DoneStep checks={checks} />}
          <div className="mt-2 flex items-center gap-2">
            {step > 0 && <Button onClick={() => setStep((s) => s - 1)}>{t.onboarding.back}</Button>}
            {step < STEPS - 1 ? (
              <Button kind="primary" className="ml-auto" onClick={() => setStep((s) => s + 1)}>
                {t.onboarding.next}
              </Button>
            ) : (
              <Button kind="primary" className="ml-auto" autoFocus onClick={() => void finish()}>
                {t.onboarding.start}
              </Button>
            )}
          </div>
        </div>
      </main>
    </div>
  );
}

function LanguageStep() {
  const lang = useSettings((s) => s.view?.settings.uiLanguage ?? "ru");
  return (
    <>
      <h2 className="text-xl font-semibold">{t.onboarding.langTitle}</h2>
      <div className="self-start">
        <Segmented<Lang>
          value={lang}
          options={(["ru", "en"] as const).map((l) => ({ value: l, label: LANG_NAMES[l] }))}
          onChange={(uiLanguage) =>
            void useSettings
              .getState()
              .patch({ uiLanguage })
              .catch((err: unknown) => toast({ text: errorText(err), tone: "err" }))
          }
          label={t.onboarding.langTitle}
        />
      </div>
      <p className="text-muted text-sm">{t.onboarding.about}</p>
    </>
  );
}

function KeysStep({ onChecked }: { onChecked: (p: LlmProvider, c: ApiKeyCheck) => void }) {
  const [groq, setGroq] = useState(false);
  return (
    <>
      <h2 className="text-xl font-semibold">{t.onboarding.keysTitle}</h2>
      <p className="text-muted text-sm">{t.onboarding.keysIntro}</p>
      <ApiKeysPanel providers={["gemini"]} notes={false} onChecked={onChecked} />
      <details
        className="border-line rounded-xl border px-3 py-2"
        open={groq}
        onToggle={(e) => setGroq(e.currentTarget.open)}
      >
        <summary className="cursor-pointer text-sm font-medium">
          {t.onboarding.groqMore}
          <span className="text-dim ml-2 text-xs font-normal">{t.onboarding.groqMoreHint}</span>
        </summary>
        <div className="mt-3">
          <ApiKeysPanel providers={["groq"]} notes={false} onChecked={onChecked} />
        </div>
      </details>
      <KeyNotes />
      <p className="text-dim text-xs">{t.keys.noKeys}</p>
    </>
  );
}

function useHw(): HwInfo | null {
  const [hw, setHw] = useState<HwInfo | null>(null);
  useEffect(() => {
    getHwInfo()
      .then(setHw)
      .catch(() => setHw(null));
  }, []);
  return hw;
}

function ModelStep() {
  const { models, reload } = useModels();
  const hw = useHw();
  const [later, setLater] = useState(false);
  const [importing, setImporting] = useState(false);
  const model = models?.find((m) => m.effective) ?? models?.find((m) => m.recommended);
  const live = useDownloads((s) => (model ? s.byModel[model.id] : undefined));

  if (!model) return <p className="text-muted">{t.app.loading}</p>;

  const downloading = isActiveDownload(live) ? live : null;
  const failed = live?.phase === "error" ? live.error : null;

  const pick = async () => {
    setImporting(true);
    try {
      if (await importFromFile(model.id)) reload();
    } catch (err) {
      toast({ text: errorText(err), tone: "err" });
    } finally {
      setImporting(false);
    }
  };

  return (
    <>
      <h2 className="text-xl font-semibold">{t.onboarding.modelTitle}</h2>
      <p className="text-sm">{t.onboarding.modelFor(model.id, formatBytes(model.sizeBytes))}</p>
      {hw && <p className="text-muted text-sm">{t.onboarding.modelWhy(hw.modelReason)}</p>}
      {model.installed ? (
        <p className="text-sm text-emerald-400">✓ {t.onboarding.modelReady(model.id)}</p>
      ) : downloading ? (
        <>
          <DownloadProgress e={downloading} />
          <p className="text-dim text-xs">{t.onboarding.goOnHint}</p>
        </>
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <Button kind="primary" onClick={() => void startDownload(model.id)}>
              {failed ? t.onboarding.retry : t.onboarding.downloadNow}
            </Button>
            <Button disabled={importing} onClick={() => void pick()}>
              {importing ? t.settings.importing : t.onboarding.pickFile}
            </Button>
            <Button kind="ghost" onClick={() => setLater(true)}>
              {t.onboarding.later}
            </Button>
          </div>
          {failed && <p className="text-xs text-red-300">{t.onboarding.failed(failed)}</p>}
          {live?.phase === "cancelled" && live.done > 0 && (
            <p className="text-dim text-xs">{t.onboarding.cancelled(formatBytes(live.done))}</p>
          )}
          {later && <p className="text-dim text-xs">{t.onboarding.laterHint}</p>}
        </>
      )}
    </>
  );
}

function DoneStep({ checks }: { checks: Partial<Record<LlmProvider, ApiKeyCheck>> }) {
  const { keys } = useApiKeys();
  const { models } = useModels();
  const outputDir = useSettings((s) => s.view?.resolved.outputDir ?? "");
  const model = models?.find((m) => m.effective) ?? models?.find((m) => m.recommended);
  const live = useDownloads((s) => (model ? s.byModel[model.id] : undefined));

  const keyState = (p: LlmProvider) =>
    checks[p]?.ok
      ? t.onboarding.keyOk
      : keys?.find((k) => k.provider === p)?.set
        ? t.onboarding.keySet
        : t.onboarding.keyMissing;
  const modelState = !model
    ? "…"
    : model.installed
      ? `${model.id} — ${t.settings.modelInstalled}`
      : isActiveDownload(live)
        ? t.app.modelDownloading(model.id, live.total > 0 ? (live.done / live.total) * 100 : 0)
        : t.onboarding.modelLater;

  return (
    <>
      <h2 className="text-xl font-semibold">{t.onboarding.doneTitle}</h2>
      <ul className="flex flex-col gap-1 text-sm">
        <li>{t.onboarding.doneGemini(keyState("gemini"))}</li>
        <li>{t.onboarding.doneGroq(keyState("groq"))}</li>
        <li>{t.onboarding.doneModel(modelState)}</li>
      </ul>
      <p className="text-muted text-sm">
        {t.onboarding.dropHint}{" "}
        <span className="text-fg font-mono text-xs break-all">{outputDir}</span>
      </p>
      <p className="text-dim text-xs">{t.onboarding.changeLater}</p>
    </>
  );
}
