//! Параметры рендера. Все числа — здесь (калибровка — этап 12).

use std::time::Duration;

use super::encoder::Encoder;
use crate::hw::HwInfo;

/// libx264 (запасной энкодер).
#[derive(Debug, Clone, PartialEq)]
pub struct X264Params {
    pub preset: &'static str,
    pub crf: f32,
}

/// h264_nvenc: постоянное качество (`-rc vbr -cq … -b:v 0`) с потолком.
#[derive(Debug, Clone, PartialEq)]
pub struct NvencParams {
    pub preset: &'static str,
    pub tune: &'static str,
    pub cq: u32,
    pub aq_strength: u32,
    pub lookahead: u32,
}

/// h264_qsv: `-global_quality` + `-maxrate` (QVBR). На машине разработки не проверен.
#[derive(Debug, Clone, PartialEq)]
pub struct QsvParams {
    pub preset: &'static str,
    pub global_quality: u32,
}

/// h264_amf: QVBR. Уровень качества: **больше — лучше** (1–51).
#[derive(Debug, Clone, PartialEq)]
pub struct AmfParams {
    pub quality: &'static str,
    pub qvbr_level: u32,
    pub preanalysis: bool,
    pub vbaq: bool,
}

/// Громкость: двухпроходный `loudnorm`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoudnessParams {
    /// Целевая интегральная громкость, LUFS.
    pub i: f64,
    /// Потолок true peak, dBTP. −2,0 вместо −1,5: AAC при кодировании поднимает пики
    /// (замер: −1,5 в `loudnorm` → −1,1 в готовом файле), а проверка требует ≤ −1.
    pub tp: f64,
    pub lra: f64,
    /// Тише этого (и `-inf`) — почти тишина: не нормализуем.
    pub silence_below: f64,
}

/// HDR → SDR тонмаппингом `zscale` + `tonemap`.
#[derive(Debug, Clone, PartialEq)]
pub struct HdrParams {
    /// Яркость «белого» SDR в нитах для перевода в линейный свет: 203 — опорный белый
    /// HDR по BT.2408 (при 100 картинка темнела: белый 84 % от SDR-эталона).
    pub npl: u32,
    /// Оператор фильтра `tonemap`. Замер на синтетической шкале (SDR → PQ/HLG с белым
    /// 203 нит → обратно): `mobius` — белый 97 %, насыщенность 91 %, средняя яркость 98 %
    /// от SDR; `hable` — 68 / 62 / 71 %, `reinhard` — 89 / 83 / 91 %, `clip` режет блики.
    pub operator: &'static str,
    /// Параметр оператора (`param` фильтра `tonemap`), `None` — по умолчанию.
    pub param: Option<f64>,
    pub desat: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderParams {
    pub width: u32,
    pub height: u32,
    /// Выше этой частоты кадр приводится к ней фильтром `fps`.
    pub max_fps: u32,
    /// Ниже этой частоты (Reels/TikTok требуют 23–60) — повтор кадров до кратной.
    pub min_fps: f64,
    /// Фильтр масштабирования (`flags` у `scale`).
    pub scaler: &'static str,
    /// Высота кропа меньше этой — предупреждение «апскейл».
    pub upscale_warn_below: u32,
    /// `blur`: нижний край кадра поверх фона, px холста (строка субтитров — y 1100–1200).
    pub blur_fg_bottom: u32,
    /// `blur`: радиус `boxblur` на фоне в четверть размера (два прохода).
    pub blur_radius: u32,
    /// `blur`: на сколько затемнить фон (`eq=brightness`), 0–1.
    pub blur_dim: f64,
    /// Потолок битрейта видео, кбит/с: при ≤ 30 fps и выше.
    pub maxrate_kbps: u32,
    pub maxrate_kbps_hfr: u32,
    /// `-bufsize` = потолок × множитель.
    pub bufsize_factor: f64,
    pub b_frames: u32,
    pub x264: X264Params,
    pub nvenc: NvencParams,
    pub qsv: QsvParams,
    pub amf: AmfParams,
    pub audio_kbps: u32,
    pub audio_rate: u32,
    pub loudness: LoudnessParams,
    pub fade_in_sec: f64,
    pub fade_out_sec: f64,
    pub hdr: HdrParams,
    /// Столько без прогресса ffmpeg — процесс считается зависшим (AMF с
    /// `-usage high_quality` зависал на 780M без ошибки).
    pub stall_timeout: Duration,
    /// Сколько ждать освобождения слота при исчерпании сессий энкодера.
    pub slot_wait: Duration,
    /// Сбоев аппаратного энкодера в задаче, после которых все клипы идут на libx264.
    pub hw_failures_to_fallback: u32,
    /// Запас при проверке места на диске (× оценку по потолку битрейта).
    pub disk_margin: f64,
    /// Память на один процесс ffmpeg (1080×1920), МБ: ограничение пула по ОЗУ.
    pub ram_per_process_mb: u64,
    /// Предел пула для аппаратных энкодеров (nvenc на потребительских картах — ≤ 3 сессий
    /// на старых драйверах, AMF дальше 3 почти не растёт: замер 63 → 166 → 190 → 199 к/с).
    pub max_parallel_hw: usize,
    pub max_parallel_x264: usize,
}

impl Default for RenderParams {
    fn default() -> Self {
        Self {
            width: 1080,
            height: 1920,
            max_fps: 60,
            min_fps: 23.0,
            scaler: "lanczos",
            upscale_warn_below: 1080,
            blur_fg_bottom: 1040,
            blur_radius: 10,
            blur_dim: 0.06,
            maxrate_kbps: 12_000,
            maxrate_kbps_hfr: 16_000,
            bufsize_factor: 2.0,
            b_frames: 2,
            x264: X264Params {
                preset: "veryfast",
                crf: 20.0,
            },
            nvenc: NvencParams {
                preset: "p5",
                tune: "hq",
                cq: 21,
                aq_strength: 8,
                lookahead: 20,
            },
            qsv: QsvParams {
                preset: "medium",
                global_quality: 22,
            },
            amf: AmfParams {
                quality: "quality",
                qvbr_level: 36,
                preanalysis: true,
                vbaq: true,
            },
            audio_kbps: 128,
            audio_rate: 48_000,
            loudness: LoudnessParams {
                i: -14.0,
                tp: -2.0,
                lra: 11.0,
                silence_below: -50.0,
            },
            fade_in_sec: 0.03,
            fade_out_sec: 0.1,
            hdr: HdrParams {
                npl: 203,
                operator: "mobius",
                param: None,
                desat: 0.0,
            },
            stall_timeout: Duration::from_secs(60),
            slot_wait: Duration::from_secs(120),
            hw_failures_to_fallback: 2,
            disk_margin: 1.5,
            ram_per_process_mb: 600,
            max_parallel_hw: 3,
            max_parallel_x264: 2,
        }
    }
}

impl RenderParams {
    /// Потолок битрейта для частоты кадров.
    pub fn maxrate_for(&self, fps: f64) -> u32 {
        if fps > 31.0 {
            self.maxrate_kbps_hfr
        } else {
            self.maxrate_kbps
        }
    }

    /// Сколько места нужно под ролики, байт: потолок битрейта видео + звук × сумма длин ×
    /// запас (оценка сверху: при постоянном качестве файлы обычно в 3–5 раз меньше).
    pub fn disk_estimate(&self, lens: &[f64], fps: f64) -> u64 {
        let kbps = f64::from(self.maxrate_for(fps) + self.audio_kbps);
        let secs: f64 = lens.iter().filter(|l| l.is_finite() && **l > 0.0).sum();
        (kbps * 1000.0 / 8.0 * secs * self.disk_margin).ceil() as u64
    }

    /// Размер пула и потоков libx264 на процесс.
    ///
    /// - аппаратный энкодер: до `max_parallel_hw` (сессии GPU, декодирование и libass —
    ///   на CPU, поэтому ещё не больше физических ядер / 2);
    /// - libx264: один процесс уже загружает все ядра (замер: 367 к/с одним процессом,
    ///   434 — четырьмя), второй добирает простои на декодировании и libass; потоки делятся
    ///   поровну;
    /// - не больше, чем помещается в свободную память, и не больше числа клипов.
    pub fn pool(&self, hw: &HwInfo, encoder: Encoder, clips: usize) -> Pool {
        let phys = hw.cpu.physical_cores.max(1);
        let logical = hw.cpu.logical_cores.max(1);
        let by_ram = (hw.ram_available_mb / self.ram_per_process_mb.max(1)).max(1) as usize;
        let by_encoder = if encoder.is_hardware() {
            self.max_parallel_hw.min((phys / 2).max(1))
        } else if phys >= 4 {
            self.max_parallel_x264
        } else {
            1
        };
        let size = by_encoder.min(by_ram).min(clips.max(1)).max(1);
        // Потоки libx264 на процесс (на запасном пути аппаратного энкодера тоже).
        let x264_threads = (logical / size).max(1) as u32;
        Pool { size, x264_threads }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pool {
    pub size: usize,
    pub x264_threads: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::CpuInfo;

    fn hw(phys: usize, logical: usize, ram: u64) -> HwInfo {
        let mut h = crate::test_util::hw_info();
        h.cpu = CpuInfo {
            name: "cpu".into(),
            physical_cores: phys,
            logical_cores: logical,
        };
        h.ram_available_mb = ram;
        h
    }

    #[test]
    fn pool_formula() {
        let p = RenderParams::default();
        // Машина разработки: 8 ядер / 16 потоков, 16 ГБ свободно.
        let dev = hw(8, 16, 16_000);
        assert_eq!(
            p.pool(&dev, Encoder::Amf, 5),
            Pool {
                size: 3,
                x264_threads: 5
            }
        );
        assert_eq!(
            p.pool(&dev, Encoder::X264, 5),
            Pool {
                size: 2,
                x264_threads: 8
            }
        );
        assert_eq!(p.pool(&dev, Encoder::Nvenc, 5).size, 3);
        // Клипов меньше пула.
        assert_eq!(p.pool(&dev, Encoder::Amf, 1).size, 1);
        assert_eq!(p.pool(&dev, Encoder::Amf, 0).size, 1);
        // Слабый CPU: 2 ядра / 4 потока.
        let weak = hw(2, 4, 8_000);
        assert_eq!(
            p.pool(&weak, Encoder::X264, 5),
            Pool {
                size: 1,
                x264_threads: 4
            }
        );
        assert_eq!(p.pool(&weak, Encoder::Qsv, 5).size, 1);
        // Мало памяти: 1 ГБ свободно → один процесс.
        assert_eq!(p.pool(&hw(8, 16, 1_000), Encoder::Amf, 5).size, 1);
        assert_eq!(p.pool(&hw(8, 16, 100), Encoder::Amf, 5).size, 1);
    }

    #[test]
    fn disk_estimate_by_ceiling() {
        let p = RenderParams::default();
        // 5 клипов по 30 с, 25 fps: (12000 + 128) кбит/с × 150 с × 1,5 ≈ 341 МБ.
        assert_eq!(p.disk_estimate(&[30.0; 5], 25.0), 341_100_000);
        assert_eq!(p.disk_estimate(&[], 25.0), 0);
        assert!(p.disk_estimate(&[30.0], 60.0) > p.disk_estimate(&[30.0], 30.0));
    }

    #[test]
    fn maxrate_by_fps() {
        let p = RenderParams::default();
        assert_eq!(p.maxrate_for(30000.0 / 1001.0), 12_000);
        assert_eq!(p.maxrate_for(30.0), 12_000);
        assert_eq!(p.maxrate_for(50.0), 16_000);
        assert_eq!(p.maxrate_for(60.0), 16_000);
    }
}
