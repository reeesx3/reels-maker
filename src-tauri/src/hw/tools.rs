//! Версии и возможности внешних программ: ffmpeg и whisper-cli.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::sidecar::{RunOptions, Sidecar, Sidecars};

const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegInfo {
    /// Бинарник найден и `ffmpeg -version` отработал.
    pub found: bool,
    /// Например `"n8.1.3-39-g660b5aa7db-20261120"`.
    pub version: Option<String>,
    pub has_libass: bool,
    pub has_libx264: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhisperInfo {
    /// Бинарник найден и `whisper-cli --help` отработал без ошибок (в том числе про DLL).
    pub found: bool,
    /// Тег сборки из `version.txt` рядом с бинарником, например `"v1.9.5"`.
    pub version: Option<String>,
    pub error: Option<String>,
}

/// Разбор вывода `ffmpeg -version`: версия и флаги `configuration:`.
pub fn parse_ffmpeg_version(stdout: &str) -> (Option<String>, bool, bool) {
    let version = stdout.lines().next().and_then(|line| {
        line.strip_prefix("ffmpeg version ")
            .and_then(|rest| rest.split_whitespace().next())
            .map(str::to_owned)
    });
    let config = stdout
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("configuration:"))
        .unwrap_or("");
    let has = |flag: &str| config.split_whitespace().any(|f| f == flag);
    (version, has("--enable-libass"), has("--enable-libx264"))
}

/// Разбор `version.txt` от `scripts/build-whisper.ps1`: `"<тег> <коммит>"`.
pub fn parse_whisper_stamp(text: &str) -> Option<String> {
    text.split_whitespace().next().map(str::to_owned)
}

pub async fn ffmpeg_info(sidecars: &Sidecars) -> FfmpegInfo {
    let opts = RunOptions::with_timeout(VERSION_TIMEOUT);
    match sidecars
        .run(Sidecar::Ffmpeg, ["-hide_banner", "-version"], &opts)
        .await
    {
        Ok(out) if out.success() => {
            let (version, has_libass, has_libx264) = parse_ffmpeg_version(&out.stdout_text());
            FfmpegInfo {
                found: true,
                version,
                has_libass,
                has_libx264,
                error: None,
            }
        }
        Ok(out) => FfmpegInfo {
            error: Some(format!(
                "ffmpeg -version завершился с кодом {:?}: {}",
                out.status.code(),
                out.stderr_text().trim()
            )),
            ..Default::default()
        },
        Err(e) => FfmpegInfo {
            error: Some(e.to_string()),
            ..Default::default()
        },
    }
}

pub async fn whisper_info(sidecars: &Sidecars) -> WhisperInfo {
    let version = std::fs::read_to_string(sidecars.dir(Sidecar::WhisperCli).join("version.txt"))
        .ok()
        .and_then(|t| parse_whisper_stamp(&t));
    let opts = RunOptions::with_timeout(VERSION_TIMEOUT);
    match sidecars.run(Sidecar::WhisperCli, ["--help"], &opts).await {
        Ok(out) if out.success() => WhisperInfo {
            found: true,
            version,
            error: None,
        },
        Ok(out) => WhisperInfo {
            found: false,
            version,
            // Ненулевой код без вывода — типично для ненайденной DLL (0xC0000135).
            error: Some(format!(
                "whisper-cli --help завершился с кодом {}: {}",
                out.status
                    .code()
                    .map(|c| format!("{:#X}", c as u32))
                    .unwrap_or_else(|| "?".into()),
                out.stderr_text().lines().last().unwrap_or("").trim()
            )),
        },
        Err(e) => WhisperInfo {
            found: false,
            version,
            error: Some(e.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FFMPEG_VERSION: &str = "ffmpeg version n8.1.3-39-g660b5aa7db-20261120 Copyright (c) 2000-2026 the FFmpeg developers\n\
built with gcc 15.2.0 (crosstool-NG 1.28.0.21_3c5cc17)\n\
configuration: --prefix=/ffbuild/prefix --enable-gpl --enable-version3 --enable-libass --enable-libx264 --enable-libx265\n\
libavutil      60. 26.100 / 60. 26.100\n";

    #[test]
    fn parses_ffmpeg_version_and_flags() {
        let (v, ass, x264) = parse_ffmpeg_version(FFMPEG_VERSION);
        assert_eq!(v.as_deref(), Some("n8.1.3-39-g660b5aa7db-20261120"));
        assert!(ass);
        assert!(x264);
    }

    #[test]
    fn missing_flags_and_garbage() {
        let (v, ass, x264) = parse_ffmpeg_version(
            "ffmpeg version 7.1 Copyright\nconfiguration: --enable-libx264rgb\n",
        );
        assert_eq!(v.as_deref(), Some("7.1"));
        assert!(!ass);
        assert!(!x264, "--enable-libx264rgb не должен считаться libx264");
        assert_eq!(parse_ffmpeg_version("nonsense"), (None, false, false));
    }

    #[test]
    fn parses_whisper_stamp() {
        assert_eq!(
            parse_whisper_stamp("v1.9.5 d1be6fde11ac6e0407606b4e42fe72d34add8037\r\n").as_deref(),
            Some("v1.9.5")
        );
        assert_eq!(parse_whisper_stamp("  \n"), None);
    }

    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/fetch-ffmpeg.ps1"]
    async fn real_ffmpeg_has_required_features() {
        let info = ffmpeg_info(&crate::test_util::sidecars()).await;
        assert!(info.found, "{:?}", info.error);
        assert!(info.has_libass && info.has_libx264);
    }

    #[tokio::test]
    #[ignore = "нужны бинарники: scripts/build-whisper.ps1"]
    async fn real_whisper_version() {
        let info = whisper_info(&crate::test_util::sidecars()).await;
        assert!(info.found, "{:?}", info.error);
        assert_eq!(info.version.as_deref(), Some("v1.9.5"));
    }
}
