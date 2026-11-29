use super::*;
use crate::i18n::has_cyrillic;

fn busy(kind: &'static str) -> Busy {
    Busy {
        job_id: "j1".into(),
        file_name: "talk.mp4".into(),
        kind,
    }
}

#[test]
fn install_block_rules() {
    // Нет задачи и загрузок — можно.
    assert_eq!(install_block(None, None), None);
    // Идёт обработка (в том числе ожидание лимита Gemini/Groq: слот занят той же задачей).
    let b = install_block(Some(&busy("pipeline")), None).unwrap();
    assert_eq!(
        b,
        Block::Pipeline {
            file_name: "talk.mp4".into()
        }
    );
    assert!(b.message(Lang::Ru).contains("«talk.mp4»"));
    assert!(b.message(Lang::En).contains("talk.mp4"));
    assert!(!has_cyrillic(&b.message(Lang::En)));
    // Перерендер роликов.
    assert_eq!(
        install_block(Some(&busy("rerender")), None),
        Some(Block::Rerender {
            file_name: "talk.mp4".into()
        })
    );
    // Загрузка модели; задача важнее загрузки.
    assert_eq!(
        install_block(None, Some("small")),
        Some(Block::ModelDownload {
            model_id: "small".into()
        })
    );
    assert!(matches!(
        install_block(Some(&busy("pipeline")), Some("small")),
        Some(Block::Pipeline { .. })
    ));
}

#[test]
fn block_serializes_with_kind() {
    let v = serde_json::to_value(Block::ModelDownload {
        model_id: "base".into(),
    })
    .unwrap();
    assert_eq!(
        v,
        serde_json::json!({ "kind": "modelDownload", "modelId": "base" })
    );
}

#[test]
fn notes_pick_language_and_strip_html() {
    let raw = format!(
        "• Исправлено <b>важное</b>.\r\n\r\n\r\n\r\n• Второе\n\n{NOTES_EN_MARKER}\n\n• Fixed <script>x</script>it"
    );
    assert_eq!(
        clean_notes(&raw, Lang::Ru),
        "• Исправлено важное.\n\n• Второе"
    );
    assert_eq!(clean_notes(&raw, Lang::En), "• Fixed xit");
    // Без английской части — русская и для EN.
    assert_eq!(clean_notes("• Только RU", Lang::En), "• Только RU");
    // Управляющие символы выброшены, табуляция и переводы строк — нет.
    assert_eq!(clean_notes("a\u{7}b\tc\u{1b}[31m", Lang::Ru), "ab\tc[31m");
    assert_eq!(clean_notes("", Lang::Ru), "");
    assert_eq!(clean_notes("  \n ", Lang::En), "");
}

#[test]
fn long_notes_are_cut() {
    let long = "ж".repeat(MAX_NOTES_CHARS * 2);
    let c = clean_notes(&long, Lang::Ru);
    assert_eq!(c.chars().count(), MAX_NOTES_CHARS);
    assert!(c.ends_with('…'));
    let exact = "x".repeat(MAX_NOTES_CHARS);
    assert_eq!(clean_notes(&exact, Lang::Ru), exact);
}

#[test]
fn errors_are_classified() {
    use tauri_plugin_updater::Error as E;
    assert_eq!(classify(&E::ReleaseNotFound), FailKind::Server);
    assert_eq!(
        classify(&E::Network(
            "Download request failed with status: 404".into()
        )),
        FailKind::Server
    );
    assert_eq!(
        classify(&E::SignatureUtf8("bad".into())),
        FailKind::Signature
    );
    assert_eq!(classify(&E::MissingSignedVersion), FailKind::Signature);
    assert_eq!(classify(&E::EmptyEndpoints), FailKind::Other);
    for l in [Lang::Ru, Lang::En] {
        for k in [
            FailKind::Offline,
            FailKind::Server,
            FailKind::Signature,
            FailKind::Other,
        ] {
            let msg = check_error_message(k, "HTTP 503", l);
            assert!(!msg.is_empty());
            assert_eq!(has_cyrillic(&msg), l == Lang::Ru, "{msg}");
        }
    }
    assert!(check_error_message(FailKind::Server, "HTTP 503", Lang::Ru).contains("HTTP 503"));
}

#[test]
fn service_guard_and_state() {
    let svc = UpdateService::new(Some("http://127.0.0.1:1/latest.json".into()));
    assert!(svc.enabled());
    assert!(svc.guard(Lang::Ru).is_ok());
    let st = svc.state("0.11.0", None, Lang::Ru);
    assert_eq!(st.phase, "idle");
    assert_eq!(st.available, None);
    assert_eq!(st.blocked, None);
    let st = svc.state(
        "0.11.0",
        Some(Block::ModelDownload {
            model_id: "small".into(),
        }),
        Lang::En,
    );
    assert!(st.blocked_message.unwrap().contains("small"));
    // Во время загрузки обновления — отказ новым обработкам.
    svc.lock().phase = Phase::Download;
    assert!(svc.guard(Lang::En).unwrap_err().contains("updating"));
    // debug без переменной — выключено.
    if cfg!(debug_assertions) {
        assert!(!UpdateService::new(None).enabled());
    }
}
