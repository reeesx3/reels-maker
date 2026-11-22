//! Граф фильтров рендера — чистые функции от сведений об исходнике.
//!
//! Видео: (автоповорот ffmpeg) → [SAR ≠ 1: `scale` до квадратного пикселя] → кроп 9:16 по
//! чётным размерам → [HDR → SDR] → `scale=1080:1920` (BT.709, TV) → `setsar=1` → `fps` →
//! `format=yuv420p` → метки BT.709 → `subtitles`. Всё дорогое — после кропа (меньше
//! пикселей). Звук: выравнивание по шкале → стерео → [`loudnorm`] → 48 кГц → фейды →
//! `apad` (длину режет выходной `-t`).

use std::path::Path;

use crate::pipeline::probe::{Hdr, SourceInfo, parse_rate};
use crate::pipeline::subtitles::filter_path::{BT709_TAGS, subtitles_filter};

use super::params::RenderParams;

/// Частота дробью.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub num: u32,
    pub den: u32,
}

impl Rate {
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }

    pub fn as_f64(self) -> f64 {
        f64::from(self.num) / f64::from(self.den.max(1))
    }

    /// Длительность кадра, с.
    pub fn frame_sec(self) -> f64 {
        1.0 / self.as_f64()
    }
}

impl std::fmt::Display for Rate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.num, self.den)
    }
}

/// Стандартные частоты (решение 3): дробные NTSC сохраняются дробями.
pub const STANDARD_RATES: [Rate; 8] = [
    Rate::new(24000, 1001),
    Rate::new(24, 1),
    Rate::new(25, 1),
    Rate::new(30000, 1001),
    Rate::new(30, 1),
    Rate::new(50, 1),
    Rate::new(60000, 1001),
    Rate::new(60, 1),
];

/// Насколько частота может отличаться от стандартной, чтобы считаться ею.
const RATE_TOLERANCE: f64 = 0.005;

fn nearest_standard(fps: f64) -> Rate {
    *STANDARD_RATES
        .iter()
        .min_by(|a, b| {
            let da = (a.as_f64() / fps).ln().abs();
            let db = (b.as_f64() / fps).ln().abs();
            da.total_cmp(&db)
        })
        .expect("список не пуст")
}

/// Ближайшая стандартная, если она в пределах допуска (24 и 24000/1001 различаются на
/// 0,1 % — берётся ближайшая, а не первая подходящая).
fn exact_standard(fps: f64) -> Option<Rate> {
    Some(nearest_standard(fps)).filter(|r| (r.as_f64() / fps - 1.0).abs() < RATE_TOLERANCE)
}

/// Выбранная частота выхода.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RatePlan {
    pub rate: Rate,
    /// `r_frame_rate` и `avg_frame_rate` расходятся — похоже на переменную частоту.
    pub vfr: bool,
    /// Исходник быстрее предела (120 fps → 60).
    pub reduced: bool,
    /// Исходник медленнее минимума платформ (15 fps → 30 повтором кадров).
    pub raised: bool,
    /// Частота исходника, к которой привязан выбор, к/с.
    pub source_fps: f64,
}

/// Частота выхода: исходная (стандартная — как есть, дробная — дробью), но не выше
/// `max_fps`; переменная → ближайшая стандартная по средней; ниже `min_fps` — кратная
/// стандартная (15 → 30, 12,5 → 25).
pub fn target_rate(src: &SourceInfo, p: &RenderParams) -> RatePlan {
    let r = src.frame_rate.as_deref().and_then(parse_rate);
    let avg = src.avg_frame_rate.as_deref().and_then(parse_rate);
    let vfr = matches!((r, avg), (Some(r), Some(a)) if (r / a - 1.0).abs() >= RATE_TOLERANCE);
    // Средняя честнее: у записей с телефона r_frame_rate бывает 90000/1 или 120.
    let fps = avg
        .or(r)
        .or((src.fps > 0.0).then_some(src.fps))
        .unwrap_or(30.0);
    let max = f64::from(p.max_fps);
    if fps > max * (1.0 + RATE_TOLERANCE) {
        return RatePlan {
            rate: Rate::new(p.max_fps, 1),
            vfr,
            reduced: true,
            raised: false,
            source_fps: fps,
        };
    }
    if fps < p.min_fps {
        let rate = STANDARD_RATES
            .iter()
            .copied()
            .filter(|s| s.as_f64() >= p.min_fps)
            .find(|s| {
                let k = s.as_f64() / fps;
                (k / k.round() - 1.0).abs() < 0.0005
            })
            .unwrap_or(Rate::new(30, 1));
        return RatePlan {
            rate,
            vfr,
            reduced: false,
            raised: true,
            source_fps: fps,
        };
    }
    let rate = exact_standard(fps)
        .or_else(|| r.and_then(exact_standard).filter(|_| vfr))
        .unwrap_or_else(|| nearest_standard(fps));
    RatePlan {
        rate,
        vfr,
        reduced: false,
        raised: false,
        source_fps: fps,
    }
}

/// Где в кадре исходника вырезается 9:16. Этап 8 добавит `Track(keyframes)` (кроп по
/// траектории лица: `crop` с выражением по времени или `sendcmd`) и `Blur` (размытый фон
/// + вписанный кадр) — меняется только начало графа до `scale`.
#[derive(Debug, Clone, PartialEq)]
pub enum CropPlan {
    Center,
}

/// Геометрия кадра.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramePlan {
    /// Неквадратный пиксель: сначала `scale` до этого размера и `setsar=1`.
    pub square: Option<(u32, u32)>,
    /// Размер кадра, из которого вырезаем (после автоповорота и SAR).
    pub src_w: u32,
    pub src_h: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    pub crop_x: u32,
    pub crop_y: u32,
}

fn even_floor(x: f64) -> u32 {
    ((x / 2.0).floor().max(1.0) as u32) * 2
}

/// Кроп по центру 9:16 по чётным размерам. Автоповорот ffmpeg делается до фильтров,
/// поэтому берётся размер для показа; SAR после поворота на 90° переворачивается.
pub fn plan_frame(src: &SourceInfo, _crop: &CropPlan) -> FramePlan {
    let (dw, dh) = (src.display_width.max(2), src.display_height.max(2));
    let mut sar = src.sar_value();
    if src.rotation % 180 == 90 {
        sar = 1.0 / sar;
    }
    let (w, h, square) = if (sar - 1.0).abs() > 0.001 {
        let w = even_floor((f64::from(dw) * sar).round());
        let h = even_floor(f64::from(dh));
        (w, h, Some((w, h)))
    } else {
        (dw, dh, None)
    };
    let (cw, ch) = if u64::from(w) * 16 > u64::from(h) * 9 {
        (
            even_floor(f64::from(h) * 9.0 / 16.0),
            even_floor(f64::from(h)),
        )
    } else {
        (
            even_floor(f64::from(w)),
            even_floor(f64::from(w) * 16.0 / 9.0),
        )
    };
    let (cw, ch) = (
        cw.min(even_floor(f64::from(w))),
        ch.min(even_floor(f64::from(h))),
    );
    FramePlan {
        square,
        src_w: w,
        src_h: h,
        crop_w: cw,
        crop_h: ch,
        crop_x: ((w - cw) / 2) & !1,
        crop_y: ((h - ch) / 2) & !1,
    }
}

impl FramePlan {
    /// Кадр меньше нужного по высоте — будет растянут.
    pub fn upscaled(&self, p: &RenderParams) -> bool {
        self.crop_h < p.upscale_warn_below
    }
}

/// Чем переводить HDR в SDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToneMapper {
    /// `zscale` + `tonemap` (CPU).
    Zscale,
    /// `libplacebo` (Vulkan; только если пробный запуск прошёл).
    Libplacebo,
    /// Нечем: HDR идёт без тонмаппинга (бледная картинка), предупреждение в отчёте.
    Unavailable,
}

/// Что есть в сборке ffmpeg.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FilterCaps {
    pub zscale: bool,
    pub tonemap: bool,
    /// `libplacebo` есть и пробный запуск прошёл.
    pub libplacebo: bool,
}

impl FilterCaps {
    pub fn tone_mapper(self) -> ToneMapper {
        if self.zscale && self.tonemap {
            ToneMapper::Zscale
        } else if self.libplacebo {
            ToneMapper::Libplacebo
        } else {
            ToneMapper::Unavailable
        }
    }

    /// Разбор `ffmpeg -hide_banner -filters`: имя фильтра — второе слово строки.
    pub fn from_filters_list(text: &str) -> Self {
        let has = |name: &str| {
            text.lines()
                .any(|l| l.split_whitespace().nth(1) == Some(name))
        };
        Self {
            zscale: has("zscale"),
            tonemap: has("tonemap"),
            libplacebo: false,
        }
    }
}

/// Тонмаппинг HDR → SDR BT.709 или `None` для SDR.
fn tonemap_chain(src: &SourceInfo, mapper: ToneMapper, p: &RenderParams) -> Option<String> {
    let color = src.color.as_ref()?;
    let hdr = color.hdr?;
    let tin = match hdr {
        Hdr::Pq => "smpte2084",
        Hdr::Hlg => "arib-std-b67",
    };
    let pin = color.primaries.as_deref().unwrap_or("bt2020");
    let min = color.space.as_deref().unwrap_or("bt2020nc");
    let rin = match color.range {
        Some(crate::pipeline::probe::ColorRange::Pc) => "pc",
        _ => "tv",
    };
    let h = &p.hdr;
    match mapper {
        ToneMapper::Zscale => {
            let param = h.param.map(|v| format!(":param={v}")).unwrap_or_default();
            Some(format!(
                "zscale=tin={tin}:pin={pin}:min={min}:rin={rin}:t=linear:npl={npl},\
                 format=gbrpf32le,zscale=p=bt709,tonemap={op}:desat={desat}{param},\
                 zscale=t=bt709:m=bt709:r=tv,format=yuv420p10le,",
                npl = h.npl,
                op = h.operator,
                desat = h.desat,
            ))
        }
        ToneMapper::Libplacebo => Some(
            "libplacebo=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv:\
             tonemapping=auto:format=yuv420p10le,"
                .into(),
        ),
        ToneMapper::Unavailable => None,
    }
}

/// Матрица входа для `scale`: метка исходника; без метки — как плееры: BT.709 для HD,
/// BT.601 для SD (иначе swscale считает любой кадр без метки BT.601 и сдвигает цвета HD).
fn input_matrix(src: &SourceInfo) -> &'static str {
    let tagged = src
        .color
        .as_ref()
        .and_then(|c| c.space.as_deref())
        .is_some_and(|s| s != "gbr");
    if tagged {
        "auto"
    } else if src.display_height.min(src.display_width) >= 720 {
        "bt709"
    } else {
        "bt601"
    }
}

/// Входы графа видео.
pub struct VideoGraphIn<'a> {
    pub src: &'a SourceInfo,
    pub frame: FramePlan,
    pub rate: Rate,
    pub mapper: ToneMapper,
    pub ass: &'a Path,
    pub fonts_dir: &'a Path,
}

/// Граф видео `[0:v]…[v]`. Возвращает и признак «HDR переведён в SDR».
pub fn video_graph(g: &VideoGraphIn<'_>, p: &RenderParams) -> (String, bool) {
    let f = g.frame;
    let mut s = String::from("[0:v]");
    if let Some((w, h)) = f.square {
        s.push_str(&format!("scale={w}:{h}:flags={},setsar=1,", p.scaler));
    }
    s.push_str(&format!(
        "crop={}:{}:{}:{},",
        f.crop_w, f.crop_h, f.crop_x, f.crop_y
    ));
    let tone = tonemap_chain(g.src, g.mapper, p);
    let tonemapped = tone.is_some();
    let in_matrix = if tonemapped {
        "bt709"
    } else {
        input_matrix(g.src)
    };
    if let Some(t) = tone {
        s.push_str(&t);
    }
    s.push_str(&format!(
        "scale={}:{}:flags={}:in_color_matrix={in_matrix}:out_color_matrix=bt709:out_range=tv,\
         setsar=1,fps={},format=yuv420p,{BT709_TAGS},{}[v]",
        p.width,
        p.height,
        p.scaler,
        g.rate,
        subtitles_filter(g.ass, g.fonts_dir)
    ));
    (s, tonemapped)
}

/// Граф звука `[0:a:N]…[a]`. `loudnorm` — готовый фильтр громкости или `None`.
pub fn audio_graph(stream: u32, len: f64, loudnorm: Option<&str>, p: &RenderParams) -> String {
    let mut s = format!("[0:a:{stream}]{}", audio_prefix());
    if let Some(l) = loudnorm {
        s.push(',');
        s.push_str(l);
    }
    let out_st = (len - p.fade_out_sec).max(0.0);
    s.push_str(&format!(
        ",aresample={},afade=t=in:st=0:d={},afade=t=out:st={out_st:.3}:d={},apad[a]",
        p.audio_rate, p.fade_in_sec, p.fade_out_sec
    ));
    s
}

/// Начало цепочки звука — одинаковое в замере и в основном проходе, чтобы `loudnorm`
/// видел тот же сигнал. `async` + `first_pts=0` заполняют тишиной начало дорожки, которая
/// стартует позже видео (как в этапе `audio`), `aformat` сводит в стерео (моно — копия в
/// оба канала, больше двух — даунмикс).
pub fn audio_prefix() -> &'static str {
    "aresample=async=1:first_pts=0,aformat=channel_layouts=stereo"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::probe::{ColorInfo, ColorRange};
    use std::path::PathBuf;

    pub(crate) fn src(w: u32, h: u32) -> SourceInfo {
        SourceInfo {
            duration_sec: 600.0,
            width: w,
            height: h,
            fps: 25.0,
            rotation: 0,
            display_width: w,
            display_height: h,
            video_codec: "h264".into(),
            pix_fmt: Some("yuv420p".into()),
            bitrate: None,
            size_bytes: 1,
            has_audio: true,
            audio: None,
            start_time: Some(0.0),
            color: Some(ColorInfo {
                space: Some("bt709".into()),
                primaries: Some("bt709".into()),
                transfer: Some("bt709".into()),
                range: Some(ColorRange::Tv),
                hdr: None,
            }),
            sar: Some("1:1".into()),
            frame_rate: Some("25/1".into()),
            avg_frame_rate: Some("25/1".into()),
        }
    }

    fn crop(s: &SourceInfo) -> (u32, u32, u32, u32) {
        let f = plan_frame(s, &CropPlan::Center);
        (f.crop_w, f.crop_h, f.crop_x, f.crop_y)
    }

    #[test]
    fn crop_by_aspect() {
        // 16:9
        assert_eq!(crop(&src(1920, 1080)), (606, 1080, 656, 0));
        assert_eq!(crop(&src(1280, 720)), (404, 720, 438, 0));
        assert_eq!(crop(&src(3840, 2160)), (1214, 2160, 1312, 0));
        // 4:3
        assert_eq!(crop(&src(1440, 1080)), (606, 1080, 416, 0));
        // 9:16 — весь кадр
        assert_eq!(crop(&src(1080, 1920)), (1080, 1920, 0, 0));
        // 1:1 — во всю ширину
        assert_eq!(crop(&src(1080, 1080)), (606, 1080, 236, 0));
        // Уже, чем 9:16 (9:21): во всю ширину, по центру по высоте.
        assert_eq!(crop(&src(1080, 2520)), (1080, 1920, 0, 300));
        // Нечётные размеры.
        let (w, h, x, y) = crop(&src(1281, 721));
        assert!(w % 2 == 0 && h % 2 == 0 && x % 2 == 0 && y % 2 == 0);
        assert!(x + w <= 1281 && y + h <= 721);
    }

    #[test]
    fn crop_rotated_phone() {
        // Записано 1920×1080 с поворотом 90° → на экране 1080×1920.
        let mut s = src(1920, 1080);
        s.rotation = 90;
        s.display_width = 1080;
        s.display_height = 1920;
        assert_eq!(crop(&s), (1080, 1920, 0, 0));
        assert_eq!(plan_frame(&s, &CropPlan::Center).square, None);
    }

    #[test]
    fn non_square_pixels() {
        // PAL 16:9 анаморф: 720×576, SAR 64:45 → 1024×576.
        let mut s = src(720, 576);
        s.sar = Some("64:45".into());
        let f = plan_frame(&s, &CropPlan::Center);
        assert_eq!(f.square, Some((1024, 576)));
        assert_eq!((f.crop_w, f.crop_h, f.crop_x), (324, 576, 350));
        // После поворота на 90° SAR переворачивается: 576×720 с SAR 45:64 → 404×720.
        let mut r = s.clone();
        r.rotation = 270;
        r.display_width = 576;
        r.display_height = 720;
        let f = plan_frame(&r, &CropPlan::Center);
        assert_eq!(f.square, Some((404, 720)));
        assert_eq!((f.crop_w, f.crop_h), (404, 718));
        let p = RenderParams::default();
        assert!(f.upscaled(&p));
        assert!(!plan_frame(&src(1920, 1080), &CropPlan::Center).upscaled(&p));
        assert!(plan_frame(&src(1280, 720), &CropPlan::Center).upscaled(&p));
    }

    fn rate_of(r: &str, avg: &str) -> RatePlan {
        let mut s = src(1920, 1080);
        s.frame_rate = Some(r.into());
        s.avg_frame_rate = Some(avg.into());
        target_rate(&s, &RenderParams::default())
    }

    #[test]
    fn rates() {
        for (r, want) in [
            ("24000/1001", Rate::new(24000, 1001)),
            ("24/1", Rate::new(24, 1)),
            ("25/1", Rate::new(25, 1)),
            ("30000/1001", Rate::new(30000, 1001)),
            ("30/1", Rate::new(30, 1)),
            ("50/1", Rate::new(50, 1)),
            ("60000/1001", Rate::new(60000, 1001)),
            ("60/1", Rate::new(60, 1)),
        ] {
            let p = rate_of(r, r);
            assert_eq!(p.rate, want, "{r}");
            assert!(!p.vfr && !p.reduced && !p.raised);
        }
        // Выше 60 → 60.
        let p = rate_of("120/1", "120/1");
        assert_eq!(p.rate, Rate::new(60, 1));
        assert!(p.reduced);
        assert_eq!(rate_of("240/1", "240/1").rate, Rate::new(60, 1));
        // Телефон с переменной частотой: r 90000/1, avg 29.87 → 29,97.
        let p = rate_of("90000/1", "2987/100");
        assert!(p.vfr);
        assert_eq!(p.rate, Rate::new(30000, 1001));
        // Запись экрана: r 30, avg 27,3 → r стандартная → 30.
        let p = rate_of("30/1", "273/10");
        assert!(p.vfr);
        assert_eq!(p.rate, Rate::new(30, 1));
        // Ниже минимума платформ: 15 → 30, 12,5 → 25.
        let p = rate_of("15/1", "15/1");
        assert!(p.raised);
        assert_eq!(p.rate, Rate::new(30, 1));
        assert_eq!(rate_of("25/2", "25/2").rate, Rate::new(25, 1));
        assert_eq!(rate_of("10/1", "10/1").rate, Rate::new(30, 1));
        // Без дробей в source.json (старые задачи) — по fps.
        let mut s = src(1920, 1080);
        s.frame_rate = None;
        s.avg_frame_rate = None;
        s.fps = 29.97002997;
        assert_eq!(
            target_rate(&s, &RenderParams::default()).rate,
            Rate::new(30000, 1001)
        );
        assert_eq!(Rate::new(30000, 1001).to_string(), "30000/1001");
    }

    fn graph(s: &SourceInfo, mapper: ToneMapper) -> (String, bool) {
        let p = RenderParams::default();
        let frame = plan_frame(s, &CropPlan::Center);
        let rate = target_rate(s, &p).rate;
        video_graph(
            &VideoGraphIn {
                src: s,
                frame,
                rate,
                mapper,
                ass: &PathBuf::from(r"C:\Users\Иван Петров\John's jobs\x\subs\c01.ass"),
                fonts_dir: &PathBuf::from(r"C:\Program Files\Reels Maker\fonts"),
            },
            &p,
        )
    }

    #[test]
    fn video_graph_sdr_1080p() {
        let (g, tm) = graph(&src(1920, 1080), ToneMapper::Zscale);
        assert!(!tm);
        assert_eq!(
            g,
            "[0:v]crop=606:1080:656:0,scale=1080:1920:flags=lanczos:in_color_matrix=auto:\
             out_color_matrix=bt709:out_range=tv,setsar=1,fps=25/1,format=yuv420p,\
             setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv,\
             subtitles=filename=C\\\\:/Users/Иван Петров/John\\\\\\'s jobs/x/subs/c01.ass:\
             fontsdir=C\\\\:/Program Files/Reels Maker/fonts[v]"
        );
    }

    #[test]
    fn video_graph_untagged_sd_and_hd() {
        let mut s = src(1920, 1080);
        s.color = None;
        assert!(
            graph(&s, ToneMapper::Zscale)
                .0
                .contains("in_color_matrix=bt709")
        );
        let mut sd = src(640, 480);
        sd.color.as_mut().unwrap().space = None;
        assert!(
            graph(&sd, ToneMapper::Zscale)
                .0
                .contains("in_color_matrix=bt601")
        );
    }

    #[test]
    fn video_graph_120fps_and_sar() {
        let mut s = src(1920, 1080);
        s.frame_rate = Some("120/1".into());
        s.avg_frame_rate = Some("120/1".into());
        assert!(graph(&s, ToneMapper::Zscale).0.contains(",fps=60/1,"));
        let mut a = src(720, 576);
        a.sar = Some("64:45".into());
        assert!(
            graph(&a, ToneMapper::Zscale)
                .0
                .starts_with("[0:v]scale=1024:576:flags=lanczos,setsar=1,crop=324:576:350:0,")
        );
    }

    #[test]
    fn video_graph_hdr() {
        let mut s = src(3840, 2160);
        s.color = Some(ColorInfo {
            space: Some("bt2020nc".into()),
            primaries: Some("bt2020".into()),
            transfer: Some("smpte2084".into()),
            range: Some(ColorRange::Tv),
            hdr: Some(Hdr::Pq),
        });
        let (g, tm) = graph(&s, ToneMapper::Zscale);
        assert!(tm);
        assert!(
            g.starts_with(
                "[0:v]crop=1214:2160:1312:0,zscale=tin=smpte2084:pin=bt2020:min=bt2020nc:\
                 rin=tv:t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,tonemap=mobius:desat=0,\
                 zscale=t=bt709:m=bt709:r=tv,format=yuv420p10le,scale=1080:1920:flags=lanczos:\
                 in_color_matrix=bt709:"
            ),
            "{g}"
        );
        // HLG без меток первичных цветов и матрицы — значения по умолчанию BT.2020.
        s.color = Some(ColorInfo {
            space: None,
            primaries: None,
            transfer: Some("arib-std-b67".into()),
            range: None,
            hdr: Some(Hdr::Hlg),
        });
        assert!(
            graph(&s, ToneMapper::Zscale)
                .0
                .contains("zscale=tin=arib-std-b67:pin=bt2020:min=bt2020nc:rin=tv:")
        );
        let (g, tm) = graph(&s, ToneMapper::Libplacebo);
        assert!(tm && g.contains(",libplacebo=colorspace=bt709:"));
        let (g, tm) = graph(&s, ToneMapper::Unavailable);
        assert!(!tm && !g.contains("zscale") && !g.contains("tonemap"));
        // Тонмаппинга для SDR нет.
        assert!(
            !graph(&src(3840, 2160), ToneMapper::Zscale)
                .0
                .contains("tonemap")
        );
    }

    #[test]
    fn audio_graphs() {
        let p = RenderParams::default();
        assert_eq!(
            audio_graph(1, 22.5, Some("loudnorm=X"), &p),
            "[0:a:1]aresample=async=1:first_pts=0,aformat=channel_layouts=stereo,loudnorm=X,\
             aresample=48000,afade=t=in:st=0:d=0.03,afade=t=out:st=22.400:d=0.1,apad[a]"
        );
        assert!(!audio_graph(0, 20.0, None, &p).contains("loudnorm"));
    }

    #[test]
    fn filters_list() {
        let text = " TS colorspace        V->V       Convert\n .S zscale            V->V       Apply\n \
                    .S tonemap           V->V       Conv\n .. libplacebo        N->V       GPU\n";
        let c = FilterCaps::from_filters_list(text);
        assert!(c.zscale && c.tonemap && !c.libplacebo);
        assert_eq!(c.tone_mapper(), ToneMapper::Zscale);
        let none = FilterCaps::from_filters_list(" .. tonemap_opencl V->V x\n");
        assert_eq!(none.tone_mapper(), ToneMapper::Unavailable);
        let lp = FilterCaps {
            libplacebo: true,
            ..FilterCaps::default()
        };
        assert_eq!(lp.tone_mapper(), ToneMapper::Libplacebo);
    }
}
