fn main() {
    // Тестовым бинарникам (cargo test) — тот же манифест Common Controls v6, что tauri-build
    // встраивает в приложение: mock-рантайм Tauri (интеграционные тесты обновления,
    // feature `test`) тянет функции comctl32 v6 (TaskDialogIndirect), и без манифеста
    // тест не запускается: STATUS_ENTRYPOINT_NOT_FOUND (0xc0000139).
    #[cfg(windows)]
    {
        println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-tests=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
    }
    tauri_build::build()
}
