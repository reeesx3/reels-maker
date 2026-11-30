//! Команды обновления программы (этап 11). Логика — в [`crate::update`].

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use super::CmdResult;
use crate::i18n::ui_lang;
use crate::jobs::JobManager;
use crate::models::ModelManager;
use crate::settings::SettingsStore;
use crate::update::{
    AVAILABLE_EVENT, Block, UpdateInfo, UpdateService, UpdateStateView, install_block,
};

/// Можно ли сейчас ставить обновление (идёт обработка, перерендер, загрузка модели).
fn block_now<R: Runtime>(app: &AppHandle<R>) -> Option<Block> {
    let jobs = app.state::<JobManager>();
    let models = app.state::<Arc<ModelManager>>();
    install_block(jobs.busy().as_ref(), models.any_downloading().as_deref())
}

/// `updates.lastCheckAt` — время последней проверки (удачной или нет).
fn record_check<R: Runtime>(app: &AppHandle<R>) {
    let store = app.state::<Arc<SettingsStore>>();
    let now = crate::settings::app::now_ms();
    if let Err(e) = store.update(ui_lang(), |s| {
        let mut next = s.clone();
        next.updates.last_check_at = Some(now);
        Ok(next)
    }) {
        eprintln!("[update] couldn't save lastCheckAt: {e}");
    }
}

/// Проверить обновление: `null` — установлена последняя версия; ошибка — понятный текст
/// (нет сети, GitHub недоступен, подпись не сошлась).
#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    updates: State<'_, Arc<UpdateService>>,
) -> CmdResult<Option<UpdateInfo>> {
    let result = updates.check(&app, ui_lang()).await;
    record_check(&app);
    result
}

/// Скачать и поставить найденное обновление. Отказ, если идёт обработка, перерендер или
/// загрузка модели (проверка здесь, не только в интерфейсе). При успехе программа
/// закрывается и после установки запускается снова (на Windows команда не возвращается).
#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    updates: State<'_, Arc<UpdateService>>,
) -> CmdResult<()> {
    let svc = updates.inner().clone();
    let probe = app.clone();
    svc.install(&app, ui_lang(), move || block_now(&probe))
        .await
}

/// Отменить загрузку обновления (установка уже не отменяется).
#[tauri::command]
pub fn cancel_update(updates: State<'_, Arc<UpdateService>>) {
    updates.cancel();
}

/// Что с обновлением сейчас: найденная версия, загрузка, можно ли ставить.
#[tauri::command]
pub fn get_update_state(app: AppHandle, updates: State<'_, Arc<UpdateService>>) -> UpdateStateView {
    let version = app.package_info().version.to_string();
    updates.state(&version, block_now(&app), ui_lang())
}

/// Тихая проверка при запуске: находка — событие `update://available`, ошибки — в лог.
pub async fn auto_check_update<R: Runtime>(app: &AppHandle<R>) {
    let svc = app.state::<Arc<UpdateService>>().inner().clone();
    match svc.check(app, ui_lang()).await {
        Ok(Some(info)) => {
            let _ = app.emit(AVAILABLE_EVENT, info);
        }
        Ok(None) => eprintln!("[update] up to date"),
        Err(e) => eprintln!("[update] auto check failed: {e}"),
    }
    record_check(app);
}
