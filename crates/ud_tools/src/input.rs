use kurbo::Point;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// Событие указателя в координатах документа.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEvent {
    pub pos: Point,
    /// 0..=1; без планшета — 1.0.
    pub pressure: f32,
    /// Секунды с запуска приложения.
    pub time: f64,
    pub mods: Modifiers,
}

/// Клавиши, которые понимают инструменты.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKey {
    /// Завершить построение.
    Enter,
    /// Отменить построение.
    Escape,
    /// Удалить последний узел.
    Backspace,
    /// Удалить выделенное.
    Delete,
    /// Разрезать контур в выбранном узле.
    Split,
    /// Соединить выбранные узлы или контуры.
    Join,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    Down(PointerEvent),
    /// `pressed` — основная кнопка зажата (иначе это наведение).
    Move {
        ev: PointerEvent,
        pressed: bool,
    },
    Up(PointerEvent),
    Key(ToolKey),
}

/// Событие с позицией под 0/45/90° от `anchor`, если зажат Shift (для инструментов,
/// ставящих точки по одной). Клавиши и события без якоря — как есть.
#[must_use]
pub(crate) fn constrained_45(ev: &InputEvent, anchor: Option<kurbo::Point>) -> InputEvent {
    let fix = |p: &PointerEvent| match anchor {
        Some(a) if p.mods.shift => PointerEvent { pos: crate::snap::constrain_45(a, p.pos), ..*p },
        _ => *p,
    };
    match ev {
        InputEvent::Down(p) => InputEvent::Down(fix(p)),
        InputEvent::Up(p) => InputEvent::Up(fix(p)),
        InputEvent::Move { ev, pressed } => InputEvent::Move { ev: fix(ev), pressed: *pressed },
        InputEvent::Key(k) => InputEvent::Key(*k),
    }
}
