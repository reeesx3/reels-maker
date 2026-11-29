//! Обновление программы (этап 11): ошибки проверки и загрузки, запрет установки.

use super::{Lang, tr};

pub fn offline(l: Lang) -> String {
    tr(
        l,
        "Нет подключения к интернету или сервер обновлений не отвечает — проверьте сеть и попробуйте ещё раз",
        "No internet connection or the update server isn't responding — check the network and try again",
    )
}

pub fn server(l: Lang, detail: &str) -> String {
    match l {
        Lang::Ru => format!(
            "GitHub недоступен или не отдал сведения об обновлении ({detail}) — попробуйте позже"
        ),
        Lang::En => format!(
            "GitHub is unavailable or didn't return update information ({detail}) — try again later"
        ),
    }
}

pub fn signature(l: Lang) -> String {
    tr(
        l,
        "Подпись обновления не сошлась — файл мог быть подменён, обновление не установлено",
        "The update signature doesn't match — the file may have been tampered with, the update wasn't installed",
    )
}

pub fn other(l: Lang, detail: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось проверить обновления: {detail}"),
        Lang::En => format!("Couldn't check for updates: {detail}"),
    }
}

pub fn download_failed(l: Lang, detail: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось скачать обновление: {detail}"),
        Lang::En => format!("Couldn't download the update: {detail}"),
    }
}

pub fn install_failed(l: Lang, detail: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось запустить установку обновления: {detail}"),
        Lang::En => format!("Couldn't start the update installer: {detail}"),
    }
}

pub fn blocked_job(l: Lang, file: &str) -> String {
    match l {
        Lang::Ru => {
            format!("Идёт обработка «{file}» — обновление можно поставить после её завершения")
        }
        Lang::En => {
            format!("“{file}” is being processed — the update can be installed when it finishes")
        }
    }
}

pub fn blocked_rerender(l: Lang, file: &str) -> String {
    match l {
        Lang::Ru => {
            format!("Обновляются ролики «{file}» — обновление можно поставить после завершения")
        }
        Lang::En => format!(
            "Clips of “{file}” are being re-rendered — the update can be installed when that finishes"
        ),
    }
}

pub fn blocked_model(l: Lang, model: &str) -> String {
    match l {
        Lang::Ru => format!(
            "Скачивается модель {model} — обновление можно поставить после окончания загрузки"
        ),
        Lang::En => format!(
            "Model {model} is downloading — the update can be installed when the download finishes"
        ),
    }
}

pub fn updating(l: Lang) -> String {
    tr(
        l,
        "Идёт обновление программы — запустить обработку или загрузку можно будет после перезапуска",
        "The app is updating — processing and downloads can be started after the restart",
    )
}

pub fn not_checked(l: Lang) -> String {
    tr(
        l,
        "Новая версия не найдена — сначала проверьте обновления",
        "No new version found — check for updates first",
    )
}

pub fn already_running(l: Lang) -> String {
    tr(
        l,
        "Обновление уже скачивается",
        "The update is already downloading",
    )
}

pub fn cancelled(l: Lang) -> String {
    tr(
        l,
        "Загрузка обновления отменена",
        "Update download cancelled",
    )
}

pub fn disabled_dev(l: Lang) -> String {
    tr(
        l,
        "Проверка обновлений выключена в сборке для разработки (задайте REELS_UPDATER_ENDPOINT)",
        "Update checks are off in the development build (set REELS_UPDATER_ENDPOINT)",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::has_cyrillic;

    #[test]
    fn english_has_no_cyrillic() {
        let en = Lang::En;
        for s in [
            offline(en),
            server(en, "HTTP 503"),
            signature(en),
            other(en, "x"),
            download_failed(en, "x"),
            install_failed(en, "x"),
            blocked_job(en, "talk.mp4"),
            blocked_rerender(en, "talk.mp4"),
            blocked_model(en, "small"),
            updating(en),
            not_checked(en),
            already_running(en),
            cancelled(en),
            disabled_dev(en),
        ] {
            assert!(!has_cyrillic(&s), "{s}");
        }
        assert!(blocked_job(Lang::Ru, "talk.mp4").contains("«talk.mp4»"));
    }
}
