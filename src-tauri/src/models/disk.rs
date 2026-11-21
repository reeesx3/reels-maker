//! Свободное место на диске.

use std::path::Path;

/// Свободно байт для текущего пользователя на томе, где лежит `path` (или ближайший
/// существующий родитель). `None` — не удалось узнать (тогда проверку пропускаем).
#[cfg(windows)]
pub fn free_bytes(path: &Path) -> Option<u64> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::HSTRING;

    let existing = path.ancestors().find(|p| p.exists())?;
    let wide = HSTRING::from(existing.as_os_str());
    let mut free = 0u64;
    // SAFETY: указатель на u64 живёт до конца вызова, остальные выходы не нужны.
    unsafe { GetDiskFreeSpaceExW(&wide, Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(not(windows))]
pub fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Как назвать диск в сообщении: `C:` или корень пути.
pub fn drive_label(path: &Path) -> String {
    use std::path::Component;
    match path.components().next() {
        Some(Component::Prefix(p)) => p.as_os_str().to_string_lossy().into_owned(),
        _ => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(drive_label(Path::new(r"C:\Users\Иван\AppData")), "C:");
        assert_eq!(drive_label(Path::new(r"D:\x")), "D:");
    }

    #[test]
    fn free_space_of_temp_dir() {
        let free = free_bytes(&std::env::temp_dir().join("нет такой папки")).unwrap();
        assert!(free > 0);
    }
}
