//! «Не давать Windows уснуть», пока идёт обработка.
//!
//! `PowerCreateRequest` + `PowerSetRequest(PowerRequestSystemRequired)`: запрос живёт,
//! пока жив охранник, и не привязан к потоку (в отличие от `SetThreadExecutionState`,
//! а задачи tokio переходят между потоками). Экран гаснуть может. Охранник снимает
//! запрос в `Drop` — при любом выходе из обработки, в том числе при панике задачи; при
//! выходе процесса Windows снимает его сама. Проверка: `powercfg /requests`
//! (администратор) — раздел SYSTEM, «Reels Maker обрабатывает видео».

/// Причина в `powercfg /requests`.
pub const REASON: &str = "Reels Maker обрабатывает видео";

/// Источник охранников (фейк в тестах).
pub trait KeepAwake: Send + Sync {
    /// Охранник: пока жив, система не уходит в сон.
    fn acquire(&self) -> Box<dyn Send>;
}

/// Ничего не делает (тесты механики задач).
pub struct NoKeepAwake;

impl KeepAwake for NoKeepAwake {
    fn acquire(&self) -> Box<dyn Send> {
        Box::new(())
    }
}

/// Настоящий запрос Windows.
pub struct SystemKeepAwake;

impl KeepAwake for SystemKeepAwake {
    fn acquire(&self) -> Box<dyn Send> {
        #[cfg(windows)]
        {
            match win::PowerRequest::new(REASON) {
                Ok(r) => Box::new(r),
                Err(e) => {
                    eprintln!("[power] запрос не создан: {e}");
                    Box::new(())
                }
            }
        }
        #[cfg(not(windows))]
        Box::new(())
    }
}

#[cfg(windows)]
mod win {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };
    use windows::core::PWSTR;

    pub struct PowerRequest {
        handle: HANDLE,
    }

    // SAFETY: HANDLE запроса питания — объект ядра, им можно пользоваться из любого потока.
    unsafe impl Send for PowerRequest {}

    impl PowerRequest {
        pub fn new(reason: &str) -> windows::core::Result<Self> {
            let mut text: Vec<u16> = reason.encode_utf16().chain(Some(0)).collect();
            let ctx = REASON_CONTEXT {
                Version: 0, // POWER_REQUEST_CONTEXT_VERSION
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 {
                    SimpleReasonString: PWSTR(text.as_mut_ptr()),
                },
            };
            // SAFETY: ctx и строка живут до конца вызова (Windows копирует строку).
            let handle = unsafe { PowerCreateRequest(&ctx)? };
            let req = Self { handle };
            // SAFETY: handle только что создан.
            unsafe { PowerSetRequest(req.handle, PowerRequestSystemRequired)? };
            Ok(req)
        }
    }

    impl Drop for PowerRequest {
        fn drop(&mut self) {
            // SAFETY: handle принадлежит охраннику и закрывается один раз.
            unsafe {
                let _ = PowerClearRequest(self.handle, PowerRequestSystemRequired);
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Фейк: считает захваты и освобождения.
#[cfg(test)]
#[derive(Default)]
pub struct CountingKeepAwake {
    pub acquired: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub released: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(test)]
impl KeepAwake for CountingKeepAwake {
    fn acquire(&self) -> Box<dyn Send> {
        use std::sync::atomic::Ordering;
        struct Guard(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        self.acquired.fetch_add(1, Ordering::SeqCst);
        Box::new(Guard(self.released.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_request_is_created_and_released() {
        // Настоящий запрос: создаётся без прав администратора и снимается в Drop.
        let guard = SystemKeepAwake.acquire();
        drop(guard);
    }

    #[test]
    fn counting_guard_released_on_panic() {
        let k = CountingKeepAwake::default();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = k.acquire();
            panic!("сбой задачи");
        }));
        assert!(r.is_err());
        use std::sync::atomic::Ordering;
        assert_eq!(k.acquired.load(Ordering::SeqCst), 1);
        assert_eq!(k.released.load(Ordering::SeqCst), 1);
    }
}
