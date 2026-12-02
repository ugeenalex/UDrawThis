//! Цвет в тексте: разбор того, что пользователь ввёл или вставил в поле цвета,
//! и запись цвета для буфера обмена.
//!
//! Понимает `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA` (решётка необязательна),
//! `rgb(r, g, b)`, `rgba(r, g, b, a)` и просто `r, g, b[, a]` / `r g b`.
//! Альфа в `rgba()` — доля 0..1 или проценты (`50%`).

/// Разобранный цвет; `alpha: None` — в тексте прозрачности не было.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedColor {
    pub rgb: [u8; 3],
    pub alpha: Option<u8>,
}

#[must_use]
pub fn parse(text: &str) -> Option<ParsedColor> {
    let t = text.trim();
    parse_hex(t).or_else(|| parse_channels(t))
}

/// Короткая запись `#RGB`/`#RGBA` — при наборе это ещё не дописанный полный hex.
#[must_use]
pub fn is_short_hex(text: &str) -> bool {
    let t = text.trim();
    let digits = t.strip_prefix('#').unwrap_or(t);
    matches!(digits.len(), 3 | 4) && digits.chars().all(|c| c.is_ascii_hexdigit())
}

/// `#RRGGBB`, а при неполной непрозрачности — `#RRGGBBAA`.
#[must_use]
pub fn format_hex([r, g, b, a]: [u8; 4]) -> String {
    if a == u8::MAX { format!("#{r:02X}{g:02X}{b:02X}") } else { format!("#{r:02X}{g:02X}{b:02X}{a:02X}") }
}

fn parse_hex(t: &str) -> Option<ParsedColor> {
    let digits = t.strip_prefix('#').unwrap_or(t);
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let nibble = |i: usize| u8::from_str_radix(&digits[i..=i], 16).ok().map(|v| v * 17);
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    match digits.len() {
        3 => Some(ParsedColor { rgb: [nibble(0)?, nibble(1)?, nibble(2)?], alpha: None }),
        4 => Some(ParsedColor { rgb: [nibble(0)?, nibble(1)?, nibble(2)?], alpha: Some(nibble(3)?) }),
        6 => Some(ParsedColor { rgb: [byte(0)?, byte(2)?, byte(4)?], alpha: None }),
        8 => Some(ParsedColor { rgb: [byte(0)?, byte(2)?, byte(4)?], alpha: Some(byte(6)?) }),
        _ => None,
    }
}

/// `rgb(…)`, `rgba(…)` или голые каналы через запятую/пробел.
fn parse_channels(t: &str) -> Option<ParsedColor> {
    let lower = t.to_ascii_lowercase();
    let inner = ["rgba(", "rgb("]
        .iter()
        .find_map(|p| lower.strip_prefix(p).and_then(|rest| rest.strip_suffix(')')))
        .unwrap_or(&lower);
    let parts: Vec<&str> =
        inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|s| !s.is_empty()).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let channel = |s: &str| s.parse::<u8>().ok();
    let rgb = [channel(parts[0])?, channel(parts[1])?, channel(parts[2])?];
    let alpha = match parts.get(3) {
        Some(a) => Some(parse_alpha(a)?),
        None => None,
    };
    Some(ParsedColor { rgb, alpha })
}

fn parse_alpha(s: &str) -> Option<u8> {
    let fraction = match s.strip_suffix('%') {
        Some(percent) => percent.parse::<f32>().ok()? / 100.0,
        None => s.parse::<f32>().ok()?,
    };
    if !(0.0..=1.0).contains(&fraction) {
        return None;
    }
    // Доля 0..1 → 0..255 без выхода за границы.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some((fraction * 255.0).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn color(rgb: [u8; 3], alpha: Option<u8>) -> Option<ParsedColor> {
        Some(ParsedColor { rgb, alpha })
    }

    #[test]
    fn hex_forms() {
        assert_eq!(parse("#D13A3A"), color([0xD1, 0x3A, 0x3A], None));
        assert_eq!(parse("  d13a3a "), color([0xD1, 0x3A, 0x3A], None));
        assert_eq!(parse("#fff"), color([255, 255, 255], None));
        assert_eq!(parse("#f008"), color([255, 0, 0], Some(0x88)));
        assert_eq!(parse("#11223380"), color([0x11, 0x22, 0x33], Some(0x80)));
        assert_eq!(parse("#D13A3"), None);
        assert_eq!(parse("#GG0000"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn channel_forms() {
        assert_eq!(parse("rgb(251, 140, 0)"), color([251, 140, 0], None));
        assert_eq!(parse("RGBA(10,20,30,0.5)"), color([10, 20, 30], Some(128)));
        assert_eq!(parse("rgb(10 20 30 / 50%)"), color([10, 20, 30], Some(128)));
        assert_eq!(parse("1, 2, 3"), color([1, 2, 3], None));
        assert_eq!(parse("1 2 3 1"), color([1, 2, 3], Some(255)));
        assert_eq!(parse("rgb(300, 0, 0)"), None);
        assert_eq!(parse("rgba(1, 2, 3, 2)"), None);
        assert_eq!(parse("1, 2"), None);
    }

    #[test]
    fn short_hex_is_detected() {
        assert!(is_short_hex("#3A7"));
        assert!(is_short_hex("3A7B"));
        assert!(!is_short_hex("3A7BD5"));
        assert!(!is_short_hex("rgb"));
    }

    #[test]
    fn hex_output() {
        assert_eq!(format_hex([0xD1, 0x3A, 0x3A, 255]), "#D13A3A");
        assert_eq!(format_hex([0xD1, 0x3A, 0x3A, 0x80]), "#D13A3A80");
        let back = parse(&format_hex([1, 2, 3, 4])).unwrap();
        assert_eq!((back.rgb, back.alpha), ([1, 2, 3], Some(4)));
    }
}
