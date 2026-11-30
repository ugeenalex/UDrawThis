use serde::{Deserialize, Serialize};

/// Ключ части: индекс слота и его версия. Сравнивается по обоим полям.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PartId {
    pub idx: u32,
    pub version: u32,
}

/// Слот контейнера `slotmap`: нечётная версия ⇔ слот занят.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot<T> {
    pub value: Option<T>,
    pub version: u32,
}

impl<T> Slot<T> {
    pub const fn empty() -> Self {
        Self {
            value: None,
            version: 0,
        }
    }

    pub const fn is_occupied(&self) -> bool {
        self.version % 2 == 1
    }
}

/// Массив слотов. Используется и для `SlotMap` (`rig.parts`), и для `SecondaryMap`
/// (`overrides`, `tracks`): в обоих случаях индекс массива равен `idx` части.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SlotVec<T>(pub Vec<Slot<T>>);

impl<T> Default for SlotVec<T> {
    /// Пустой контейнер всё равно содержит служебный слот 0.
    fn default() -> Self {
        Self(vec![Slot::empty()])
    }
}

impl<T> SlotVec<T> {
    pub fn slots(&self) -> &[Slot<T>] {
        &self.0
    }

    /// Значение по ключу, если версия слота совпадает с версией ключа.
    pub fn get(&self, id: PartId) -> Option<&T> {
        self.0
            .get(id.idx as usize)
            .filter(|slot| slot.version == id.version)
            .and_then(|slot| slot.value.as_ref())
    }

    pub fn get_mut(&mut self, id: PartId) -> Option<&mut T> {
        self.0
            .get_mut(id.idx as usize)
            .filter(|slot| slot.version == id.version)
            .and_then(|slot| slot.value.as_mut())
    }

    /// Все занятые слоты с их ключами.
    pub fn iter(&self) -> impl Iterator<Item = (PartId, &T)> {
        self.0.iter().enumerate().filter_map(|(idx, slot)| {
            let value = slot.value.as_ref()?;
            Some((
                PartId {
                    idx: idx as u32,
                    version: slot.version,
                },
                value,
            ))
        })
    }

    /// Добавляет значение по правилам `SlotMap`: занимает первый свободный слот
    /// (версия +1 становится нечётной) или дописывает слот с версией 1.
    pub fn insert(&mut self, value: T) -> PartId {
        let free = self
            .0
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, slot)| !slot.is_occupied())
            .map(|(idx, _)| idx);
        let idx = free.unwrap_or_else(|| {
            self.0.push(Slot::empty());
            self.0.len() - 1
        });
        let slot = &mut self.0[idx];
        slot.version += 1;
        slot.value = Some(value);
        PartId {
            idx: idx as u32,
            version: slot.version,
        }
    }

    /// Удаляет значение: слот освобождается, версия увеличивается, старый ключ становится недействительным.
    pub fn remove(&mut self, id: PartId) -> Option<T> {
        let slot = self.0.get_mut(id.idx as usize)?;
        if slot.version != id.version || !slot.is_occupied() {
            return None;
        }
        slot.version += 1;
        slot.value.take()
    }

    /// Записывает значение в `SecondaryMap` под ключом части.
    pub fn set_secondary(&mut self, id: PartId, value: T) {
        let idx = id.idx as usize;
        while self.0.len() <= idx {
            self.0.push(Slot::empty());
        }
        self.0[idx] = Slot {
            value: Some(value),
            version: id.version,
        };
    }
}
