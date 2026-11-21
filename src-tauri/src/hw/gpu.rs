//! Видеоадаптеры через DXGI и наличие Vulkan-загрузчика.
//!
//! WMI (`Win32_VideoController.AdapterRAM`) не используем: это 32-битное поле, и всё, что
//! больше 4 ГБ, в нём обрезано. DXGI отдаёт честные 64-битные размеры.
//!
//! «Встроенная» определяется по D3D12 `UMA` (общая с CPU память), а не по объёму VRAM:
//! встроенным GPU AMD/Intel BIOS может выделить несколько ГБ «выделенной» памяти, и по
//! одному объёму их не отличить от дискретных.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl Vendor {
    pub fn from_pci_id(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    pub vendor: Vendor,
    pub dedicated_vram_mb: u64,
    pub integrated: bool,
    /// Версия пользовательского драйвера (UMD), например `"32.0.15.6094"`.
    pub driver_version: Option<String>,
    /// PCI vendor ID (`0x10DE` — NVIDIA) и device ID: по ним адаптер DXGI сопоставляется
    /// с устройством Vulkan.
    #[serde(default)]
    pub pci_vendor_id: u32,
    #[serde(default)]
    pub pci_device_id: u32,
    /// LUID адаптера (16 hex-цифр). Совпадает с `deviceLUID` в Vulkan и различает даже две
    /// одинаковые карты. `None` — не удалось получить.
    #[serde(default)]
    pub luid: Option<String>,
}

/// LUID как 16 hex-цифр: старшая часть, затем младшая. Так же собирается LUID из
/// байтов Vulkan ([`luid_from_bytes`]).
pub fn format_luid(high: i32, low: u32) -> String {
    format!("{:08x}{:08x}", high as u32, low)
}

/// `deviceLUID` из Vulkan — 8 байт структуры `LUID` (LowPart, затем HighPart, little-endian).
pub fn luid_from_bytes(b: [u8; 8]) -> String {
    let low = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let high = i32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    format_luid(high, low)
}

/// Версия драйвера из `CheckInterfaceSupport`: четыре 16-битных числа.
pub fn format_driver_version(v: i64) -> String {
    let v = v as u64;
    format!(
        "{}.{}.{}.{}",
        (v >> 48) & 0xFFFF,
        (v >> 32) & 0xFFFF,
        (v >> 16) & 0xFFFF,
        v & 0xFFFF
    )
}

/// Если D3D12-устройство создать не удалось, признак «встроенная» угадываем по объёму VRAM.
const INTEGRATED_FALLBACK_VRAM_MB: u64 = 512;

#[cfg(windows)]
pub fn enumerate() -> Result<Vec<GpuInfo>, String> {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_FEATURE_ARCHITECTURE, D3D12_FEATURE_DATA_ARCHITECTURE, D3D12CreateDevice,
        ID3D12Device,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIDevice,
        IDXGIFactory1,
    };
    use windows::core::Interface;

    const MICROSOFT_VENDOR_ID: u32 = 0x1414; // Basic Render Driver, WARP и т. п.

    // SAFETY: обычные COM-вызовы DXGI/D3D12; все указатели живут до конца вызова.
    unsafe {
        let factory: IDXGIFactory1 =
            CreateDXGIFactory1().map_err(|e| format!("CreateDXGIFactory1: {e}"))?;
        let mut gpus = Vec::new();
        for i in 0.. {
            let adapter = match factory.EnumAdapters1(i) {
                Ok(a) => a,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(format!("EnumAdapters1({i}): {e}")),
            };
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };
            if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0
                || desc.VendorId == MICROSOFT_VENDOR_ID
            {
                continue;
            }
            let len = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..len])
                .trim()
                .to_owned();
            let vendor = Vendor::from_pci_id(desc.VendorId);
            let dedicated_vram_mb = desc.DedicatedVideoMemory as u64 / (1024 * 1024);
            let driver_version = adapter
                .CheckInterfaceSupport(&IDXGIDevice::IID)
                .ok()
                .map(format_driver_version);

            let mut device: Option<ID3D12Device> = None;
            let uma = match D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) {
                Ok(()) => device.and_then(|dev| {
                    let mut arch = D3D12_FEATURE_DATA_ARCHITECTURE::default();
                    dev.CheckFeatureSupport(
                        D3D12_FEATURE_ARCHITECTURE,
                        (&mut arch as *mut D3D12_FEATURE_DATA_ARCHITECTURE).cast(),
                        size_of::<D3D12_FEATURE_DATA_ARCHITECTURE>() as u32,
                    )
                    .ok()
                    .map(|()| arch.UMA.as_bool())
                }),
                Err(_) => None,
            };
            let integrated = match uma {
                Some(uma) => uma,
                // Не D3D12-адаптер неизвестного производителя — скорее всего виртуальный
                // дисплей (например, драйвер беспроводного экрана). Это не GPU.
                None if vendor == Vendor::Other => continue,
                None => dedicated_vram_mb < INTEGRATED_FALLBACK_VRAM_MB,
            };

            gpus.push(GpuInfo {
                name,
                vendor,
                dedicated_vram_mb,
                integrated,
                driver_version,
                pci_vendor_id: desc.VendorId,
                pci_device_id: desc.DeviceId,
                luid: Some(format_luid(
                    desc.AdapterLuid.HighPart,
                    desc.AdapterLuid.LowPart,
                )),
            });
        }
        Ok(gpus)
    }
}

#[cfg(not(windows))]
pub fn enumerate() -> Result<Vec<GpuInfo>, String> {
    Ok(Vec::new())
}

/// Загружается ли `vulkan-1.dll` (Vulkan-загрузчик ставит видеодрайвер). Проверяет только
/// наличие загрузчика; работает ли whisper на GPU, выясняется на этапе 3.
#[cfg(windows)]
pub fn vulkan_loader_available() -> bool {
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows::core::w;

    // Только из System32: не подхватываем случайную vulkan-1.dll из текущей папки.
    // SAFETY: загрузка и сразу выгрузка системной DLL по константному имени.
    unsafe {
        match LoadLibraryExW(w!("vulkan-1.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
            Ok(module) => {
                let _ = FreeLibrary(module);
                true
            }
            Err(_) => false,
        }
    }
}

#[cfg(not(windows))]
pub fn vulkan_loader_available() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_ids() {
        assert_eq!(Vendor::from_pci_id(0x10DE), Vendor::Nvidia);
        assert_eq!(Vendor::from_pci_id(0x1002), Vendor::Amd);
        assert_eq!(Vendor::from_pci_id(0x8086), Vendor::Intel);
        assert_eq!(Vendor::from_pci_id(0x1234), Vendor::Other);
    }

    #[test]
    fn driver_version_format() {
        let v: i64 = (32 << 48) | (15 << 16) | 6094;
        assert_eq!(format_driver_version(v), "32.0.15.6094");
    }

    #[test]
    fn luid_formats_match() {
        assert_eq!(format_luid(0, 0x0001_2345), "0000000000012345");
        assert_eq!(
            luid_from_bytes([0x45, 0x23, 0x01, 0x00, 0x01, 0, 0, 0]),
            "0000000100012345"
        );
    }

    #[test]
    fn vendor_serializes_lowercase() {
        assert_eq!(
            serde_json::to_string(&Vendor::Nvidia).unwrap(),
            "\"nvidia\""
        );
    }

    /// На машине разработчика: DXGI отвечает и не отдаёт программный адаптер.
    #[test]
    #[cfg(windows)]
    fn enumerate_skips_software_adapter() {
        let gpus = enumerate().unwrap();
        assert!(gpus.iter().all(|g| !g.name.contains("Basic Render")));
    }
}
