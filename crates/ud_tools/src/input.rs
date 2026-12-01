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
