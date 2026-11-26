//! Повторный экспорт в ту же папку — чистые решения без файловой системы.
//!
//! 1. [`deletions`]: файлы прошлого экспорта этой задачи, которые заменяются (их клипы
//!    экспортируются снова) и с тех пор не изменились (размер и mtime совпадают с
//!    `export.json`), удаляются; изменённые и чужие файлы не трогаются, их записи
//!    забываются (файл теперь принадлежит пользователю). Записи незаменяемых клипов
//!    остаются, если файл цел.
//! 2. [`assign_names`]: после удаления — свободные имена для новых файлов (` (2)` при
//!    совпадении с оставшимся файлом).

use std::collections::HashSet;
use std::path::Path;

use super::manifest::ExportFile;
use super::names::{self, MAX_PATH_UTF16, SUFFIX_RESERVE};

/// Файл в папке экспорта.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Existing {
    pub name: String,
    pub size: u64,
    pub mtime_ms: u64,
}

/// Что делать с прошлым экспортом.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Deletions {
    /// Имена файлов в папке, которые надо удалить.
    pub delete: Vec<String>,
    /// Записи прошлого экспорта, которые остаются в `export.json`.
    pub keep: Vec<ExportFile>,
}

/// Имя файла записи, если она лежит прямо в `dir`.
fn name_in(dir: &Path, f: &ExportFile) -> Option<String> {
    let p = Path::new(&f.path);
    let same_dir = p.parent().is_some_and(|parent| {
        names::name_key(&parent.to_string_lossy()) == names::name_key(&dir.to_string_lossy())
    });
    same_dir
        .then(|| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .flatten()
}

/// `replaced(clip_id)` — клип экспортируется заново.
pub fn deletions(
    dir: &Path,
    prev: &[ExportFile],
    existing: &[Existing],
    replaced: impl Fn(&str) -> bool,
) -> Deletions {
    let mut out = Deletions::default();
    for f in prev {
        let Some(name) = name_in(dir, f) else {
            continue;
        };
        let on_disk = existing
            .iter()
            .find(|e| names::name_key(&e.name) == names::name_key(&name));
        let unchanged = on_disk.is_some_and(|e| e.size == f.size_bytes && e.mtime_ms == f.mtime_ms);
        match (replaced(&f.clip_id), unchanged) {
            (true, true) => out.delete.push(name),
            (false, true) => out.keep.push(f.clone()),
            // Изменён пользователем или удалён — больше не наш.
            (_, false) => {}
        }
    }
    out
}

/// Клип для копирования.
#[derive(Debug, Clone, PartialEq)]
pub struct Want {
    pub clip_id: String,
    /// Номер в `clips.json` (1, 2, …).
    pub index: usize,
    pub title: String,
}

/// Свободные имена для `wants` в папке `dir` с файлами `existing` (уже после удаления).
/// `Err` — путь к папке так длинен, что не помещается даже `01.mp4`.
pub fn assign_names(
    dir: &Path,
    existing: &[Existing],
    wants: &[Want],
) -> Result<Vec<(String, String)>, String> {
    let dir_units = names::utf16_len(&dir.to_string_lossy()) + 1;
    let room = MAX_PATH_UTF16
        .saturating_sub(dir_units)
        .saturating_sub(SUFFIX_RESERVE);
    let mut taken: HashSet<String> = existing.iter().map(|e| names::name_key(&e.name)).collect();
    let mut out = Vec::with_capacity(wants.len());
    for w in wants {
        let base = names::clip_file_name(w.index, &w.title, room)
            .ok_or_else(|| format!("слишком длинный путь к папке: {}", dir.display()))?;
        let name = names::free_name(&base, true, |n| taken.contains(&names::name_key(n)));
        taken.insert(names::name_key(&name));
        // `.part` того же имени — от прерванного копирования, он перезапишется.
        out.push((w.clip_id.clone(), name));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> &'static Path {
        Path::new("C:\\Users\\u\\Videos\\Reels Maker\\TED")
    }

    fn rec(clip: &str, name: &str, size: u64, mtime: u64) -> ExportFile {
        ExportFile {
            clip_id: clip.into(),
            path: format!("{}\\{name}", dir().display()),
            size_bytes: size,
            mtime_ms: mtime,
            rev: 0,
        }
    }

    fn ex(name: &str, size: u64, mtime: u64) -> Existing {
        Existing {
            name: name.into(),
            size,
            mtime_ms: mtime,
        }
    }

    #[test]
    fn unchanged_ours_deleted_changed_and_foreign_kept() {
        let prev = [
            rec("c01", "01 — a.mp4", 100, 1),
            rec("c02", "02 — b.mp4", 200, 2), // изменён пользователем
            rec("c03", "03 — c.mp4", 300, 3), // удалён пользователем
            rec("c04", "04 — d.mp4", 400, 4), // не заменяется
        ];
        let existing = [
            ex("01 — A.mp4", 100, 1), // регистр не важен
            ex("02 — b.mp4", 999, 2),
            ex("04 — d.mp4", 400, 4),
            ex("мой монтаж.mp4", 5, 5),
        ];
        let d = deletions(dir(), &prev, &existing, |id| id != "c04");
        assert_eq!(d.delete, ["01 — a.mp4"]);
        assert_eq!(d.keep, [prev[3].clone()]);
    }

    #[test]
    fn records_from_other_dir_are_ignored() {
        let mut other = rec("c01", "01 — a.mp4", 100, 1);
        other.path = "D:\\Другое\\01 — a.mp4".into();
        let d = deletions(dir(), &[other], &[ex("01 — a.mp4", 100, 1)], |_| true);
        assert_eq!(d, Deletions::default());
    }

    #[test]
    fn names_avoid_remaining_files() {
        let existing = [ex("02 — b.mp4", 999, 2), ex("мой монтаж.mp4", 5, 5)];
        let wants = [
            Want {
                clip_id: "c01".into(),
                index: 1,
                title: "a".into(),
            },
            Want {
                clip_id: "c02".into(),
                index: 2,
                title: "b".into(),
            },
            Want {
                clip_id: "c03".into(),
                index: 3,
                title: "".into(),
            },
        ];
        let names = assign_names(dir(), &existing, &wants).unwrap();
        assert_eq!(
            names,
            [
                ("c01".to_owned(), "01 — a.mp4".to_owned()),
                ("c02".to_owned(), "02 — b (2).mp4".to_owned()),
                ("c03".to_owned(), "03.mp4".to_owned()),
            ]
        );
    }

    #[test]
    fn path_limit() {
        let long = Path::new("C:\\").join("я".repeat(200));
        let wants = [Want {
            clip_id: "c01".into(),
            index: 1,
            title: "Заголовок клипа".into(),
        }];
        let names = assign_names(&long, &[], &wants).unwrap();
        let full = long.join(&names[0].1);
        assert!(names::utf16_len(&full.to_string_lossy()) + SUFFIX_RESERVE <= MAX_PATH_UTF16);
        let too_long = Path::new("C:\\").join("я".repeat(240));
        assert!(assign_names(&too_long, &[], &wants).is_err());
    }
}
