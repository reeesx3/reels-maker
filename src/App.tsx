import { useEffect, useState } from "react";

import { KeyboardHelp, Toasts } from "./components/common";
import { UpdateBanner } from "./components/UpdateBanner";
import { startFacetrackListener } from "./facetrack/runner";
import { useHotkeys } from "./hooks/useHotkeys";
import { t, useUiLang } from "./lib/strings";
import { Clips } from "./screens/Clips";
import { Import } from "./screens/Import";
import { Onboarding } from "./screens/Onboarding";
import { Progress } from "./screens/Progress";
import { Settings } from "./screens/Settings";
import { useAppStore } from "./store/app";
import { migrateLegacyOptions, syncOptionsFromSettings } from "./store/options";
import { startModelProgressListener, useSettings } from "./store/settings";
import { startUpdateListener } from "./store/update";
import { Alert, Button } from "./ui";

/**
 * Переключение экранов через Zustand, без роутера. При запуске — настройки (`settings.json`):
 * язык интерфейса, опции Import, мастер первого запуска, если он ещё не пройден. Детекция
 * лиц и загрузки моделей слушаются на уровне приложения: пользователь может быть на любом
 * экране. `?` / F1 — горячие клавиши, Ctrl+, — настройки. Смена языка перемонтирует экраны.
 * Баннер обновления (этап 11) — над любым экраном, кроме мастера первого запуска.
 */
export function App() {
  const screen = useAppStore((s) => s.screen);
  const setHelp = useAppStore((s) => s.setHelp);
  const openSettings = useAppStore((s) => s.openSettings);
  const lang = useUiLang((s) => s.lang);
  const loadError = useSettings((s) => s.loadError);
  const [ready, setReady] = useState(false);

  useEffect(() => startFacetrackListener(), []);
  useEffect(() => startModelProgressListener(), []);
  useEffect(() => startUpdateListener(), []);
  useEffect(() => {
    let stop: (() => void) | undefined;
    let disposed = false;
    void (async () => {
      const view = await useSettings.getState().load();
      if (disposed) return;
      if (view) {
        await migrateLegacyOptions();
        if (!view.settings.onboardingDone) useAppStore.getState().openOnboarding();
      }
      stop = syncOptionsFromSettings();
      setReady(true);
    })();
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  useHotkeys(0, [
    { key: "?", shift: true, handler: () => setHelp(true) },
    { key: "F1", handler: () => setHelp(true) },
    { key: ",", ctrl: true, handler: () => openSettings() },
    { key: "Comma", ctrl: true, handler: () => openSettings() },
  ]);

  if (!ready) return null;
  if (loadError) {
    return (
      <div className="bg-surface-0 text-fg flex h-full items-center justify-center p-8">
        <Alert
          tone="err"
          action={
            <Button size="sm" onClick={() => location.reload()}>
              {t.app.retry}
            </Button>
          }
        >
          {loadError}
        </Alert>
      </div>
    );
  }

  return (
    <>
      <div className="flex h-full flex-col">
        {screen !== "onboarding" && <UpdateBanner />}
        <div key={lang} className="min-h-0 flex-1">
          {screen === "onboarding" ? (
            <Onboarding />
          ) : screen === "settings" ? (
            <Settings />
          ) : screen === "progress" ? (
            <Progress />
          ) : screen === "clips" ? (
            <Clips />
          ) : (
            <Import />
          )}
        </div>
      </div>
      <Toasts />
      <KeyboardHelp />
    </>
  );
}
