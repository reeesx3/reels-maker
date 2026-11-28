//! Правка клипов (этап 9): данные редактора, прокси для превью, раскладка субтитров для
//! превью. Не этап конвейера: работает поверх готовых выходов задачи.

pub mod apply;
pub mod bounds;
pub mod crop;
pub mod editor;
pub mod layout;
pub mod normalize;
pub mod proxy;
pub mod text;

#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::pipeline::subtitles::metrics::FontSet;
use editor::JobData;

/// Кэш данных правки: транскрипт (~2 МБ) и шрифты разбираются один раз, а не на каждое
/// движение ручки или правку строки. Ключ данных задачи — папка и mtime `transcript.json`.
/// Папка задачи, mtime транскрипта, данные.
type CachedJob = (std::path::PathBuf, Option<SystemTime>, Arc<JobData>);

#[derive(Default)]
pub struct EditCache {
    job: Mutex<Option<CachedJob>>,
    fonts: Mutex<Option<Arc<FontSet>>>,
}

impl EditCache {
    pub fn job_data(&self, dir: &Path) -> Result<Arc<JobData>, String> {
        let mtime = std::fs::metadata(dir.join(crate::pipeline::transcribe::TRANSCRIPT_FILE))
            .and_then(|m| m.modified())
            .ok();
        let mut slot = self.job.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((d, m, data)) = slot.as_ref()
            && d == dir
            && *m == mtime
        {
            return Ok(data.clone());
        }
        let data = Arc::new(JobData::load(dir)?);
        *slot = Some((dir.to_owned(), mtime, data.clone()));
        Ok(data)
    }

    pub fn fonts(&self, fonts_dir: &Path) -> Result<Arc<FontSet>, String> {
        let mut slot = self.fonts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = slot.as_ref() {
            return Ok(f.clone());
        }
        let f = Arc::new(
            crate::pipeline::subtitles::load_fonts(fonts_dir, crate::i18n::ui_lang())
                .map_err(editor::stage_msg)?,
        );
        *slot = Some(f.clone());
        Ok(f)
    }
}
