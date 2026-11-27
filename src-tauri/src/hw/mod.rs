//! Сведения о железе: CPU, RAM, GPU, Vulkan, версии ffmpeg/whisper, рабочие энкодеры
//! и рекомендуемая модель whisper.
//!
//! Полное определение занимает секунды (пробное кодирование энкодерами), поэтому:
//! - при старте приложения оно запускается в фоне ([`HwService::get`] из `setup`);
//! - результат кэшируется в `<appData>/hw.json`;
//! - ключ кэша — версия приложения + версии ffmpeg/whisper + GPU с версиями драйверов.
//!   Совпал ключ — энкодеры заново не проверяются. Быстрые части (RAM, GPU, версии)
//!   считаются при каждом запуске, из них и строится ключ.
//!
//! Отладка: `REELS_HW_FORCE_CPU=1` (только debug-сборка) — GPU и Vulkan считаются
//! недоступными, аппаратные энкодеры не проверяются, кэш не читается и не пишется.

pub mod encoders;
pub mod gpu;
pub mod model;
pub mod tools;
pub mod vulkan;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::sidecar::Sidecars;
use encoders::EncoderProbe;
use gpu::GpuInfo;
use tools::{FfmpegInfo, WhisperInfo};
use vulkan::VulkanDevice;

pub const FORCE_CPU_ENV: &str = "REELS_HW_FORCE_CPU";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfo {
    pub name: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HwInfo {
    /// `std::env::consts::OS`, например `"windows"`.
    pub os: String,
    /// Номер сборки Windows, например `"26100"`.
    pub os_version: String,
    /// `std::env::consts::ARCH`, например `"x86_64"`.
    pub arch: String,
    pub cpu: CpuInfo,
    pub ram_total_mb: u64,
    pub ram_available_mb: u64,
    pub gpus: Vec<GpuInfo>,
    /// Загружается ли `vulkan-1.dll`.
    pub vulkan_available: bool,
    /// Устройства Vulkan в порядке `vkEnumeratePhysicalDevices` (кэшируются вместе с
    /// энкодерами).
    #[serde(default)]
    pub vulkan_devices: Vec<VulkanDevice>,
    pub ffmpeg: FfmpegInfo,
    pub whisper: WhisperInfo,
    /// Результаты пробного кодирования в порядке проверки.
    pub encoders: Vec<EncoderProbe>,
    /// Первый рабочий энкодер по порядку nvenc → qsv → amf → libx264.
    pub best_encoder: Option<String>,
    pub recommended_model: String,
    pub model_reason: String,
    /// Когда проверялись энкодеры, мс с 1970-01-01 UTC.
    pub detected_at: u64,
    /// Энкодеры взяты из `hw.json`, а не проверены сейчас.
    pub from_cache: bool,
    /// Включён `REELS_HW_FORCE_CPU` (только debug).
    pub forced_cpu: bool,
}

/// Включён ли режим «как будто нет GPU». В release-сборке всегда `false`.
pub fn force_cpu() -> bool {
    cfg!(debug_assertions) && std::env::var(FORCE_CPU_ENV).is_ok_and(|v| v.trim() == "1")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn system_info() -> (String, CpuInfo, u64, u64) {
    use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

    let sys = System::new_with_specifics(
        RefreshKind::nothing()
            .with_memory(MemoryRefreshKind::nothing().with_ram())
            .with_cpu(CpuRefreshKind::nothing()),
    );
    let (cpu, total, available) = match &sys {
        Ok(sys) => (
            CpuInfo {
                name: sys
                    .cpus()
                    .first()
                    .map(|c| c.brand().trim().to_owned())
                    .unwrap_or_default(),
                physical_cores: System::physical_core_count().unwrap_or(0),
                logical_cores: sys.cpus().len(),
            },
            sys.total_memory() / (1024 * 1024),
            sys.available_memory() / (1024 * 1024),
        ),
        Err(_) => (CpuInfo::default(), 0, 0),
    };
    let os_version = System::kernel_version().unwrap_or_default();
    (os_version, cpu, total, available)
}

/// Быстрая часть: всё, кроме проверки энкодеров. Доли секунды.
async fn detect_quick(sidecars: &Sidecars, forced_cpu: bool) -> HwInfo {
    let sys = tauri::async_runtime::spawn_blocking(system_info);
    let gpus = tauri::async_runtime::spawn_blocking(move || {
        if forced_cpu {
            (Vec::new(), false)
        } else {
            let gpus = gpu::enumerate().unwrap_or_else(|e| {
                eprintln!("[hw] DXGI: {e}");
                Vec::new()
            });
            (gpus, gpu::vulkan_loader_available())
        }
    });
    let (ffmpeg, whisper) =
        tokio::join!(tools::ffmpeg_info(sidecars), tools::whisper_info(sidecars));
    let (os_version, cpu, ram_total_mb, ram_available_mb) = sys.await.unwrap_or_default();
    let (gpus, vulkan_available) = gpus.await.unwrap_or_default();

    let (recommended_model, model_reason) = model::recommend(
        &model::ModelInput {
            gpus: &gpus,
            vulkan_available,
            ram_total_mb,
            physical_cores: cpu.physical_cores,
        },
        crate::i18n::Lang::En,
    );

    HwInfo {
        os: std::env::consts::OS.to_owned(),
        os_version,
        arch: std::env::consts::ARCH.to_owned(),
        cpu,
        ram_total_mb,
        ram_available_mb,
        gpus,
        vulkan_available,
        vulkan_devices: Vec::new(),
        ffmpeg,
        whisper,
        encoders: Vec::new(),
        best_encoder: None,
        recommended_model,
        model_reason,
        detected_at: 0,
        from_cache: false,
        forced_cpu,
    }
}

/// Версия формата `hw.json`: при добавлении кэшируемых полей увеличивается, чтобы
/// старый кэш без них не подхватился.
const CACHE_SCHEMA: u32 = 2;

/// Ключ кэша: при смене версии приложения, ffmpeg, whisper, набора GPU или драйверов
/// энкодеры (и перечень Vulkan-устройств) проверяются заново.
pub fn cache_key(app_version: &str, info: &HwInfo) -> String {
    let gpus: Vec<String> = info
        .gpus
        .iter()
        .map(|g| format!("{}@{}", g.name, g.driver_version.as_deref().unwrap_or("?")))
        .collect();
    format!(
        "v={CACHE_SCHEMA}|app={app_version}|ffmpeg={}|whisper={}|gpus={}",
        info.ffmpeg.version.as_deref().unwrap_or("-"),
        info.whisper.version.as_deref().unwrap_or("-"),
        gpus.join(";")
    )
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    key: String,
    info: HwInfo,
}

fn read_cache(path: &Path, key: &str) -> Option<HwInfo> {
    let text = std::fs::read_to_string(path).ok()?;
    let file: CacheFile = serde_json::from_str(&text).ok()?;
    (file.key == key).then_some(file.info)
}

fn write_cache(path: &Path, key: &str, info: &HwInfo) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = CacheFile {
        key: key.to_owned(),
        info: info.clone(),
    };
    let json = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    // Через временный файл: оборванная запись не оставит битый hw.json.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

/// Взять из кэша медленную часть (энкодеры), остальное — свежее.
fn merge_cached(mut fresh: HwInfo, cached: HwInfo) -> HwInfo {
    fresh.encoders = cached.encoders;
    fresh.vulkan_devices = cached.vulkan_devices;
    fresh.best_encoder = cached.best_encoder;
    fresh.detected_at = cached.detected_at;
    fresh.from_cache = true;
    fresh
}

pub async fn detect(
    sidecars: &Sidecars,
    cache_path: Option<&Path>,
    app_version: &str,
    refresh: bool,
) -> HwInfo {
    let forced_cpu = force_cpu();
    let mut info = detect_quick(sidecars, forced_cpu).await;
    let key = cache_key(app_version, &info);
    let cache_path = cache_path.filter(|_| !forced_cpu);

    if !refresh && let Some(cached) = cache_path.and_then(|p| read_cache(p, &key)) {
        return merge_cached(info, cached);
    }

    if info.ffmpeg.found {
        info.encoders = encoders::probe_all(sidecars, &info.gpus).await;
        info.best_encoder = encoders::best(&info.encoders);
    }
    if info.vulkan_available {
        info.vulkan_devices = tauri::async_runtime::spawn_blocking(vulkan::enumerate)
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
            .unwrap_or_else(|e| {
                eprintln!("[hw] Vulkan: {e}");
                Vec::new()
            });
    }
    info.detected_at = now_ms();

    // Без ffmpeg кэшировать нечего: после fetch-ffmpeg ключ всё равно сменится.
    if info.ffmpeg.found
        && let Some(path) = cache_path
        && let Err(e) = write_cache(path, &key, &info)
    {
        eprintln!("[hw] couldn't write {}: {e}", path.display());
    }
    info
}

/// Источник сведений о железе для этапов (тесты подставляют свой).
pub trait HwProvider: Send + Sync {
    /// Сведения о железе и ключ кэша для них.
    fn hw(&self) -> std::pin::Pin<Box<dyn Future<Output = (HwInfo, String)> + Send + '_>>;
}

impl HwProvider for HwService {
    fn hw(&self) -> std::pin::Pin<Box<dyn Future<Output = (HwInfo, String)> + Send + '_>> {
        Box::pin(async move {
            let info = self.get(false).await;
            let key = self.cache_key(&info);
            (info, key)
        })
    }
}

/// Состояние Tauri: последнее определение и замок, чтобы два вызова не проверяли
/// энкодеры одновременно (второй ждёт первого и получает его результат).
pub struct HwService {
    sidecars: Sidecars,
    cache_path: Option<PathBuf>,
    app_version: String,
    current: tokio::sync::Mutex<Option<HwInfo>>,
}

impl HwService {
    pub fn new(sidecars: Sidecars, cache_path: Option<PathBuf>, app_version: String) -> Self {
        Self {
            sidecars,
            cache_path,
            app_version,
            current: tokio::sync::Mutex::new(None),
        }
    }

    /// Ключ кэша для этого определения (по нему же — запись `whisper-gpu.json`).
    pub fn cache_key(&self, info: &HwInfo) -> String {
        cache_key(&self.app_version, info)
    }

    /// `refresh = false`: готовый результат (или дождаться идущего определения);
    /// `refresh = true`: проверить всё заново, мимо кэша.
    pub async fn get(&self, refresh: bool) -> HwInfo {
        let mut current = self.current.lock().await;
        if !refresh && let Some(info) = current.as_ref() {
            return info.clone();
        }
        let info = detect(
            &self.sidecars,
            self.cache_path.as_deref(),
            &self.app_version,
            refresh,
        )
        .await;
        *current = Some(info.clone());
        info
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::gpu::Vendor;
    use crate::test_util::TempDir;

    fn sample() -> HwInfo {
        HwInfo {
            os: "windows".into(),
            os_version: "26100".into(),
            arch: "x86_64".into(),
            cpu: CpuInfo {
                name: "CPU".into(),
                physical_cores: 8,
                logical_cores: 16,
            },
            ram_total_mb: 32_000,
            ram_available_mb: 20_000,
            gpus: vec![GpuInfo {
                name: "NVIDIA GeForce RTX 4060".into(),
                vendor: Vendor::Nvidia,
                dedicated_vram_mb: 8000,
                integrated: false,
                driver_version: Some("32.0.15.6094".into()),
                pci_vendor_id: 0x10DE,
                pci_device_id: 0x2882,
                luid: Some("000000000000f00d".into()),
            }],
            vulkan_available: true,
            vulkan_devices: vec![],
            ffmpeg: FfmpegInfo {
                found: true,
                version: Some("n8.1.3".into()),
                has_libass: true,
                has_libx264: true,
                error: None,
            },
            whisper: WhisperInfo {
                found: true,
                version: Some("v1.9.5".into()),
                error: None,
            },
            encoders: vec![],
            best_encoder: None,
            recommended_model: "large-v3-turbo-q5_0".into(),
            model_reason: String::new(),
            detected_at: 0,
            from_cache: false,
            forced_cpu: false,
        }
    }

    #[test]
    fn cache_key_tracks_versions_and_drivers() {
        let a = sample();
        let key = cache_key("0.1.0", &a);
        assert_eq!(
            key,
            "v=2|app=0.1.0|ffmpeg=n8.1.3|whisper=v1.9.5|gpus=NVIDIA GeForce RTX 4060@32.0.15.6094"
        );
        assert_ne!(key, cache_key("0.2.0", &a));
        let mut b = sample();
        b.gpus[0].driver_version = Some("32.0.15.7000".into());
        assert_ne!(key, cache_key("0.1.0", &b));
        let mut c = sample();
        c.ffmpeg.version = Some("n8.1.4".into());
        assert_ne!(key, cache_key("0.1.0", &c));
    }

    #[test]
    fn cache_roundtrip_and_key_mismatch() {
        let tmp = TempDir::new("hw-cache");
        let path = tmp.path().join("sub").join("hw.json");
        let mut info = sample();
        info.best_encoder = Some("h264_nvenc".into());
        info.detected_at = 123;
        write_cache(&path, "k1", &info).unwrap();
        assert_eq!(read_cache(&path, "k1"), Some(info.clone()));
        assert_eq!(read_cache(&path, "k2"), None);

        std::fs::write(&path, "{ broken").unwrap();
        assert_eq!(read_cache(&path, "k1"), None);
    }

    #[test]
    fn merge_keeps_fresh_ram_and_cached_encoders() {
        let mut cached = sample();
        cached.ram_available_mb = 1;
        cached.encoders = vec![EncoderProbe {
            name: "h264_nvenc".into(),
            ok: true,
            ms: 50,
            error: None,
        }];
        cached.best_encoder = Some("h264_nvenc".into());
        cached.detected_at = 42;
        cached.vulkan_devices = vec![VulkanDevice {
            index: 0,
            name: "NVIDIA".into(),
            vendor_id: 0x10DE,
            device_id: 1,
            kind: vulkan::VulkanDeviceType::Discrete,
            luid: None,
        }];
        let merged = merge_cached(sample(), cached);
        assert_eq!(merged.ram_available_mb, 20_000);
        assert_eq!(merged.best_encoder.as_deref(), Some("h264_nvenc"));
        assert_eq!(merged.detected_at, 42);
        assert_eq!(merged.vulkan_devices.len(), 1);
        assert!(merged.from_cache);
    }

    #[test]
    fn serializes_camel_case() {
        let json = serde_json::to_value(sample()).unwrap();
        for key in [
            "osVersion",
            "ramTotalMb",
            "vulkanAvailable",
            "bestEncoder",
            "recommendedModel",
            "fromCache",
        ] {
            assert!(json.get(key).is_some(), "нет {key}");
        }
        assert_eq!(json["gpus"][0]["dedicatedVramMb"], 8000);
        assert_eq!(json["cpu"]["physicalCores"], 8);
        assert_eq!(json["ffmpeg"]["hasLibass"], true);
    }

    /// Полное определение на машине разработчика с настоящим ffmpeg.
    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
    async fn real_detection() {
        let tmp = TempDir::new("hw-real");
        let cache = tmp.path().join("hw.json");
        let sidecars = crate::test_util::sidecars();
        let first = detect(&sidecars, Some(&cache), "test", false).await;
        println!("{}", serde_json::to_string_pretty(&first).unwrap());
        assert!(first.ffmpeg.found);
        assert!(!first.from_cache);
        assert!(first.encoders.iter().any(|e| e.name == "libx264" && e.ok));
        assert!(first.best_encoder.is_some());
        assert!(cache.is_file());

        let second = detect(&sidecars, Some(&cache), "test", false).await;
        assert!(second.from_cache);
        assert_eq!(second.best_encoder, first.best_encoder);
    }
}
