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
    pub models: Arc<crate::models::ModelManager>,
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
                "OS: {} {} {}",
                if hw.os == "windows" {
                    "Windows"
                } else {
                    &hw.os
                },
                hw.os_version,
                hw.arch
            ));
            lines.push(format!(
                "CPU: {}, cores {}/{}; RAM {} MB, free {} MB",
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
                        "{} ({}{} MB, driver {})",
                        g.name,
                        if g.integrated { "integrated, " } else { "" },
                        g.dedicated_vram_mb,
                        g.driver_version.as_deref().unwrap_or("?")
                    )
                })
                .collect();
            lines.push(format!(
                "GPU: {}; Vulkan: {}",
                if gpus.is_empty() {
                    "none".to_owned()
                } else {
                    gpus.join("; ")
                },
                if hw.vulkan_available { "yes" } else { "no" }
            ));
            let forced = std::env::var("REELS_RENDER_ENCODER")
                .ok()
                .filter(|_| cfg!(debug_assertions))
                .map(|e| format!(" (override REELS_RENDER_ENCODER={e})"))
                .unwrap_or_default();
            lines.push(format!(
                "encoder: {}{forced}{}",
                hw.best_encoder.as_deref().unwrap_or("none"),
                if hw.forced_cpu {
                    ", GPUs disabled (REELS_HW_FORCE_CPU)"
                } else {
                    ""
                }
            ));
            let model = self.models.choose(&hw.recommended_model);
            lines.push(format!(
                "whisper model: {}{}",
                model.id,
                if model.id == hw.recommended_model {
                    String::new()
                } else {
                    format!(
                        " (recommended {}; settings or REELS_WHISPER_MODEL)",
                        hw.recommended_model
                    )
                }
            ));
            let o = &job.options;
            lines.push(format!(
                "options: language {}, up to {} clips, {}–{} s, style {}",
                o.language, o.clip_count, o.min_sec, o.max_sec, o.subtitle_style
            ));
            let size = std::fs::metadata(Path::new(&job.source_path))
                .map(|m| crate::models::human_mb(crate::i18n::Lang::En, m.len()))
                .unwrap_or_else(|_| "no file".into());
            lines.push(format!("source: {} ({size})", job.source_path));
            lines
        })
    }
}
