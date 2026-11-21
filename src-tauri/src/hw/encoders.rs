//! Проверка H.264-энкодеров пробным кодированием.
//!
//! Наличие энкодера в `ffmpeg -encoders` ничего не гарантирует: nvenc есть в сборке и на
//! машине без NVIDIA. Поэтому каждый кандидат кодирует 30 чёрных кадров 1280×720 в null.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::gpu::{GpuInfo, Vendor};
use crate::sidecar::{RunOptions, Sidecar, Sidecars};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Порядок предпочтения. Аппаратный энкодер проверяем, только если есть GPU его вендора;
/// `libx264` (вендор `None`) — всегда.
pub const ENCODER_ORDER: [(&str, Option<Vendor>); 4] = [
    ("h264_nvenc", Some(Vendor::Nvidia)),
    ("h264_qsv", Some(Vendor::Intel)),
    ("h264_amf", Some(Vendor::Amd)),
    ("libx264", None),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderProbe {
    pub name: String,
    pub ok: bool,
    /// Время пробного кодирования, мс.
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<String>,
}

/// Кандидаты для проверки в порядке предпочтения.
pub fn candidates(gpus: &[GpuInfo]) -> Vec<&'static str> {
    ENCODER_ORDER
        .iter()
        .filter(|(_, vendor)| match vendor {
            Some(v) => gpus.iter().any(|g| g.vendor == *v),
            None => true,
        })
        .map(|(name, _)| *name)
        .collect()
}

/// Первый рабочий энкодер по [`ENCODER_ORDER`].
pub fn best(probes: &[EncoderProbe]) -> Option<String> {
    ENCODER_ORDER.iter().find_map(|(name, _)| {
        probes
            .iter()
            .find(|p| p.ok && p.name == *name)
            .map(|p| p.name.clone())
    })
}

pub fn probe_args(encoder: &str) -> Vec<String> {
    [
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=black:s=1280x720:r=30",
        "-frames:v",
        "30",
        "-c:v",
        encoder,
        "-f",
        "null",
        "-",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// Проверить кандидатов по очереди (не параллельно: аппаратные энкодеры делят GPU,
/// а время libx264 исказилось бы).
pub async fn probe_all(sidecars: &Sidecars, gpus: &[GpuInfo]) -> Vec<EncoderProbe> {
    let mut out = Vec::new();
    for name in candidates(gpus) {
        out.push(probe(sidecars, name).await);
    }
    out
}

pub async fn probe(sidecars: &Sidecars, encoder: &str) -> EncoderProbe {
    let opts = RunOptions::with_timeout(PROBE_TIMEOUT);
    let result = sidecars
        .run(Sidecar::Ffmpeg, probe_args(encoder), &opts)
        .await;
    match result {
        Ok(out) if out.success() => EncoderProbe {
            name: encoder.to_owned(),
            ok: true,
            ms: out.elapsed.as_millis() as u64,
            error: None,
        },
        Ok(out) => EncoderProbe {
            name: encoder.to_owned(),
            ok: false,
            ms: out.elapsed.as_millis() as u64,
            error: Some(summarize_error(
                encoder,
                &out.stderr_text(),
                out.status.code(),
            )),
        },
        Err(e) => EncoderProbe {
            name: encoder.to_owned(),
            ok: false,
            ms: 0,
            error: Some(e.to_string()),
        },
    }
}

/// Строки ffmpeg, которые есть в любой ошибке и ничего не объясняют.
const GENERIC_MARKERS: [&str; 6] = [
    "Error while opening encoder",
    "Error sending frames",
    "Task finished with error",
    "Terminating thread",
    "Could not open encoder before EOF",
    "Nothing was written into output file",
];

/// Убрать префиксы вида `[h264_nvenc @ 0000021c1e9fac40] `.
fn strip_context(line: &str) -> &str {
    let mut s = line.trim();
    while s.starts_with('[') {
        match s.find("] ") {
            Some(i) => s = s[i + 2..].trim_start(),
            None => break,
        }
    }
    s
}

/// Короткое понятное описание ошибки: сначала строки самого энкодера
/// (`[h264_nvenc @ ...] Cannot load nvcuda.dll`), иначе первые неслужебные строки.
pub fn summarize_error(encoder: &str, stderr: &str, code: Option<i32>) -> String {
    let own_tag = format!("[{encoder} @");
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let own: Vec<&str> = lines
        .iter()
        .filter(|l| l.starts_with(&own_tag))
        .map(|l| strip_context(l))
        .collect();
    let picked: Vec<&str> = if own.is_empty() {
        lines
            .iter()
            .filter(|l| !GENERIC_MARKERS.iter().any(|m| l.contains(m)))
            .map(|l| strip_context(l))
            .collect()
    } else {
        own
    };

    let mut unique: Vec<&str> = Vec::new();
    for l in picked {
        if !l.is_empty() && !unique.contains(&l) {
            unique.push(l);
        }
        if unique.len() == 2 {
            break;
        }
    }
    let mut text = unique.join("; ");
    if text.is_empty() {
        text = match code {
            Some(c) => format!("ffmpeg завершился с кодом {c}"),
            None => "ffmpeg завершился с ошибкой".to_owned(),
        };
    }
    if text.chars().count() > 300 {
        text = text.chars().take(299).collect::<String>() + "…";
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(vendor: Vendor, integrated: bool) -> GpuInfo {
        GpuInfo {
            pci_vendor_id: 0,
            pci_device_id: 0,
            luid: None,
            name: format!("{vendor:?}"),
            vendor,
            dedicated_vram_mb: if integrated { 128 } else { 8192 },
            integrated,
            driver_version: None,
        }
    }

    fn probe_result(name: &str, ok: bool) -> EncoderProbe {
        EncoderProbe {
            name: name.into(),
            ok,
            ms: 100,
            error: None,
        }
    }

    #[test]
    fn candidates_follow_vendors() {
        assert_eq!(candidates(&[]), vec!["libx264"]);
        assert_eq!(
            candidates(&[gpu(Vendor::Intel, true), gpu(Vendor::Nvidia, false)]),
            vec!["h264_nvenc", "h264_qsv", "libx264"]
        );
        assert_eq!(
            candidates(&[gpu(Vendor::Amd, true)]),
            vec!["h264_amf", "libx264"]
        );
        assert_eq!(candidates(&[gpu(Vendor::Other, false)]), vec!["libx264"]);
    }

    #[test]
    fn best_is_first_working_in_order() {
        // Гибридный ноутбук NVIDIA + Intel: оба работают — выигрывает nvenc.
        let probes = [
            probe_result("libx264", true),
            probe_result("h264_qsv", true),
            probe_result("h264_nvenc", true),
        ];
        assert_eq!(best(&probes).as_deref(), Some("h264_nvenc"));

        let probes = [
            probe_result("h264_nvenc", false),
            probe_result("h264_qsv", false),
            probe_result("libx264", true),
        ];
        assert_eq!(best(&probes).as_deref(), Some("libx264"));

        assert_eq!(best(&[probe_result("libx264", false)]), None);
        assert_eq!(best(&[]), None);
    }

    #[test]
    fn summarizes_nvenc_error() {
        let stderr = "\
[h264_nvenc @ 0000021c1e9fac40] Cannot load nvcuda.dll
[vost#0:0/h264_nvenc @ 0000021c1e9fa900] [enc:h264_nvenc @ 0000021c1e9fab80] Error while opening encoder - maybe incorrect parameters such as bit_rate, rate, width or height.
[vf#0:0 @ 0000021c1ea15bc0] Error sending frames to consumers: Operation not permitted
[vost#0:0/h264_nvenc @ 0000021c1e9fa900] Terminating thread with return code -22 (Invalid argument)
[out#0/null @ 0000021c1e9694c0] Nothing was written into output file, because at least one of its streams received no packets.
";
        assert_eq!(
            summarize_error("h264_nvenc", stderr, Some(-22)),
            "Cannot load nvcuda.dll"
        );
    }

    #[test]
    fn summarizes_qsv_error_dedup() {
        let stderr = "\
[h264_qsv @ 0000020720161180] Error creating a MFX session: -9.
[h264_qsv @ 0000020720161180] The current mfx implementation is not supported, try next mfx implementation.
[h264_qsv @ 0000020720161180] Error creating a MFX session: -9.
[vost#0:0/h264_qsv @ 00000207201608c0] Terminating thread with return code -22 (Invalid argument)
";
        assert_eq!(
            summarize_error("h264_qsv", stderr, Some(1)),
            "Error creating a MFX session: -9.; The current mfx implementation is not supported, try next mfx implementation."
        );
    }

    #[test]
    fn summarizes_unknown_error() {
        let stderr =
            "[out#0/null @ 0000] Nothing was written into output file\nSomething odd happened\n";
        assert_eq!(
            summarize_error("h264_amf", stderr, Some(1)),
            "Something odd happened"
        );
        assert_eq!(
            summarize_error("h264_amf", "", Some(-1094995529)),
            "ffmpeg завершился с кодом -1094995529"
        );
    }

    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
    async fn real_libx264_probe_works() {
        let p = probe(&crate::test_util::sidecars(), "libx264").await;
        assert!(p.ok, "{:?}", p.error);
    }
}
