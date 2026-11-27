//! Рендер: ошибки этапа и клипов, предупреждения `render.json`, проверка готового ролика.

use super::{Lang, tr};

/// Секунды с двумя знаками: `12,34` / `12.34`.
pub fn sec(l: Lang, v: f64) -> String {
    let s = format!("{v:.2}");
    match l {
        Lang::Ru => s.replace('.', ","),
        Lang::En => s,
    }
}

pub fn preparing(l: Lang) -> String {
    tr(l, "Подготовка", "Preparing")
}

pub fn done_of(l: Lang, done: usize, n: usize) -> String {
    match l {
        Lang::Ru => format!("Готово {done} из {n}"),
        Lang::En => format!("Done {done} of {n}"),
    }
}

pub fn done_of_failed(l: Lang, done: usize, n: usize, failed: usize) -> String {
    match l {
        Lang::Ru => format!("Готово {done} из {n} — {failed} не удалось"),
        Lang::En => format!("Done {done} of {n} — {failed} failed"),
    }
}

pub fn no_clips_done(l: Lang) -> String {
    tr(
        l,
        "Не удалось сделать ни одного ролика. Подробности — в job.log",
        "Couldn't make a single clip. Details are in job.log",
    )
}

pub fn clips_list_empty(l: Lang) -> String {
    tr(
        l,
        "Список клипов пуст — рендерить нечего",
        "The clip list is empty — nothing to render",
    )
}

pub fn no_audio_track(l: Lang) -> String {
    tr(
        l,
        "В видео нет звуковой дорожки — ролики со звуком сделать нельзя",
        "The video has no audio track — clips with sound can't be made",
    )
}

pub fn no_audio_track_short(l: Lang) -> String {
    tr(
        l,
        "В видео нет звуковой дорожки",
        "The video has no audio track",
    )
}

pub fn no_subs_for_clip(l: Lang, id: &str) -> String {
    match l {
        Lang::Ru => {
            format!("Нет субтитров для клипа {id} — перезапустите обработку с этапа субтитров")
        }
        Lang::En => {
            format!("No subtitles for clip {id} — restart processing from the subtitles step")
        }
    }
}

pub fn hdr_no_tonemap(l: Lang) -> String {
    tr(
        l,
        "Видео в HDR, а перевести его в обычный цвет нечем — цвета могут быть бледными",
        "The video is HDR and can't be converted to standard color — colors may look washed out",
    )
}

pub fn upscaled(l: Lang, sw: u32, sh: u32, cw: u32, ch: u32, w: u32, h: u32) -> String {
    match l {
        Lang::Ru => format!(
            "Исходник {sw}×{sh}: кадр 9:16 — {cw}×{ch}, ролики растянуты до {w}×{h} и могут быть мягкими"
        ),
        Lang::En => format!(
            "Source {sw}×{sh}: the 9:16 frame is {cw}×{ch}, clips are upscaled to {w}×{h} and may look soft"
        ),
    }
}

pub fn fps_raised(l: Lang, src: f64, rate: &str) -> String {
    match l {
        Lang::Ru => format!(
            "Частота исходника {src:.1} к/с ниже минимума платформ — кадры повторены до {rate}"
        ),
        Lang::En => format!(
            "The source frame rate {src:.1} fps is below the platforms' minimum — frames are repeated up to {rate}"
        ),
    }
}

pub fn disk_full(l: Lang, drive: &str, need_mb: &str, free_mb: &str) -> String {
    match l {
        Lang::Ru => format!(
            "Не хватает места на диске {drive} — нужно около {need_mb} МБ, свободно {free_mb} МБ"
        ),
        Lang::En => format!(
            "Not enough space on drive {drive} — about {need_mb} MB needed, {free_mb} MB free"
        ),
    }
}

pub fn out_dir_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось создать папку для роликов",
        "Couldn't create the clips folder",
    )
}

pub fn clip_failed(l: Lang) -> String {
    tr(l, "Не удалось сделать ролик", "Couldn't make the clip")
}

pub fn fell_back(l: Lang, n: usize, total: usize, enc: &str) -> String {
    match l {
        Lang::Ru => format!("{n} из {total} роликов сделаны на libx264: {enc} не справился"),
        Lang::En => format!("{n} of {total} clips were made with libx264: {enc} failed"),
    }
}

pub fn some_failed(l: Lang, failed: usize, total: usize) -> String {
    match l {
        Lang::Ru => {
            format!("Не удалось сделать {failed} из {total} роликов — подробности в job.log")
        }
        Lang::En => format!("Failed to make {failed} of {total} clips — details are in job.log"),
    }
}

/// Начала предупреждения [`some_failed`] на обоих языках (перерендер заменяет его, на каком
/// бы языке оно ни было записано).
pub const SOME_FAILED_PREFIXES: [&str; 2] = ["Не удалось сделать", "Failed to make"];

pub fn report_save_failed(l: Lang) -> String {
    tr(
        l,
        "Не удалось сохранить отчёт рендера",
        "Couldn't save the render report",
    )
}

pub fn encoder_stalled(l: Lang) -> String {
    tr(
        l,
        "ffmpeg завис при кодировании ролика",
        "ffmpeg hung while encoding the clip",
    )
}

pub fn encode_failed(l: Lang, detail: &str) -> String {
    match l {
        Lang::Ru => format!("Не удалось закодировать ролик ({detail})"),
        Lang::En => format!("Couldn't encode the clip ({detail})"),
    }
}

pub fn ffmpeg_start_failed(l: Lang) -> String {
    tr(l, "Не удалось запустить ffmpeg", "Couldn't start ffmpeg")
}

pub fn clip_save_failed(l: Lang) -> String {
    tr(l, "Не удалось сохранить ролик", "Couldn't save the clip")
}

// Проверка готового ролика.

pub fn v_unreadable(l: Lang) -> String {
    tr(
        l,
        "Не удалось прочитать готовый ролик",
        "Couldn't read the finished clip",
    )
}

pub fn v_no_video(l: Lang) -> String {
    tr(l, "В ролике нет видео", "The clip has no video")
}

pub fn v_no_audio(l: Lang) -> String {
    tr(l, "Ролик получился без звука", "The clip has no sound")
}

pub fn v_no_faststart(l: Lang) -> String {
    tr(
        l,
        "Файл записан не полностью или без быстрого старта (moov после mdat)",
        "The file is incomplete or has no fast start (moov after mdat)",
    )
}

pub fn v_codec(l: Lang, codec: &str) -> String {
    match l {
        Lang::Ru => format!("Неверный кодек видео: {codec}"),
        Lang::En => format!("Wrong video codec: {codec}"),
    }
}

pub fn v_profile(l: Lang, profile: &str) -> String {
    match l {
        Lang::Ru => format!("Профиль H.264 не High: {profile}"),
        Lang::En => format!("H.264 profile isn't High: {profile}"),
    }
}

pub fn v_level(l: Lang, level: f64) -> String {
    match l {
        Lang::Ru => format!("Уровень H.264 {level:.1} вместо ≤ 4.2"),
        Lang::En => format!("H.264 level {level:.1} instead of ≤ 4.2"),
    }
}

pub fn v_size(l: Lang, w: u32, h: u32) -> String {
    match l {
        Lang::Ru => format!("Неверный размер кадра {w}×{h}"),
        Lang::En => format!("Wrong frame size {w}×{h}"),
    }
}

pub fn v_pix(l: Lang, pix: &str) -> String {
    match l {
        Lang::Ru => format!("Неверный формат пикселей: {pix}"),
        Lang::En => format!("Wrong pixel format: {pix}"),
    }
}

pub fn v_sar(l: Lang, sar: &str) -> String {
    match l {
        Lang::Ru => format!("Пиксели не квадратные (SAR {sar})"),
        Lang::En => format!("Pixels aren't square (SAR {sar})"),
    }
}

pub fn v_fps(l: Lang, got: &str, want: &str) -> String {
    match l {
        Lang::Ru => format!("Частота кадров {got} вместо {want}"),
        Lang::En => format!("Frame rate {got} instead of {want}"),
    }
}

pub fn v_color(l: Lang) -> String {
    tr(l, "Нет меток цвета BT.709", "No BT.709 color tags")
}

pub fn v_rotation(l: Lang) -> String {
    tr(
        l,
        "В ролике осталась матрица поворота",
        "The clip still has a rotation matrix",
    )
}

pub fn v_audio_format(l: Lang) -> String {
    tr(
        l,
        "Звук не AAC-LC 48 кГц стерео",
        "Audio isn't AAC-LC 48 kHz stereo",
    )
}

pub fn v_duration(l: Lang, got: f64, want: f64) -> String {
    let (g, w) = (sec(l, got), sec(l, want));
    match l {
        Lang::Ru => format!("Длительность {g} с вместо {w} с"),
        Lang::En => format!("Duration {g} s instead of {w} s"),
    }
}

pub fn v_audio_duration(l: Lang, got: f64, want: f64) -> String {
    let (g, w) = (sec(l, got), sec(l, want));
    match l {
        Lang::Ru => format!("Длина звука {g} с вместо {w} с"),
        Lang::En => format!("Audio length {g} s instead of {w} s"),
    }
}

pub fn v_duration_range(l: Lang, got: f64, min: f64, max: f64) -> String {
    let g = sec(l, got);
    match l {
        Lang::Ru => format!("Длительность {g} с вне {min}–{max} с"),
        Lang::En => format!("Duration {g} s is outside {min}–{max} s"),
    }
}

pub fn v_bitrate(l: Lang, got: f64, max: f64) -> String {
    match l {
        Lang::Ru => format!("Битрейт {got:.1} Мбит/с выше потолка {max:.1}"),
        Lang::En => format!("Bitrate {got:.1} Mbps is above the {max:.1} cap"),
    }
}

pub fn fonts_missing(l: Lang) -> String {
    tr(
        l,
        "Не найдены шрифты субтитров — переустановите программу",
        "Subtitle fonts are missing — reinstall the app",
    )
}

pub fn video_info_corrupt(l: Lang) -> String {
    tr(
        l,
        "Сведения о видео повреждены — перезапустите обработку с начала",
        "The video information is damaged — restart processing from the beginning",
    )
}
