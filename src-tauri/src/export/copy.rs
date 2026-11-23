//! Копирование одного файла через `<имя>.part` + rename, блоками с проверкой отмены.
//! Блокирующее — вызывается из `spawn_blocking`.

use std::io::{Read, Write};
use std::path::Path;

use crate::jobs::fsio::{PART_SUFFIX, rename_with_retry, with_suffix};
use crate::sidecar::CancellationToken;

const BLOCK: usize = 1024 * 1024;

#[derive(Debug)]
pub enum CopyError {
    Cancelled,
    Io(std::io::Error),
}

impl From<std::io::Error> for CopyError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Скопировать `src` в `dst`. При отмене или ошибке `.part` удаляется, `dst` не создаётся.
/// `on_bytes` получает число байт каждого записанного блока.
pub fn copy_file(
    src: &Path,
    dst: &Path,
    cancel: &CancellationToken,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<(), CopyError> {
    let part = with_suffix(dst, PART_SUFFIX);
    let res = (|| {
        let mut input = std::fs::File::open(src)?;
        let mut output = std::fs::File::create(&part)?;
        let mut buf = vec![0u8; BLOCK];
        loop {
            if cancel.is_cancelled() {
                return Err(CopyError::Cancelled);
            }
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n])?;
            on_bytes(n as u64);
        }
        output.flush()?;
        drop(output);
        rename_with_retry(&part, dst)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn copies_and_cancels_without_leftovers() {
        let tmp = TempDir::new("export-copy");
        let src = tmp.path().join("c01.mp4");
        let data: Vec<u8> = (0..3 * BLOCK + 17).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &data).unwrap();
        let dst = tmp.path().join("01 — Заголовок 🔥.mp4");

        let mut total = 0;
        copy_file(&src, &dst, &CancellationToken::new(), &mut |n| total += n).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), data);
        assert_eq!(total, data.len() as u64);
        assert!(!with_suffix(&dst, PART_SUFFIX).exists());

        // Отмена после первого блока.
        let dst2 = tmp.path().join("02.mp4");
        let token = CancellationToken::new();
        let err = copy_file(&src, &dst2, &token, &mut |_| token.cancel()).unwrap_err();
        assert!(matches!(err, CopyError::Cancelled));
        assert!(!dst2.exists());
        assert!(!with_suffix(&dst2, PART_SUFFIX).exists());

        // Нет исходника — ошибка, следов нет.
        let err = copy_file(&tmp.path().join("нет.mp4"), &dst2, &token, &mut |_| {});
        assert!(matches!(err, Err(CopyError::Io(_))));
        assert!(!with_suffix(&dst2, PART_SUFFIX).exists());
    }
}
