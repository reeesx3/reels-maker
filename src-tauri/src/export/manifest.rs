//! `export.json` в папке задачи: куда и какие ролики скопированы. Пишет только экспорт
//! (атомарно). Не выход этапа: при перезапуске конвейера не удаляется — по нему повторный
//! экспорт находит свою папку и свои файлы.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::jobs::fsio::write_atomic;

pub const EXPORT_FILE: &str = "export.json";
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportErrorCode {
    DiskFull,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportError {
    /// По-русски, для пользователя.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ExportErrorCode>,
}

/// Скопированный ролик.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportFile {
    pub clip_id: String,
    /// Абсолютный путь копии.
    pub path: String,
    pub size_bytes: u64,
    pub mtime_ms: u64,
    /// `rev` скопированного ролика (этап 9; нет — 0): копия устарела, если ролик новее.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: u32,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// `export.json` = `ExportInfo` в IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportInfo {
    pub schema_version: u32,
    /// Абсолютный путь папки с роликами (`out/` задачи, если папки пользователя недоступны).
    pub dir: String,
    /// Мс Unix-времени.
    pub at: u64,
    pub files: Vec<ExportFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ExportError>,
}

pub fn read(job_dir: &Path) -> Option<ExportInfo> {
    let text = std::fs::read_to_string(job_dir.join(EXPORT_FILE)).ok()?;
    serde_json::from_str::<ExportInfo>(&text)
        .ok()
        .filter(|i| i.schema_version == SCHEMA_VERSION)
}

pub fn write(job_dir: &Path, info: &ExportInfo) -> std::io::Result<()> {
    let json = serde_json::to_vec_pretty(info).map_err(std::io::Error::other)?;
    write_atomic(&job_dir.join(EXPORT_FILE), &json, ".tmp")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn shape_and_roundtrip() {
        let tmp = TempDir::new("export-manifest");
        assert_eq!(read(tmp.path()), None);
        let info = ExportInfo {
            schema_version: SCHEMA_VERSION,
            dir: "C:\\Видео\\Reels Maker\\x".into(),
            at: 5,
            files: vec![ExportFile {
                clip_id: "c01".into(),
                path: "C:\\Видео\\Reels Maker\\x\\01 — a.mp4".into(),
                size_bytes: 10,
                mtime_ms: 20,
                rev: 0,
            }],
            error: Some(ExportError {
                message: "нет места".into(),
                code: Some(ExportErrorCode::DiskFull),
            }),
        };
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["schemaVersion"], 1);
        assert_eq!(v["files"][0]["clipId"], "c01");
        assert_eq!(v["files"][0]["sizeBytes"], 10);
        assert_eq!(v["error"]["code"], "disk_full");
        write(tmp.path(), &info).unwrap();
        assert_eq!(read(tmp.path()), Some(info));
    }
}
