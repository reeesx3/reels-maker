//! Юнит-тесты этапа `transcribe`. Интеграционные (настоящий whisper-cli) — в
//! `integration.rs`.

use super::*;

#[test]
fn args_with_cyrillic_paths_vad_and_gpu() {
    let model = Path::new(r"C:\Users\Иван Петров\AppData\Local\app\models\ggml-small.bin");
    let wav = Path::new(r"C:\Задачи\мой ролик\audio.wav");
    let out = Path::new(r"C:\Задачи\мой ролик\whisper.part");
    let vad = Path::new(r"C:\Program Files\Reels Maker\bin\whisper\ggml-silero-v6.2.0.bin");
    let s = |args: Vec<OsString>| -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    let gpu = s(whisper_args(&WhisperArgs {
        model,
        wav,
        out_base: out,
        language: "auto",
        threads: 4,
        dtw: "large.v3.turbo",
        vad_model: Some(vad),
        gpu: true,
    }));
    assert_eq!(
        gpu,
        [
            "-m",
            &model.to_string_lossy(),
            "-f",
            &wav.to_string_lossy(),
            "-l",
            "auto",
            "-t",
            "4",
            "-ojf",
            "-of",
            &out.to_string_lossy(),
            "-pp",
            "-dtw",
            "large.v3.turbo",
            "-nfa",
            "--vad",
            "-vm",
            &vad.to_string_lossy(),
        ]
    );
    let cpu = s(whisper_args(&WhisperArgs {
        model,
        wav,
        out_base: out,
        language: "ru",
        threads: 0,
        dtw: "small",
        vad_model: None,
        gpu: false,
    }));
    assert_eq!(cpu.last().map(String::as_str), Some("-ng"));
    assert!(!cpu.contains(&"--vad".to_owned()));
    assert!(cpu.windows(2).any(|w| w == ["-t", "1"]));
    assert!(cpu.windows(2).any(|w| w == ["-l", "ru"]));
}

#[test]
fn env_for_devices() {
    assert!(device_env(&Device::Cpu).is_empty());
    let env = device_env(&Device::Gpu {
        index: 1,
        name: "NVIDIA".into(),
        no_coopmat: false,
    });
    assert_eq!(env, [("GGML_VK_VISIBLE_DEVICES".into(), "1".into())]);
    let env = device_env(&Device::Gpu {
        index: 0,
        name: "AMD".into(),
        no_coopmat: true,
    });
    assert_eq!(env.len(), 3);
    assert!(env.iter().any(|(k, _)| k == "GGML_VK_DISABLE_COOPMAT"));
}

#[test]
fn stdout_segment_times() {
    assert_eq!(
        segment_end_from_stdout("[00:00:02.750 --> 00:01:05.120]   Today we are"),
        Some(65.12)
    );
    assert_eq!(
        segment_end_from_stdout("[01:00:00.000 --> 01:00:01.500]  x"),
        Some(3601.5)
    );
    assert_eq!(
        segment_end_from_stdout("whisper_print_timings: total"),
        None
    );
}

#[test]
fn exit_codes() {
    assert_eq!(exit_code_text(Some(-1_073_740_791)), "0xC0000409");
    assert_eq!(exit_code_text(Some(1)), "1");
    assert_eq!(exit_code_text(None), "none");
}

#[test]
fn model_errors_get_codes() {
    let code = |e: StageError| match e {
        StageError::Failed { code, .. } => code,
        StageError::Cancelled => None,
    };
    assert_eq!(
        code(model_error(
            ModelError::Download("x".into()),
            crate::i18n::Lang::Ru
        )),
        Some(FailureCode::ModelDownload)
    );
    assert_eq!(
        code(model_error(
            ModelError::Corrupt("x".into()),
            crate::i18n::Lang::Ru
        )),
        Some(FailureCode::ModelCorrupt)
    );
    assert_eq!(
        code(model_error(
            ModelError::DiskFull {
                drive: "C:".into(),
                need_bytes: 1,
                free_bytes: 0
            },
            crate::i18n::Lang::Ru
        )),
        Some(FailureCode::DiskFull)
    );
    assert!(matches!(
        model_error(ModelError::Cancelled, crate::i18n::Lang::Ru),
        StageError::Cancelled
    ));
}

#[test]
fn transcript_shape() {
    let t = Transcript {
        language: "ru".into(),
        duration: 12.5,
        model: "small".into(),
        backend: BackendKind::Vulkan,
        words: vec![Word {
            i: 0,
            w: "Привет,".into(),
            start: 0.1,
            end: 0.5,
            p: 0.9,
        }],
        fallback_reason: None,
    };
    let v = serde_json::to_value(&t).unwrap();
    assert_eq!(v["backend"], "vulkan");
    assert_eq!(v["model"], "small");
    assert_eq!(v["words"][0]["w"], "Привет,");
    assert_eq!(v["words"][0]["p"], 0.9);
}

#[cfg(test)]
pub(crate) mod integration;
pub(crate) mod turbo;
