//! Рендер одного клипа вне этапа (перерендер после правки, этап 9): окружение клипа
//! теми же правилами, что у этапа, отчёт о готовом ролике и запись одного клипа в
//! `out/render.json` (остальные записи не трогаются).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::clip::{ClipDone, ClipEnv};
use super::encoder::Encoder;
use super::fallback::EncoderState;
use super::graph::{FramePlan, plan_frame, target_rate};
use super::report::{
    ClipReport, ClipStatus, OUT_DIR, REPORT_FILE, REPORT_SCHEMA_VERSION, RenderReport,
};
use super::{RenderDeps, filter_caps, read_report, read_source};
use crate::i18n::Lang;
use crate::jobs::fsio::write_output;
use crate::jobs::log::{JobLog, LogScope};
use crate::jobs::model::JobState;
use crate::pipeline::facetrack::model::ClipCrop;
use crate::pipeline::probe::{Hdr, probe_with_cancel};
use crate::pipeline::subtitles::fonts::missing_fonts;
use crate::sidecar::{CancellationToken, Sidecars};

/// Окружение рендера одного клипа и всё, что нужно для его отчёта.
pub struct SingleEnv {
    pub env: ClipEnv,
    pub encoders: EncoderState,
    pub chosen: Encoder,
    pub hdr: Option<Hdr>,
    pub frame: FramePlan,
}

/// Размер пула перерендера — по правилам рендера.
pub async fn pool_size(deps: &RenderDeps) -> usize {
    let (hw, _) = deps.hw.hw().await;
    let chosen = chosen_encoder(deps, &hw);
    deps.debug
        .parallel
        .unwrap_or(deps.params.pool(&hw, chosen, 10).size)
}

fn chosen_encoder(deps: &RenderDeps, hw: &crate::hw::HwInfo) -> Encoder {
    deps.debug.encoder.unwrap_or_else(|| {
        hw.best_encoder
            .as_deref()
            .and_then(Encoder::parse)
            .unwrap_or(Encoder::X264)
    })
}

/// Окружение клипа: исходник, энкодер, кадр, частота, тонмаппинг — как у этапа `render`.
pub async fn prepare(
    sidecars: &Sidecars,
    log: Arc<JobLog>,
    scope: LogScope,
    dir: &Path,
    job: &JobState,
    deps: &RenderDeps,
    cancel: &CancellationToken,
) -> Result<SingleEnv, String> {
    let l = job.options.ui_language;
    let mut source = read_source(dir, l).map_err(crate::clips::editor::stage_msg)?;
    let source_path = PathBuf::from(&job.source_path);
    if source.lacks_render_fields()
        && let Ok(fresh) = probe_with_cancel(sidecars, &source_path, Some(cancel.clone())).await
    {
        source.merge_render_fields(&fresh);
    }
    if source.audio.is_none() {
        return Err(crate::i18n::render::no_audio_track(l));
    }
    let missing = missing_fonts(&deps.fonts_dir);
    if !missing.is_empty() {
        return Err(crate::i18n::render::fonts_missing(l));
    }
    let (hw, _) = deps.hw.hw().await;
    let chosen = chosen_encoder(deps, &hw);
    let p = &deps.params;
    let pool = p.pool(&hw, chosen, 10);
    let parallel = deps.debug.parallel.unwrap_or(pool.size);
    let x264_threads = deps.debug.parallel.map_or(pool.x264_threads, |n| {
        (hw.cpu.logical_cores / n).max(1) as u32
    });
    let caps = filter_caps(sidecars).await;
    let rate = target_rate(&source, p);
    let frame = plan_frame(&source);
    let hdr = source.color.as_ref().and_then(|c| c.hdr);
    let out_dir = dir.join(OUT_DIR);
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("{}: {e}", crate::i18n::render::out_dir_failed(l)))?;
    let _ = parallel;
    Ok(SingleEnv {
        env: ClipEnv {
            sidecars: sidecars.clone(),
            log,
            stage: scope,
            source_path,
            source,
            fonts_dir: deps.fonts_dir.clone(),
            out_dir,
            params: p.clone(),
            frame,
            rate: rate.rate,
            mapper: caps.tone_mapper(),
            min_sec: job.options.min_sec.min(crate::clips::bounds::MIN_LEN),
            max_sec: job.options.max_sec.max(crate::clips::bounds::MAX_LEN),
            x264_threads,
            break_hw: deps.debug.break_hw,
            fail_clip: deps.debug.fail_clip.clone(),
            lang: l,
        },
        encoders: EncoderState::new(chosen, p.hw_failures_to_fallback, p.slot_wait),
        chosen,
        hdr,
        frame,
    })
}

/// Запись готового ролика в `render.json`.
pub fn done_report(
    id: &str,
    d: &ClipDone,
    hdr: Option<Hdr>,
    crop: ClipCrop,
    rev: u32,
) -> ClipReport {
    ClipReport {
        rev,
        id: id.to_owned(),
        status: ClipStatus::Done,
        file: Some(format!("{OUT_DIR}/{id}.mp4")),
        encoder: Some(d.encoder),
        width: Some(d.verify.width),
        height: Some(d.verify.height),
        fps: Some(d.verify.fps.clone()),
        duration_sec: Some(d.verify.duration_sec),
        size_bytes: Some(d.verify.size_bytes),
        bitrate: Some(d.verify.bitrate),
        loudness: Some(d.loudness.clone()),
        hdr,
        tonemapped: Some(d.tonemapped),
        crop: Some(crop),
        ms: d.ms,
        error: None,
    }
}

/// Заменить (или добавить) запись одного клипа; остальные записи не трогаются,
/// предупреждение о частичном успехе пересчитывается. Нет отчёта — создаётся.
pub fn upsert(dir: &Path, clip: ClipReport, chosen: Encoder, l: Lang) -> Result<(), String> {
    let mut rep = read_report(dir).unwrap_or(RenderReport {
        schema_version: REPORT_SCHEMA_VERSION,
        created_at: crate::jobs::clock::now_ms(),
        encoder: chosen,
        parallel: 1,
        warnings: Vec::new(),
        clips: Vec::new(),
    });
    match rep.clips.iter_mut().find(|c| c.id == clip.id) {
        Some(slot) => *slot = clip,
        None => rep.clips.push(clip),
    }
    rep.warnings.retain(|w| {
        !crate::i18n::render::SOME_FAILED_PREFIXES
            .iter()
            .any(|p| w.starts_with(p))
    });
    let total = rep.clips.len();
    let failed = rep
        .clips
        .iter()
        .filter(|c| c.status != ClipStatus::Done)
        .count();
    if failed > 0 {
        rep.warnings
            .push(crate::i18n::render::some_failed(l, failed, total));
    }
    let json = serde_json::to_vec_pretty(&rep).map_err(|e| e.to_string())?;
    write_output(&dir.join(OUT_DIR).join(REPORT_FILE), &json)
        .map_err(|e| format!("{}: {e}", crate::i18n::render::report_save_failed(l)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rep(id: &str, status: ClipStatus, rev: u32) -> ClipReport {
        let mut r = ClipReport::error(id, "x", 1);
        r.status = status;
        r.rev = rev;
        r
    }

    #[test]
    fn upsert_replaces_one_clip_and_recounts_failures() {
        let tmp = crate::test_util::TempDir::new("render-upsert");
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join(OUT_DIR)).unwrap();
        let base = RenderReport {
            schema_version: REPORT_SCHEMA_VERSION,
            created_at: 5,
            encoder: Encoder::Amf,
            parallel: 2,
            warnings: vec![
                "Исходник 1280×720: …".into(),
                "Не удалось сделать 1 из 2 роликов — подробности в job.log".into(),
            ],
            clips: vec![
                rep("c01", ClipStatus::Done, 0),
                rep("c02", ClipStatus::Error, 0),
            ],
        };
        write_output(
            &dir.join(OUT_DIR).join(REPORT_FILE),
            &serde_json::to_vec(&base).unwrap(),
        )
        .unwrap();
        upsert(
            dir,
            rep("c02", ClipStatus::Done, 3),
            Encoder::X264,
            Lang::Ru,
        )
        .unwrap();
        let r = read_report(dir).unwrap();
        assert_eq!(r.clips[0], base.clips[0], "чужая запись не тронута");
        assert_eq!((r.clips[1].status, r.clips[1].rev), (ClipStatus::Done, 3));
        assert_eq!(r.warnings, ["Исходник 1280×720: …"]);
        assert_eq!((r.created_at, r.parallel, r.encoder), (5, 2, Encoder::Amf));
        // Свой клип — в конец; ошибка — предупреждение снова.
        upsert(
            dir,
            rep("u01", ClipStatus::Error, 1),
            Encoder::X264,
            Lang::Ru,
        )
        .unwrap();
        let r = read_report(dir).unwrap();
        assert_eq!(r.clips.len(), 3);
        assert!(r.warnings.iter().any(|w| w.contains("1 из 3")));
    }
}
