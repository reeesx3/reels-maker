//! Откат энкодера на ходу (решение 5).
//!
//! - Аппаратный энкодер упал на клипе → этот клип повторяется на libx264.
//! - После `limit` сбоев аппаратного энкодера в задаче остальные клипы сразу идут на
//!   libx264.
//! - Исчерпание сессий (nvenc `OpenEncodeSessionEx failed`, нехватка памяти энкодера) —
//!   не поломка: клип ждёт, пока другой клип освободит слот того же энкодера (или
//!   `slot_wait`), повторяется на нём же один раз и только потом идёт на libx264.

use std::future::Future;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::Notify;

use super::encoder::{Encoder, EncoderFailure};
use crate::sidecar::CancellationToken;

/// Состояние энкодера на задачу (общее для всех клипов пула).
#[derive(Debug)]
pub struct EncoderState {
    primary: Encoder,
    failures: AtomicU32,
    limit: u32,
    active_hw: AtomicUsize,
    freed: Notify,
    slot_wait: Duration,
}

impl EncoderState {
    pub fn new(primary: Encoder, limit: u32, slot_wait: Duration) -> Self {
        Self {
            primary,
            failures: AtomicU32::new(0),
            limit: limit.max(1),
            active_hw: AtomicUsize::new(0),
            freed: Notify::new(),
            slot_wait,
        }
    }

    pub fn primary(&self) -> Encoder {
        self.primary
    }

    /// Энкодер для следующего клипа.
    pub fn current(&self) -> Encoder {
        if self.primary.is_hardware() && self.failures.load(Ordering::SeqCst) >= self.limit {
            Encoder::X264
        } else {
            self.primary
        }
    }

    pub fn hw_failures(&self) -> u32 {
        self.failures.load(Ordering::SeqCst)
    }
}

/// Ошибка одной попытки.
#[derive(Debug, Clone, PartialEq)]
pub enum AttemptError {
    Cancelled,
    Failed {
        kind: EncoderFailure,
        /// Короткая причина для `job.log` (`summarize_error`).
        detail: String,
    },
}

/// Итог клипа: энкодер, который дал файл, и записи об откатах (по-русски).
#[derive(Debug)]
pub struct Encoded<T> {
    pub value: T,
    pub encoder: Encoder,
    pub notes: Vec<String>,
}

#[derive(Debug)]
pub struct NotEncoded {
    pub error: AttemptError,
    pub notes: Vec<String>,
}

/// Кодировать клип с откатом. `attempt(encoder)` — одна попытка (ffmpeg + проверка).
pub async fn encode_with_fallback<T, F, Fut>(
    state: &EncoderState,
    cancel: &CancellationToken,
    mut attempt: F,
) -> Result<Encoded<T>, NotEncoded>
where
    F: FnMut(Encoder) -> Fut,
    Fut: Future<Output = Result<T, AttemptError>>,
{
    let mut notes = Vec::new();
    let mut enc = state.current();
    if enc != state.primary {
        notes.push(format!(
            "{} отключён после {} сбоев в задаче — сразу libx264",
            state.primary,
            state.hw_failures()
        ));
    }
    let mut session_retry_used = false;
    loop {
        let hw = enc.is_hardware();
        if hw {
            state.active_hw.fetch_add(1, Ordering::SeqCst);
        }
        let res = attempt(enc).await;
        if hw {
            state.active_hw.fetch_sub(1, Ordering::SeqCst);
            state.freed.notify_waiters();
        }
        match res {
            Ok(value) => {
                return Ok(Encoded {
                    value,
                    encoder: enc,
                    notes,
                });
            }
            Err(AttemptError::Cancelled) => {
                return Err(NotEncoded {
                    error: AttemptError::Cancelled,
                    notes,
                });
            }
            Err(AttemptError::Failed {
                kind: EncoderFailure::Sessions,
                detail,
            }) if hw && !session_retry_used => {
                session_retry_used = true;
                notes.push(format!(
                    "{enc}: исчерпаны сессии энкодера ({detail}) — ждём свободный слот и повторяем"
                ));
                // Подписка до проверки счётчика: иначе слот, освободившийся между ними,
                // мы бы проспали до конца таймаута.
                let freed = state.freed.notified();
                tokio::pin!(freed);
                freed.as_mut().enable();
                let wait = if state.active_hw.load(Ordering::SeqCst) > 0 {
                    state.slot_wait
                } else {
                    // Занятых слотов нет (сессии держит другая программа) — короткая пауза.
                    Duration::from_secs(2).min(state.slot_wait)
                };
                tokio::select! {
                    _ = freed => {}
                    _ = tokio::time::sleep(wait) => {}
                    _ = cancel.cancelled() => {
                        return Err(NotEncoded { error: AttemptError::Cancelled, notes });
                    }
                }
            }
            Err(AttemptError::Failed { detail, .. }) if hw => {
                let n = state.failures.fetch_add(1, Ordering::SeqCst) + 1;
                notes.push(format!("{enc} не справился ({detail}) — повтор на libx264"));
                if n == state.limit {
                    notes.push(format!(
                        "{enc}: {n} сбоя в задаче — остальные клипы пойдут на libx264"
                    ));
                }
                enc = Encoder::X264;
            }
            Err(err) => return Err(NotEncoded { error: err, notes }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn fail(kind: EncoderFailure) -> AttemptError {
        AttemptError::Failed {
            kind,
            detail: "boom".into(),
        }
    }

    #[tokio::test]
    async fn hw_ok_first_try() {
        let st = EncoderState::new(Encoder::Amf, 2, Duration::from_secs(1));
        let r = encode_with_fallback(&st, &CancellationToken::new(), |e| async move {
            Ok::<_, AttemptError>(e)
        })
        .await
        .unwrap();
        assert_eq!((r.value, r.encoder), (Encoder::Amf, Encoder::Amf));
        assert!(r.notes.is_empty());
    }

    #[tokio::test]
    async fn hw_failure_retries_on_x264_and_disables_after_limit() {
        let st = EncoderState::new(Encoder::Nvenc, 2, Duration::from_secs(1));
        let calls = Arc::new(Mutex::new(Vec::new()));
        async fn run(
            st: &EncoderState,
            calls: Arc<Mutex<Vec<Encoder>>>,
        ) -> Result<Encoded<()>, NotEncoded> {
            encode_with_fallback(st, &CancellationToken::new(), |e| {
                calls.lock().unwrap().push(e);
                async move {
                    if e.is_hardware() {
                        Err(fail(EncoderFailure::Failed))
                    } else {
                        Ok(())
                    }
                }
            })
            .await
        }
        let r1 = run(&st, calls.clone()).await.unwrap();
        assert_eq!(r1.encoder, Encoder::X264);
        assert!(
            r1.notes[0].contains("h264_nvenc не справился (boom)"),
            "{:?}",
            r1.notes
        );
        let r2 = run(&st, calls.clone()).await.unwrap();
        assert!(
            r2.notes
                .iter()
                .any(|n| n.contains("остальные клипы пойдут на libx264"))
        );
        // Третий клип — сразу libx264, без попытки nvenc.
        let r3 = run(&st, calls.clone()).await.unwrap();
        assert_eq!(r3.encoder, Encoder::X264);
        assert!(r3.notes[0].contains("отключён после 2 сбоев"));
        assert_eq!(
            *calls.lock().unwrap(),
            vec![
                Encoder::Nvenc,
                Encoder::X264,
                Encoder::Nvenc,
                Encoder::X264,
                Encoder::X264
            ]
        );
        assert_eq!(st.current(), Encoder::X264);
    }

    #[tokio::test]
    async fn x264_failure_is_final() {
        let st = EncoderState::new(Encoder::X264, 2, Duration::from_secs(1));
        let r = encode_with_fallback(&st, &CancellationToken::new(), |_| async {
            Err::<(), _>(fail(EncoderFailure::Failed))
        })
        .await
        .unwrap_err();
        assert!(matches!(r.error, AttemptError::Failed { .. }));
    }

    #[tokio::test]
    async fn sessions_wait_for_slot_then_same_encoder() {
        // Два клипа: первый держит слот 300 мс, второй получает «сессии исчерпаны»,
        // ждёт освобождения (не весь slot_wait в 30 с) и повторяет на nvenc.
        let st = Arc::new(EncoderState::new(
            Encoder::Nvenc,
            2,
            Duration::from_secs(30),
        ));
        let cancel = CancellationToken::new();
        let holder = {
            let st = st.clone();
            let cancel = cancel.clone();
            tokio::spawn(async move {
                encode_with_fallback(&st, &cancel, |_| async {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    Ok::<_, AttemptError>(())
                })
                .await
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let tries = Arc::new(Mutex::new(Vec::new()));
        let t0 = std::time::Instant::now();
        let r = {
            let tries = tries.clone();
            encode_with_fallback(&st, &cancel, move |e| {
                let first = tries.lock().unwrap().is_empty();
                tries.lock().unwrap().push(e);
                async move {
                    if first {
                        Err(fail(EncoderFailure::Sessions))
                    } else {
                        Ok(())
                    }
                }
            })
            .await
            .unwrap()
        };
        assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
        assert_eq!(r.encoder, Encoder::Nvenc);
        assert_eq!(*tries.lock().unwrap(), vec![Encoder::Nvenc, Encoder::Nvenc]);
        assert!(r.notes[0].contains("исчерпаны сессии"));
        holder.await.unwrap().unwrap();
        assert_eq!(st.hw_failures(), 0, "ожидание слота — не сбой");
    }

    #[tokio::test]
    async fn sessions_twice_go_to_x264() {
        let st = EncoderState::new(Encoder::Nvenc, 2, Duration::from_millis(100));
        let r = encode_with_fallback(&st, &CancellationToken::new(), |e| async move {
            if e.is_hardware() {
                Err(fail(EncoderFailure::Sessions))
            } else {
                Ok(())
            }
        })
        .await
        .unwrap();
        assert_eq!(r.encoder, Encoder::X264);
        assert_eq!(r.notes.len(), 2);
        assert_eq!(st.hw_failures(), 1);
    }

    #[tokio::test]
    async fn cancel_while_waiting_for_slot() {
        let st = EncoderState::new(Encoder::Nvenc, 2, Duration::from_secs(30));
        st.active_hw.fetch_add(1, Ordering::SeqCst); // слот занят «другим клипом»
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            c2.cancel();
        });
        let r = encode_with_fallback(&st, &cancel, |_| async {
            Err::<(), _>(fail(EncoderFailure::Sessions))
        })
        .await
        .unwrap_err();
        assert_eq!(r.error, AttemptError::Cancelled);
    }
}
