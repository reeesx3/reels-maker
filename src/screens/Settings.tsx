/**
 * Экран настроек (этап 10): ключи AI, распознавание речи (режим, модель), папка роликов,
 * опции новых видео, язык интерфейса, обновления (этап 11), о программе. Открывается ⚙ или Ctrl+, с любого
 * экрана; Esc или «Назад» — на прежний экран. Изменения сохраняются сразу.
 */
import { useEffect, useState, type ReactNode } from "react";

import { AboutDialog } from "../components/AboutDialog";
import { ApiKeysPanel } from "../components/ApiKeys";
import { HeaderTools } from "../components/HeaderTools";
import { ModelActions } from "../components/Models";
import { OptionsBar } from "../components/OptionsBar";
import { useModels } from "../hooks/useModels";
import { errorText, formatBytes, formatDateTime } from "../lib/format";
import {
  getBusy,
  getHwInfo,
  openOutputDir,
  pickFolder,
  type HwInfo,
  type ModelInfo,
  type SettingsPatch,
  type TranscriptionMode,
} from "../lib/ipc";
import { LANG_NAMES, t, type Lang } from "../lib/strings";
import { useAppStore, type SettingsSection } from "../store/app";
import { useSettings } from "../store/settings";
import { checkForUpdates, useUpdate } from "../store/update";
import { toast } from "../store/toasts";
import { Alert, Badge, Button, Confirm, Segmented } from "../ui";
import { cx } from "../ui/cx";

const SECTIONS: readonly SettingsSection[] = [
  "keys",
  "speech",
  "folder",
  "defaults",
  "language",
  "updates",
  "about",
];

const sectionEl = (s: SettingsSection) => document.getElementById(`settings-section-${s}`);

/** Патч настроек; отказ Rust — тост с его текстом. */
async function save(p: SettingsPatch): Promise<boolean> {
  try {
    await useSettings.getState().patch(p);
    return true;
  } catch (err) {
    toast({ text: errorText(err), tone: "err" });
    return false;
  }
}

export function Settings() {
  const view = useSettings((s) => s.view);
  const load = useSettings((s) => s.load);
  const goBack = useAppStore((s) => s.goBack);
  const section = useAppStore((s) => s.settingsSection);
  const [running, setRunning] = useState(false);
  const loaded = view !== null;

  // Esc — назад, но не когда открыто окно (подтверждение, «О программе», справка): его Esc
  // закрывает само окно. Без `useHotkeys`: тот отменяет событие и окну Esc бы не дошёл.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented || document.querySelector("dialog[open]")) {
        return;
      }
      goBack();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [goBack]);

  useEffect(() => {
    getBusy()
      .then((b) => setRunning(b?.kind === "pipeline"))
      .catch(() => setRunning(false));
  }, []);

  useEffect(() => {
    if (section && loaded) sectionEl(section)?.scrollIntoView({ block: "start" });
  }, [section, loaded]);

  const jump = (s: SettingsSection) =>
    sectionEl(s)?.scrollIntoView({ block: "start", behavior: "smooth" });

  return (
    <div className="bg-surface-0 text-fg flex h-full flex-col">
      <header className="flex items-center gap-4 px-8 pt-6">
        <Button size="sm" onClick={goBack} aria-keyshortcuts="Escape">
          {t.settings.back}
        </Button>
        <h1 className="text-lg font-semibold tracking-tight">{t.settings.title}</h1>
        <div className="ml-auto">
          <HeaderTools settings={false} />
        </div>
      </header>
      <div className="flex min-h-0 flex-1 gap-8 px-8 py-6">
        <nav aria-label={t.settings.title} className="hidden w-48 shrink-0 md:block">
          <ul className="flex flex-col gap-1">
            {SECTIONS.map((s) => (
              <li key={s}>
                <button
                  type="button"
                  onClick={() => jump(s)}
                  className="text-muted hover:text-fg hover:bg-surface-3 w-full cursor-pointer rounded-lg px-3 py-1.5 text-left text-sm"
                >
                  {t.settings.sections[s]}
                </button>
              </li>
            ))}
          </ul>
        </nav>
        <main className="min-h-0 flex-1 overflow-y-auto pr-2">
          <div className="flex max-w-3xl flex-col gap-8 pb-24">
            {running && <Alert tone="info">{t.settings.nextJobsNote}</Alert>}
            {!view ? (
              <p className="text-muted">{t.app.loading}</p>
            ) : (
              <>
                <Section id="keys">
                  <ApiKeysPanel onChanged={() => void load()} />
                </Section>
                <Section id="speech">
                  <SpeechSection onAddKey={() => jump("keys")} />
                </Section>
                <Section id="folder">
                  <FolderSection />
                </Section>
                <Section id="defaults">
                  <p className="text-dim mb-3 text-xs">{t.settings.defaultsHint}</p>
                  <OptionsBar align="start" />
                </Section>
                <Section id="language">
                  <div className="w-fit">
                    <Segmented<Lang>
                      value={view.settings.uiLanguage}
                      options={(["ru", "en"] as const).map((l) => ({
                        value: l,
                        label: LANG_NAMES[l],
                      }))}
                      onChange={(uiLanguage) => void save({ uiLanguage })}
                      label={t.settings.sections.language}
                    />
                  </div>
                </Section>
                <Section id="updates">
                  <UpdatesSection />
                </Section>
                <Section id="about">
                  <AboutSection />
                </Section>
              </>
            )}
          </div>
        </main>
      </div>
    </div>
  );
}

function Section({ id, children }: { id: SettingsSection; children: ReactNode }) {
  return (
    <section
      id={`settings-section-${id}`}
      aria-labelledby={`settings-${id}`}
      className="scroll-mt-2"
    >
      <h2 id={`settings-${id}`} className="mb-3 text-base font-semibold">
        {t.settings.sections[id]}
      </h2>
      {children}
    </section>
  );
}

function SpeechSection({ onAddKey }: { onAddKey: () => void }) {
  const view = useSettings((s) => s.view)!;
  const { models, error, reload } = useModels();
  const [hw, setHw] = useState<HwInfo | null>(null);
  const [askTurbo, setAskTurbo] = useState(false);
  const { mode, model, turboConsentAt } = view.settings.transcription;
  const hasKey = view.resolved.groqKey;

  useEffect(() => {
    getHwInfo()
      .then(setHw)
      .catch(() => setHw(null));
  }, []);

  const setMode = (m: TranscriptionMode) => {
    if (m === mode) return;
    if (m === "turbo") {
      if (!hasKey) return;
      if (!turboConsentAt) {
        setAskTurbo(true);
        return;
      }
    }
    void save({ transcription: { mode: m } });
  };

  const setModel = async (id: string) => {
    if (await save({ transcription: { model: id } })) reload();
  };

  const recommended = models?.find((m) => m.recommended);
  const overridden = view.overrides.model;

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-2">
        <span className="text-dim text-[11px] tracking-wide uppercase">{t.settings.mode}</span>
        <div className="w-fit">
          <Segmented<TranscriptionMode>
            value={mode}
            options={[
              { value: "local", label: t.settings.modeLocal },
              {
                value: "turbo",
                label: `⚡ ${t.settings.modeTurbo}`,
                title: hasKey ? undefined : t.settings.turboNeedsKey,
              },
            ]}
            onChange={setMode}
            label={t.settings.mode}
          />
        </div>
        <p className="text-dim text-xs">
          {mode === "turbo" ? t.settings.modeTurboHint : t.settings.modeLocalHint}
        </p>
        {!hasKey && (
          <p className="text-muted flex flex-wrap items-center gap-2 text-xs">
            {t.settings.turboNeedsKey}
            <Button kind="ghost" size="sm" onClick={onAddKey}>
              {t.settings.addGroqKey}
            </Button>
          </p>
        )}
      </div>

      <div className="flex flex-col gap-2">
        <span className="text-dim text-[11px] tracking-wide uppercase">{t.settings.model}</span>
        {mode === "turbo" && <p className="text-dim text-xs">{t.settings.modelForFallback}</p>}
        {overridden && (
          <p className="text-xs text-amber-300">{t.settings.modelOverridden(overridden)}</p>
        )}
        {error && <p className="text-xs text-red-300">{error}</p>}
        <div role="radiogroup" aria-label={t.settings.model} className="flex flex-col gap-2">
          <ModelChoice
            checked={model === "auto"}
            onSelect={() => void setModel("auto")}
            title={t.settings.modelAutoShort(recommended?.id ?? "…")}
            hint={hw ? t.onboarding.modelWhy(hw.modelReason) : undefined}
          />
          {models?.map((m) => (
            <ModelChoice
              key={m.id}
              checked={model === m.id}
              onSelect={() => void setModel(m.id)}
              title={m.id}
              model={m}
              onChanged={reload}
            />
          ))}
        </div>
      </div>

      {askTurbo && (
        <Confirm
          title={t.settings.turboConfirmTitle}
          text={t.settings.turboConfirmText}
          confirm={t.settings.turboConfirmYes}
          onAnswer={(ok) => {
            setAskTurbo(false);
            if (ok) void save({ turboConsent: true, transcription: { mode: "turbo" } });
          }}
        />
      )}
    </div>
  );
}

function ModelChoice({
  checked,
  onSelect,
  title,
  hint,
  model,
  onChanged,
}: {
  checked: boolean;
  onSelect: () => void;
  title: string;
  hint?: string;
  model?: ModelInfo;
  onChanged?: () => void;
}) {
  return (
    <div
      className={cx(
        "flex flex-wrap items-center gap-x-3 gap-y-2 rounded-xl border px-3 py-2",
        checked ? "border-accent-500 bg-surface-1" : "border-line",
      )}
    >
      <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 text-sm">
        <input
          type="radio"
          name="whisper-model"
          checked={checked}
          onChange={onSelect}
          className="accent-accent-500"
        />
        <span className="font-medium">{title}</span>
        {model && <span className="text-dim text-xs">{formatBytes(model.sizeBytes)}</span>}
        {model && (
          <span className="flex flex-wrap gap-1">
            <Badge tone={model.installed ? "ok" : "neutral"}>
              {model.installed ? t.settings.modelInstalled : t.settings.modelMissing}
            </Badge>
            {model.recommended && <Badge tone="accent">{t.settings.modelRecommended}</Badge>}
            {model.effective && <Badge tone="info">{t.settings.modelNext}</Badge>}
            {model.inUse && <Badge tone="warn">{t.settings.modelInUse}</Badge>}
          </span>
        )}
      </label>
      {model && onChanged && <ModelActions model={model} onChanged={onChanged} />}
      {hint && <p className="text-dim w-full pl-6 text-xs">{hint}</p>}
    </div>
  );
}

function FolderSection() {
  const view = useSettings((s) => s.view)!;
  const [error, setError] = useState<string | null>(null);
  const { outputDir, outputDirIsDefault } = view.resolved;
  const { overrides } = view;

  const change = async () => {
    setError(null);
    const dir = await pickFolder(outputDir || undefined).catch((err: unknown) => {
      setError(errorText(err));
      return null;
    });
    if (!dir) return;
    try {
      await useSettings.getState().patch({ outputDir: dir });
    } catch (err) {
      setError(errorText(err));
    }
  };

  return (
    <div className="flex flex-col gap-2">
      <div className="bg-surface-1 flex flex-wrap items-center gap-2 rounded-xl px-3 py-2">
        <span aria-hidden>📁</span>
        <span className="min-w-0 flex-1 truncate font-mono text-xs select-text" title={outputDir}>
          {outputDir || "—"}
        </span>
        {outputDirIsDefault && <Badge>{t.settings.folderDefault}</Badge>}
        <Button size="sm" onClick={() => void change()}>
          {t.settings.folderChange}
        </Button>
        <Button
          size="sm"
          onClick={() => void openOutputDir().catch((err: unknown) => setError(errorText(err)))}
        >
          {t.settings.folderOpen}
        </Button>
        {!outputDirIsDefault && (
          <Button kind="ghost" size="sm" onClick={() => void save({ outputDirDefault: true })}>
            {t.settings.folderReset}
          </Button>
        )}
      </div>
      {error && (
        <p role="alert" className="text-xs text-red-300">
          {error}
        </p>
      )}
      <p className="text-dim text-xs">{t.settings.folderHint}</p>
      {overrides.outputDir && (
        <p className="text-xs text-amber-300">{t.settings.folderOverridden(overrides.outputDir)}</p>
      )}
      {overrides.dataDir && (
        <p className="text-xs text-amber-300">{t.settings.dataDir(overrides.dataDir)}</p>
      )}
      {overrides.keyringService && (
        <p className="text-xs text-amber-300">{t.settings.keyring(overrides.keyringService)}</p>
      )}
    </div>
  );
}

/** Обновления: версия, «Проверять при запуске», «Проверить обновления» с итогом. */
function UpdatesSection() {
  const view = useSettings((s) => s.view)!;
  const u = useUpdate();
  const last = view.settings.updates.lastCheckAt;
  const result = u.checkResult;
  const check = async () => {
    await checkForUpdates();
    // lastCheckAt записал Rust — перечитать настройки.
    await useSettings.getState().load();
  };
  return (
    <div className="flex flex-col gap-3 text-sm">
      <div className="flex items-center gap-3">
        <span className="text-muted w-44">{t.settings.updatesVersion}</span>
        <span className="font-semibold tabular-nums">{u.currentVersion || "—"}</span>
      </div>
      <label className="flex w-fit cursor-pointer items-center gap-2">
        <input
          type="checkbox"
          className="accent-accent-500 size-4"
          checked={view.settings.updates.autoCheck}
          onChange={(e) => void save({ updates: { autoCheck: e.currentTarget.checked } })}
        />
        {t.settings.updatesAutoCheck}
      </label>
      {u.enabled ? (
        <div className="flex flex-wrap items-center gap-3">
          <Button size="sm" disabled={u.checking} onClick={() => void check()}>
            {u.checking ? t.settings.updatesChecking : t.settings.updatesCheck}
          </Button>
          <span className="text-dim text-xs">
            {last ? t.settings.updatesLastCheck(formatDateTime(last)) : t.settings.updatesNever}
          </span>
        </div>
      ) : (
        <p className="text-dim text-xs">{t.settings.updatesDisabledDev}</p>
      )}
      {result?.kind === "upToDate" && <Alert tone="info">{t.settings.updatesUpToDate}</Alert>}
      {result?.kind === "found" && (
        <Alert tone="info">{t.settings.updatesFound(result.version)}</Alert>
      )}
      {result?.kind === "error" && <Alert tone="err">{result.message}</Alert>}
    </div>
  );
}

function AboutSection() {
  const [open, setOpen] = useState(false);
  const openOnboarding = useAppStore((s) => s.openOnboarding);
  return (
    <div className="flex flex-wrap items-center gap-2">
      <Button size="sm" onClick={() => setOpen(true)}>
        {t.settings.aboutOpen}
      </Button>
      <Button size="sm" kind="ghost" onClick={openOnboarding}>
        {t.settings.rerunWizard}
      </Button>
      {open && <AboutDialog onClose={() => setOpen(false)} />}
    </div>
  );
}
