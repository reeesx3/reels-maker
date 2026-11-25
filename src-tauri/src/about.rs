//! Данные для окна «О программе»: версии, лицензии и ссылки на исходники сторонних программ.
//!
//! Закреплённые версии берутся из `binaries/versions.json` (встраивается при сборке, тот же
//! файл читают скрипты получения бинарников), тексты лицензий — из ресурсов установленной
//! программы (`<resource_dir>/licenses/`), чтобы было видно, что они действительно в установщике.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::sidecar::{Sidecar, Sidecars};

const VERSIONS_JSON: &str = include_str!("../binaries/versions.json");

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Versions {
    ffmpeg: FfmpegVersions,
    whisper: WhisperVersions,
    whisper_vad: VadVersions,
    fonts: Vec<FontVersion>,
    mediapipe: MediapipeVersions,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediapipeVersions {
    name: String,
    package: String,
    version: String,
    source_url: String,
    license: String,
    model: MediapipeModel,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MediapipeModel {
    name: String,
    url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FontVersion {
    name: String,
    file: String,
    version: String,
    source_url: String,
    license: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VadVersions {
    name: String,
    file: String,
    revision: String,
    url: String,
    source_url: String,
    license: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FfmpegVersions {
    version: String,
    branch: String,
    source_url: String,
    build_tag: String,
    build_scripts_url: String,
    license: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WhisperVersions {
    version: String,
    commit: String,
    source_url: String,
    license: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Component {
    pub name: String,
    pub version: String,
    pub license: String,
    pub source_url: String,
    /// Как получен бинарник (сборка BtbN / собран из исходников).
    pub build: String,
    pub build_url: Option<String>,
    /// Бинарник есть в папке программы.
    pub found: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LicenseText {
    pub file: String,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AboutInfo {
    pub app_version: String,
    pub components: Vec<Component>,
    pub licenses: Vec<LicenseText>,
    /// Файлов лицензий не нашлось (например, не скопировались ресурсы).
    pub licenses_error: Option<String>,
}

/// Файлы в `resources/licenses/` в порядке показа.
const LICENSE_FILES: [(&str, &str); 8] = [
    ("NOTICE.txt", "Сторонние программы"),
    ("GPL-3.0.txt", "GNU GPL версии 3 (FFmpeg)"),
    ("GPL-2.0.txt", "GNU GPL версии 2 (x264)"),
    ("whisper.cpp-MIT.txt", "MIT (whisper.cpp)"),
    ("silero-vad-MIT.txt", "MIT (Silero VAD)"),
    ("MediaPipe-Apache-2.0.txt", "Apache 2.0 (MediaPipe)"),
    ("Montserrat-OFL.txt", "SIL OFL 1.1 (шрифт Montserrat)"),
    ("Inter-OFL.txt", "SIL OFL 1.1 (шрифт Inter)"),
];

fn versions() -> Versions {
    serde_json::from_str(VERSIONS_JSON).expect("binaries/versions.json проверяется тестом")
}

fn components(sidecars: &Sidecars, fonts_dir: &Path) -> Vec<Component> {
    let v = versions();
    let ffmpeg_found = sidecars.path(Sidecar::Ffmpeg).is_ok();
    let fonts = v.fonts.into_iter().map(|f| Component {
        found: fonts_dir.join(&f.file).is_file(),
        name: format!("Шрифт {}", f.name),
        version: f.version,
        license: f.license,
        source_url: f.source_url,
        build: format!("файл fonts\\{}", f.file),
        build_url: None,
    });
    let mut list = vec![
        Component {
            name: "FFmpeg".into(),
            version: format!("{} ({})", v.ffmpeg.version, v.ffmpeg.branch),
            license: v.ffmpeg.license.clone(),
            source_url: v.ffmpeg.source_url,
            build: format!("BtbN FFmpeg-Builds, {}", v.ffmpeg.build_tag),
            build_url: Some(v.ffmpeg.build_scripts_url.clone()),
            found: ffmpeg_found,
        },
        Component {
            name: "x264 (в составе FFmpeg)".into(),
            version: "версия закреплена в скриптах сборки BtbN".into(),
            license: "GPL-2.0-or-later".into(),
            source_url: v.ffmpeg.build_scripts_url,
            build: "статически внутри avcodec".into(),
            build_url: None,
            found: ffmpeg_found,
        },
        Component {
            name: "whisper.cpp".into(),
            version: format!("{} ({})", v.whisper.version, &v.whisper.commit[..10]),
            license: v.whisper.license,
            source_url: v.whisper.source_url,
            build: "собран из исходников: Vulkan + CPU".into(),
            build_url: None,
            found: sidecars.path(Sidecar::WhisperCli).is_ok(),
        },
        Component {
            name: v.whisper_vad.name,
            version: format!("ревизия {}", &v.whisper_vad.revision[..10]),
            license: v.whisper_vad.license,
            source_url: v.whisper_vad.source_url,
            build: "модель ggml из ggml-org/whisper-vad".into(),
            build_url: Some(v.whisper_vad.url),
            found: sidecars
                .dir(Sidecar::WhisperCli)
                .join(&v.whisper_vad.file)
                .is_file(),
        },
    ];
    list.push(Component {
        name: v.mediapipe.name,
        version: format!(
            "{} {}; {}",
            v.mediapipe.package, v.mediapipe.version, v.mediapipe.model.name
        ),
        license: v.mediapipe.license,
        source_url: v.mediapipe.source_url,
        build: "WASM и модель внутри программы (без сети)".into(),
        build_url: Some(v.mediapipe.model.url),
        // Файлы встроены в фронтенд приложения.
        found: true,
    });
    list.extend(fonts);
    list
}

fn read_licenses(dir: &Path) -> (Vec<LicenseText>, Option<String>) {
    let mut out = Vec::new();
    let mut missing = Vec::new();
    for (file, title) in LICENSE_FILES {
        match std::fs::read_to_string(dir.join(file)) {
            Ok(text) => out.push(LicenseText {
                file: file.into(),
                title: title.into(),
                text,
            }),
            Err(_) => missing.push(file),
        }
    }
    let error = (!missing.is_empty()).then(|| {
        format!(
            "не найдены файлы лицензий в {}: {}",
            dir.display(),
            missing.join(", ")
        )
    });
    (out, error)
}

pub fn about(app_version: String, resource_dir: &Path, sidecars: &Sidecars) -> AboutInfo {
    let (licenses, licenses_error) = read_licenses(&resource_dir.join("licenses"));
    AboutInfo {
        app_version,
        components: components(
            sidecars,
            &crate::pipeline::subtitles::fonts::fonts_dir(resource_dir),
        ),
        licenses,
        licenses_error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_json_parses() {
        let v = versions();
        assert!(v.ffmpeg.version.starts_with('n'));
        assert!(v.whisper.version.starts_with('v'));
        assert_eq!(v.whisper.commit.len(), 40);
        assert_eq!(
            v.whisper_vad.file,
            crate::pipeline::transcribe::VAD_MODEL_FILE
        );
        assert_eq!(v.whisper_vad.revision.len(), 40);
        let files: Vec<&str> = v.fonts.iter().map(|f| f.file.as_str()).collect();
        assert_eq!(files, crate::pipeline::subtitles::fonts::FONT_FILES);
    }

    #[test]
    fn mediapipe_versions_match_package_and_model() {
        use sha2::{Digest, Sha256};
        let v = versions();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let pkg: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).unwrap())
                .unwrap();
        assert_eq!(
            pkg["dependencies"]["@mediapipe/tasks-vision"].as_str(),
            Some(v.mediapipe.version.as_str()),
            "версия в package.json и binaries/versions.json"
        );
        let raw: serde_json::Value = serde_json::from_str(VERSIONS_JSON).unwrap();
        let model = &raw["mediapipe"]["model"];
        let bytes =
            std::fs::read(root.join("public").join(model["file"].as_str().unwrap())).unwrap();
        assert_eq!(bytes.len() as u64, model["size"].as_u64().unwrap());
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            model["sha256"].as_str().unwrap()
        );
    }

    #[test]
    fn fonts_in_repo_are_found() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/fonts");
        let list = components(&Sidecars::new(dir.join("нет")), &dir);
        let fonts: Vec<_> = list
            .iter()
            .filter(|c| c.name.starts_with("Шрифт"))
            .collect();
        assert_eq!(fonts.len(), 3);
        assert!(fonts.iter().all(|c| c.found && c.license == "OFL-1.1"));
        assert!(
            list.iter()
                .any(|c| c.name.starts_with("MediaPipe") && c.license == "Apache-2.0")
        );
    }

    #[test]
    fn license_files_exist_in_repo() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/licenses");
        let (texts, error) = read_licenses(&dir);
        assert_eq!(error, None);
        assert_eq!(texts.len(), LICENSE_FILES.len());
        assert!(texts[1].text.contains("Version 3"));
        assert!(texts[2].text.contains("Version 2"));
        assert!(texts[3].text.contains("MIT License"));
        assert!(texts[4].text.contains("Silero Team"));
        assert!(texts[5].text.contains("Apache License"));
        assert!(texts[5].text.contains("Version 2.0, January 2004"));
        assert!(texts[6].text.contains("Open Font License, Version 1.1"));
        assert!(texts[6].text.contains("Montserrat"));
        assert!(texts[7].text.contains("Open Font License, Version 1.1"));
        assert!(texts[7].text.contains("Inter"));
        assert!(texts[0].text.contains("MediaPipe"));
    }

    #[test]
    fn missing_licenses_reported() {
        let tmp = crate::test_util::TempDir::new("about");
        let (texts, error) = read_licenses(tmp.path());
        assert!(texts.is_empty());
        assert!(error.unwrap().contains("NOTICE.txt"));
    }
}
