/// Имя файла из имени слоя: буквы (включая кириллицу) и цифры сохраняются,
/// остальное заменяется на `_`.
pub fn slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_alphanumeric() || ch == '-' {
            out.extend(ch.to_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed: String = out.trim_matches('_').chars().take(40).collect();
    if trimmed.is_empty() { "layer".to_owned() } else { trimmed }
}

#[cfg(test)]
mod tests {
    use super::slug;

    #[test]
    fn keeps_cyrillic_and_replaces_symbols() {
        assert_eq!(slug("Голова / левая"), "голова_левая");
        assert_eq!(slug("  "), "layer");
        assert_eq!(slug("arm-L 2"), "arm-l_2");
    }
}
