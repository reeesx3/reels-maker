//! Почему выбрана модель распознавания (показывается в мастере и настройках).

use super::Lang;

/// Гигабайты: `7,6 ГБ` / `7.6 GB`, от 10 — без дробной части.
pub fn gb(l: Lang, mb: u64) -> String {
    let v = mb as f64 / 1024.0;
    let num = if v >= 10.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    };
    match l {
        Lang::Ru => format!("{} ГБ", num.replace('.', ",")),
        Lang::En => format!("{num} GB"),
    }
}

pub fn no_discrete_gpu(l: Lang) -> String {
    super::tr(l, "нет дискретной GPU", "no discrete GPU")
}

pub fn no_vulkan(l: Lang) -> String {
    super::tr(l, "нет Vulkan-драйвера", "no Vulkan driver")
}

pub fn vram_low(l: Lang, gpu: &str, have: &str, need: &str) -> String {
    match l {
        Lang::Ru => format!("у {gpu} {have} видеопамяти, нужно ≥ {need}"),
        Lang::En => format!("{gpu} has {have} of video memory, needs ≥ {need}"),
    }
}

pub fn discrete_ok(l: Lang, gpu: &str, vram: &str) -> String {
    match l {
        Lang::Ru => format!("дискретная GPU {gpu} с Vulkan, {vram} видеопамяти"),
        Lang::En => format!("discrete GPU {gpu} with Vulkan, {vram} of video memory"),
    }
}

pub fn ram_low(l: Lang, have: &str, need: &str) -> String {
    match l {
        Lang::Ru => format!("RAM {have}, нужно ≥ {need}"),
        Lang::En => format!("RAM {have}, needs ≥ {need}"),
    }
}

pub fn ram_ok(_l: Lang, have: &str) -> String {
    format!("RAM {have}")
}

pub fn cores_low(l: Lang, have: usize, need: usize) -> String {
    match l {
        Lang::Ru => format!("{have} физ. ядер CPU, нужно ≥ {need}"),
        Lang::En => format!("{have} physical CPU cores, needs ≥ {need}"),
    }
}

pub fn cores_ok(l: Lang, have: usize) -> String {
    match l {
        Lang::Ru => format!("{have} физ. ядер CPU"),
        Lang::En => format!("{have} physical CPU cores"),
    }
}

pub fn lightest(l: Lang, model: &str) -> String {
    match l {
        Lang::Ru => format!("Выбрана {model} — самая лёгкая модель"),
        Lang::En => format!("{model} chosen — the lightest model"),
    }
}

pub fn not_model(l: Lang, model: &str, why: &str) -> String {
    match l {
        Lang::Ru => format!("Не {model}: {why}"),
        Lang::En => format!("Not {model}: {why}"),
    }
}
