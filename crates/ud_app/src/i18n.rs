//! Перевод интерфейса (§9 гайда): исходные строки — русские, `tr` подставляет
//! английские по словарю. Строка без перевода показывается по-русски.
//!
//! Сообщения, собранные `format!` в других крейтах (ошибки, строка состояния),
//! переводятся по шаблонам с `{}`: [`tr_msg`] сопоставляет строку с шаблоном и
//! переводит подставленные части рекурсивно.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    Ru,
    En,
}

impl Default for Language {
    fn default() -> Self {
        Self::from_system()
    }
}

impl Language {
    /// По языку системы: `ru_*` → русский, иначе английский.
    #[must_use]
    pub fn from_system() -> Self {
        let lang = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty())
            .unwrap_or_default();
        if lang.starts_with("ru") { Self::Ru } else { Self::En }
    }

    /// Названия языков не переводятся.
    #[must_use]
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::Ru => "Русский",
            Self::En => "English",
        }
    }
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn set_language(lang: Language) {
    ENGLISH.store(lang == Language::En, Ordering::Relaxed);
    // строки общего крейта (вкладки, «О программе») — на том же языке
    uare_ui::i18n::set_lang(if lang == Language::En { uare_ui::i18n::Lang::En } else { uare_ui::i18n::Lang::Ru });
}

fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

static DICT: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| PAIRS.iter().copied().collect());

/// Шаблоны с `{}` для [`tr_msg`]: длинные первыми, чтобы короткие не перехватывали.
static TEMPLATES: LazyLock<Vec<(Vec<&'static str>, &'static str)>> = LazyLock::new(|| {
    let mut t: Vec<_> =
        PAIRS.iter().filter(|(ru, _)| ru.contains("{}")).map(|&(ru, en)| (ru.split("{}").collect(), en)).collect();
    t.sort_by_key(|(parts, _): &(Vec<&str>, &str)| std::cmp::Reverse(parts.iter().map(|p| p.len()).sum::<usize>()));
    t
});

/// Перевод строки интерфейса.
#[must_use]
pub fn tr(ru: &str) -> &str {
    if !english() {
        return ru;
    }
    DICT.get(ru).copied().unwrap_or(ru)
}

/// Перевод строки, которая по-русски совпадает с другой, а по-английски нет:
/// ключ словаря `рус|контекст`, по-русски показывается часть до `|`.
#[must_use]
pub fn tr_ctx(key: &str) -> &str {
    let ru = key.split_once('|').map_or(key, |(ru, _)| ru);
    if !english() {
        return ru;
    }
    DICT.get(key).copied().unwrap_or(ru)
}

/// Шаблон с подстановками по порядку: `tf("Ключей: {}", &[&n])`.
#[must_use]
pub fn tf(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    fill(tr(template), args.iter().map(ToString::to_string))
}

fn fill(template: &str, args: impl IntoIterator<Item = String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut args = args.into_iter();
    let mut parts = template.split("{}");
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        out.push_str(&args.next().unwrap_or_default());
        out.push_str(part);
    }
    out
}

/// Перевод готового сообщения: точное совпадение или шаблон с `{}`.
#[must_use]
pub fn tr_msg(msg: &str) -> Cow<'_, str> {
    if !english() {
        return Cow::Borrowed(msg);
    }
    translate_msg(msg, 3)
}

fn translate_msg(msg: &str, depth: u8) -> Cow<'_, str> {
    if let Some(en) = DICT.get(msg) {
        return Cow::Borrowed(en);
    }
    if depth == 0 {
        return Cow::Borrowed(msg);
    }
    for (parts, en) in TEMPLATES.iter() {
        if let Some(args) = match_template(parts, msg) {
            return Cow::Owned(fill(en, args.into_iter().map(|a| translate_msg(a, depth - 1).into_owned())));
        }
    }
    Cow::Borrowed(msg)
}

/// Разбор `msg` по литеральным частям шаблона; подстановки — между ними.
fn match_template<'m>(parts: &[&str], msg: &'m str) -> Option<Vec<&'m str>> {
    let (first, rest) = parts.split_first()?;
    let mut tail = msg.strip_prefix(first)?;
    let mut args = Vec::with_capacity(rest.len());
    for (i, part) in rest.iter().enumerate() {
        let last = i + 1 == rest.len();
        let at = if last {
            if part.is_empty() { tail.len() } else { tail.strip_suffix(part).map(str::len)? }
        } else if part.is_empty() {
            return None;
        } else {
            tail.find(part)?
        };
        args.push(&tail[..at]);
        tail = &tail[at + part.len()..];
    }
    (tail.is_empty()).then_some(args)
}

include!("i18n_en.rs");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matching_extracts_arguments() {
        let parts: Vec<&str> = "Не удалось открыть {}: {}".split("{}").collect();
        assert_eq!(match_template(&parts, "Не удалось открыть a.udt: нет файла"), Some(vec!["a.udt", "нет файла"]));
        assert_eq!(match_template(&parts, "Что-то другое"), None);
    }

    #[test]
    fn every_template_has_same_placeholder_count() {
        for (ru, en) in PAIRS {
            assert_eq!(ru.matches("{}").count(), en.matches("{}").count(), "{ru}");
        }
    }

    #[test]
    fn no_duplicate_keys() {
        assert_eq!(DICT.len(), PAIRS.len());
    }
}
