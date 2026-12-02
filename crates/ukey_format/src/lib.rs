//! Типизированная модель формата проекта UKeyAnimate `.ukey` (версия 1,
//! спецификация — `docs/UKEY_FORMAT.md`). Поля, которые компаньону не нужны,
//! собираются в `extra` и записываются обратно как есть. Крейт не зависит
//! от UDrawThis и может подключаться самой UKeyAnimate.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const FORMAT_VERSION: u32 = 1;

type Extra = Map<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub fps: u32,
    #[serde(default)]
    pub canvas: Canvas,
    #[serde(default = "default_true")]
    pub export_canvas: bool,
    pub rig: Rig,
    #[serde(flatten)]
    pub extra: Extra,
}

const fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Положение мировой точки (0,0) внутри холста.
    pub origin: [f32; 2],
    #[serde(flatten)]
    pub extra: Extra,
}

impl Default for Canvas {
    fn default() -> Self {
        Self { width: 256, height: 256, origin: [128.0, 224.0], extra: Extra::new() }
    }
}

/// Ключ части в slotmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PartId {
    pub idx: u32,
    pub version: u32,
}

/// Слот slotmap: нечётная версия ⇔ занят.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot<T> {
    pub value: Option<T>,
    pub version: u32,
}

impl<T> Slot<T> {
    /// Служебный пустой слот 0.
    #[must_use]
    pub const fn reserved() -> Self {
        Self { value: None, version: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rig {
    pub parts: Vec<Slot<Part>>,
    pub roots: Vec<PartId>,
    /// Состояния компаньон не трогает: SecondaryMap может быть короче `parts`.
    pub states: Vec<Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Rig {
    #[must_use]
    pub fn get(&self, id: PartId) -> Option<&Part> {
        self.parts.get(id.idx as usize).filter(|slot| slot.version == id.version).and_then(|slot| slot.value.as_ref())
    }

    pub fn get_mut(&mut self, id: PartId) -> Option<&mut Part> {
        self.parts
            .get_mut(id.idx as usize)
            .filter(|slot| slot.version == id.version)
            .and_then(|slot| slot.value.as_mut())
    }

    /// Занимает свободный слот (версия +1) или дописывает новый с версией 1.
    pub fn insert(&mut self, part: Part) -> PartId {
        let free = self.parts.iter().enumerate().skip(1).find(|(_, s)| s.value.is_none()).map(|(i, _)| i);
        let idx = match free {
            Some(idx) => {
                let slot = &mut self.parts[idx];
                slot.version += 1;
                slot.value = Some(part);
                idx
            }
            None => {
                self.parts.push(Slot { value: Some(part), version: 1 });
                self.parts.len() - 1
            }
        };
        let idx_u32 = u32::try_from(idx).expect("число частей помещается в u32");
        PartId { idx: idx_u32, version: self.parts[idx].version }
    }

    /// Занятые слоты с их ключами.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (PartId, &mut Part)> {
        self.parts.iter_mut().enumerate().filter_map(|(idx, slot)| {
            let version = slot.version;
            let idx = u32::try_from(idx).ok()?;
            slot.value.as_mut().map(|part| (PartId { idx, version }, part))
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = (PartId, &Part)> {
        self.parts.iter().enumerate().filter_map(|(idx, slot)| {
            let idx = u32::try_from(idx).ok()?;
            slot.value.as_ref().map(|part| (PartId { idx, version: slot.version }, part))
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub pos: [f32; 2],
    pub rot: f32,
    pub scale: [f32; 2],
}

impl Transform {
    #[must_use]
    pub const fn at(pos: [f32; 2]) -> Self {
        Self { pos, rot: 0.0, scale: [1.0, 1.0] }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub parent: Option<PartId>,
    pub children: Vec<PartId>,
    pub sprite: Option<String>,
    pub pivot: [f32; 2],
    pub base: Transform,
    pub z: i32,
    pub visible: bool,
    /// `color`, `locked`, `collapsed`, `effect` и будущие поля.
    #[serde(flatten)]
    pub extra: Extra,
}

/// Проверка правил §3–§5 спецификации; без неё UKeyAnimate файл не откроет.
pub fn validate(project: &Project) -> Result<(), String> {
    if project.version != FORMAT_VERSION {
        return Err(format!("версия {}", project.version));
    }
    check_slots("rig.parts", project.rig.parts.iter().map(|s| (s.version, s.value.is_some())))?;
    for (i, state) in project.rig.states.iter().enumerate() {
        for key in ["overrides", "tracks"] {
            let Some(Value::Array(slots)) = state.get(key) else {
                return Err(format!("states[{i}].{key}: ожидается массив слотов"));
            };
            let parsed = slots.iter().map(|s| {
                let version = s.get("version").and_then(Value::as_u64).unwrap_or(u64::MAX);
                let has_value = !s.get("value").is_none_or(Value::is_null);
                (u32::try_from(version).unwrap_or(u32::MAX), has_value)
            });
            check_slots(&format!("states[{i}].{key}"), parsed)?;
        }
    }

    let rig = &project.rig;
    for &root in &rig.roots {
        let part = rig.get(root).ok_or_else(|| format!("корень {root:?} не найден"))?;
        if part.parent.is_some() {
            return Err(format!("корень «{}» имеет родителя", part.name));
        }
    }
    for (id, part) in rig.iter() {
        match part.parent {
            None if !rig.roots.contains(&id) => return Err(format!("часть «{}» не в roots", part.name)),
            Some(parent) => {
                let p = rig.get(parent).ok_or_else(|| format!("родитель части «{}» не найден", part.name))?;
                if !p.children.contains(&id) {
                    return Err(format!("часть «{}» нет среди детей родителя", part.name));
                }
            }
            None => {}
        }
        for &child in &part.children {
            let c = rig.get(child).ok_or_else(|| format!("ребёнок части «{}» не найден", part.name))?;
            if c.parent != Some(id) {
                return Err(format!("у части «{}» неверный parent", c.name));
            }
        }
    }
    Ok(())
}

fn check_slots(what: &str, mut slots: impl Iterator<Item = (u32, bool)>) -> Result<(), String> {
    match slots.next() {
        Some((0, false)) => {}
        Some(_) => return Err(format!("{what}: слот 0 должен быть {{value: null, version: 0}}")),
        None => return Err(format!("{what}: массив не может быть пустым")),
    }
    for (i, (version, occupied)) in slots.enumerate() {
        if (version % 2 == 1) != occupied {
            return Err(format!("{what}[{}]: чётность версии не совпадает с заполненностью", i + 1));
        }
    }
    Ok(())
}
