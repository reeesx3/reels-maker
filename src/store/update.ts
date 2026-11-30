/**
 * Обновление программы (этап 11): найденная версия, загрузка, ошибка, «Позже».
 *
 * Источник правды — Rust (`get_update_state`, события `update://available` и
 * `update://progress`); здесь — то, что нужно баннеру и разделу «Обновления». «Позже» живёт
 * только в памяти: до следующего запуска программы.
 */
import { create } from "zustand";

import {
  cancelUpdate,
  checkUpdate,
  getUpdateState,
  installUpdate,
  onUpdateAvailable,
  onUpdateProgress,
  type UpdateInfo,
  type UpdateStateView,
} from "../lib/ipc";

interface UpdateState {
  /** Проверка возможна (release или debug с REELS_UPDATER_ENDPOINT). */
  enabled: boolean;
  currentVersion: string;
  available: UpdateInfo | null;
  dismissed: boolean;
  phase: "idle" | "download" | "install";
  done: number;
  total: number | null;
  /** Почему нельзя ставить сейчас (текст на языке интерфейса); `null` — можно. */
  blockedMessage: string | null;
  /** Ошибка загрузки или установки (баннер). */
  error: string | null;
  checking: boolean;
  /** Итог ручной проверки в настройках: `upToDate`, найденная версия или текст ошибки. */
  checkResult:
    | { kind: "upToDate" }
    | { kind: "found"; version: string }
    | { kind: "error"; message: string }
    | null;
}

const initial: UpdateState = {
  enabled: false,
  currentVersion: "",
  available: null,
  dismissed: false,
  phase: "idle",
  done: 0,
  total: null,
  blockedMessage: null,
  error: null,
  checking: false,
  checkResult: null,
};

export const useUpdate = create<UpdateState>()(() => initial);

const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function applyView(v: UpdateStateView): void {
  useUpdate.setState({
    enabled: v.enabled,
    currentVersion: v.currentVersion,
    available: v.available,
    phase: v.phase,
    done: v.done,
    total: v.total,
    blockedMessage: v.blockedMessage,
  });
}

/** Обновить состояние из Rust (в том числе «можно ли ставить сейчас»). */
export async function refreshUpdateState(): Promise<void> {
  try {
    applyView(await getUpdateState());
  } catch (e) {
    console.error("get_update_state failed", e);
  }
}

/** Подписка на события обновления; вызывается один раз в `App`. */
export function startUpdateListener(): () => void {
  const stops: (() => void)[] = [];
  let disposed = false;
  const keep = (p: Promise<() => void>) =>
    p
      .then((fn) => (disposed ? fn() : stops.push(fn)))
      .catch((err: unknown) => console.error("update listener failed", err));
  keep(
    onUpdateAvailable((info) => {
      useUpdate.setState({ available: info, error: null });
      void refreshUpdateState();
    }),
  );
  keep(
    onUpdateProgress((e) => {
      if (e.phase === "download" || e.phase === "install") {
        useUpdate.setState({ phase: e.phase, done: e.done, total: e.total, error: null });
      } else {
        useUpdate.setState({
          phase: "idle",
          done: 0,
          total: null,
          error: e.phase === "error" ? (e.error ?? null) : null,
        });
      }
    }),
  );
  void refreshUpdateState();
  return () => {
    disposed = true;
    stops.forEach((fn) => fn());
  };
}

/** Ручная проверка (настройки). */
export async function checkForUpdates(): Promise<void> {
  useUpdate.setState({ checking: true, checkResult: null });
  try {
    const info = await checkUpdate();
    useUpdate.setState({
      available: info,
      dismissed: false,
      error: null,
      checkResult: info ? { kind: "found", version: info.version } : { kind: "upToDate" },
    });
  } catch (e) {
    useUpdate.setState({ checkResult: { kind: "error", message: message(e) } });
  } finally {
    useUpdate.setState({ checking: false });
    void refreshUpdateState();
  }
}

/** «Обновить»: загрузка с прогрессом и установка (при успехе программа перезапускается). */
export async function startInstall(): Promise<void> {
  useUpdate.setState({ error: null });
  try {
    await installUpdate();
  } catch (e) {
    useUpdate.setState({ phase: "idle", error: message(e) });
  } finally {
    void refreshUpdateState();
  }
}

export const cancelInstall = (): Promise<void> => cancelUpdate();

export const dismissUpdate = (): void => useUpdate.setState({ dismissed: true, error: null });
