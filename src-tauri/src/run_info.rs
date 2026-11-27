//! Начало `job.log`: версия приложения, ОС, железо, энкодер, модель whisper, опции и
//! исходник. Параметры видео пишет этап `probe`. Без ключей и путей к ним.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use crate::hw::HwService;
use crate::jobs::RunInfo;
use crate::jobs::model::JobState;

pub struct AppRunInfo {
    pub hw: Arc<HwService>,
    pub version: String,
    /// Строки о подменах для проверки «чистой установки» (`REELS_DATA_DIR`,
    /// `REELS_KEYRING_SERVICE`) — пишутся в начало каждого `job.log`.
    pub overrides: Vec<String>,
}

impl RunInfo for AppRunInfo {
    fn header<'a>(
        &'a self,
        job: &'a JobState,
    ) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + 'a>> {
        Box::pin(async move {
            let hw = self.hw.get(false).await;
            let build = if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            };
            let mut lines = vec![format!("Reels Maker {} ({build})", self.version)];
            lines.extend(self.overrides.iter().cloned());
            lines.push(format!(
                "ОС: {} {} {}",
                if hw.os == "windows" {
                    "Windows"
                } else {
                    &hw.os
                },
                hw.os_version,
                hw.arch
            ));
            lines.push(format!(
                "CPU: {}, ядер {}/{}; ОЗУ {} МБ, свободно {} МБ",
                hw.cpu.name,
                hw.cpu.physical_cores,
                hw.cpu.logical_cores,
                hw.ram_total_mb,
                hw.ram_available_mb
            ));
            let gpus: Vec<String> = hw
                .gpus
                .iter()
                .map(|g| {
                    format!(
                        "{} ({}{} МБ, драйвер {})",
                        g.name,
                        if g.integrated {
                            "встроенная, "
                        } else {
                            ""
                        },
                        g.dedicated_vram_mb,
                        g.driver_version.as_deref().unwrap_or("?")
                    )
                })
                .collect();
            lines.push(format!(
                "GPU: {}; Vulkan: {}",
                if gpus.is_empty() {
                    "нет".to_owned()
                } else {
                    gpus.join("; ")
                },
                if hw.vulkan_available {
                    "есть"
                } else {
                    "нет"
                }
            ));
            let forced = std::env::var("REELS_RENDER_ENCODER")
                .ok()
                .filter(|_| cfg!(debug_assertions))
                .map(|e| format!(" (подмена REELS_RENDER_ENCODER={e})"))
                .unwrap_or_default();
            lines.push(format!(
                "энкодер: {}{forced}{}",
                hw.best_encoder.as_deref().unwrap_or("нет"),
                if hw.forced_cpu {
                    ", GPU отключены (REELS_HW_FORCE_CPU)"
                } else {
                    ""
                }
            ));
            let model = crate::models::choose_model(&hw.recommended_model);
            lines.push(format!(
                "модель whisper: {}{}",
                model.id,
                if model.id == hw.recommended_model {
                    String::new()
                } else {
                    format!(
                        " (рекомендована {}, REELS_WHISPER_MODEL)",
                        hw.recommended_model
                    )
                }
            ));
            let o = &job.options;
            lines.push(format!(
                "опции: язык {}, клипов до {}, {}–{} с, стиль {}",
                o.language, o.clip_count, o.min_sec, o.max_sec, o.subtitle_style
            ));
            let size = std::fs::metadata(Path::new(&job.source_path))
                .map(|m| crate::models::human_mb(m.len()))
                .unwrap_or_else(|_| "нет файла".into());
            lines.push(format!("исходник: {} ({size})", job.source_path));
            lines
        })
    }
}
