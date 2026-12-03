//! Список недавних файлов для меню «Файл → Недавние файлы».
//!
//! Хранится отдельно от настроек (`AppConfig` — `Copy`-значение, и список
//! в нём меняется гораздо чаще): `$XDG_CONFIG_HOME/udrawthis/recent.json`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Сколько файлов помнить.
pub const MAX_RECENT: usize = 10;

const FILE: &str = "recent.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentFiles {
    /// Сначала самый свежий.
    paths: Vec<PathBuf>,
}

impl RecentFiles {
    #[must_use]
    pub fn load() -> Self {
        let Some(path) = file_path() else { return Self::default() };
        let Ok(text) = std::fs::read_to_string(&path) else { return Self::default() };
        match serde_json::from_str::<Self>(&text) {
            Ok(mut recent) => {
                recent.normalize();
                recent
            }
            Err(err) => {
                log::warn!("не прочитать {}: {err}", path.display());
                Self::default()
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = file_path().ok_or_else(|| std::io::Error::other("не задан HOME"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, json)
    }

    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    /// Ставит файл первым; возвращает `true`, если список изменился.
    pub fn push(&mut self, path: &Path) -> bool {
        if self.paths.first().is_some_and(|p| p == path) {
            return false;
        }
        self.paths.retain(|p| p != path);
        self.paths.insert(0, path.to_owned());
        self.paths.truncate(MAX_RECENT);
        true
    }

    /// Убирает файл (например, удалённый с диска); возвращает `true`, если он был в списке.
    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.paths.len();
        self.paths.retain(|p| p != path);
        self.paths.len() != before
    }

    pub fn clear(&mut self) {
        self.paths.clear();
    }

    /// Файл, поправленный руками, не должен ломать меню: без повторов и не длиннее предела.
    fn normalize(&mut self) {
        let mut seen = Vec::with_capacity(self.paths.len());
        self.paths.retain(|p| {
            let fresh = !seen.contains(p);
            if fresh {
                seen.push(p.clone());
            }
            fresh
        });
        self.paths.truncate(MAX_RECENT);
    }
}

fn file_path() -> Option<PathBuf> {
    crate::config::own_dir().map(|d| d.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> RecentFiles {
        RecentFiles { paths: names.iter().map(PathBuf::from).collect() }
    }

    #[test]
    fn push_moves_existing_to_front() {
        let mut r = list(&["/a.udt", "/b.udt", "/c.udt"]);
        assert!(r.push(Path::new("/c.udt")));
        assert_eq!(r, list(&["/c.udt", "/a.udt", "/b.udt"]));
        assert!(!r.push(Path::new("/c.udt")));
    }

    #[test]
    fn push_keeps_limit() {
        let mut r = RecentFiles::default();
        for i in 0..MAX_RECENT + 3 {
            r.push(&PathBuf::from(format!("/{i}.udt")));
        }
        assert_eq!(r.paths().len(), MAX_RECENT);
        assert_eq!(r.paths()[0], PathBuf::from(format!("/{}.udt", MAX_RECENT + 2)));
    }

    #[test]
    fn remove_and_normalize() {
        let mut r = list(&["/a.udt", "/b.udt"]);
        assert!(r.remove(Path::new("/a.udt")));
        assert!(!r.remove(Path::new("/x.udt")));
        assert_eq!(r, list(&["/b.udt"]));

        let mut r: RecentFiles = serde_json::from_str(r#"{ "paths": ["/a.udt", "/b.udt", "/a.udt"] }"#).unwrap();
        r.normalize();
        assert_eq!(r, list(&["/a.udt", "/b.udt"]));
    }
}
