use std::collections::HashSet;

use crate::{PartId, Project, SlotVec};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("контейнер `{0}` пуст или не начинается со служебного слота 0")]
    MissingReservedSlot(String),
    #[error(
        "контейнер `{container}`, слот {idx}: чётность версии не совпадает с наличием значения"
    )]
    SlotParity { container: String, idx: usize },
    #[error("ссылка на несуществующую часть {0:?}")]
    DanglingPart(PartId),
    #[error("часть {child:?} не согласована с родителем: parent/children/roots расходятся")]
    InconsistentTree { child: PartId },
    #[error("состояние `{state}`: ключи дорожки части {idx} не отсортированы или повторяются")]
    UnsortedKeys { state: String, idx: usize },
    #[error("состояние `{0}`: длина должна быть не меньше 1")]
    EmptyState(String),
}

impl Project {
    /// Проверяет инварианты, без которых UKeyAnimate не откроет файл.
    pub fn validate(&self) -> Result<(), ValidationError> {
        let parts = &self.rig.parts;
        check_slots(parts, "rig.parts")?;

        for state in &self.rig.states {
            if state.length == 0 {
                return Err(ValidationError::EmptyState(state.name.clone()));
            }
            check_slots(&state.overrides, &format!("{}.overrides", state.name))?;
            check_slots(&state.tracks, &format!("{}.tracks", state.name))?;
            for (id, tracks) in state.tracks.iter() {
                let sorted = is_strictly_sorted(tracks.pos.keys.iter().map(|k| k.frame))
                    && is_strictly_sorted(tracks.rot.keys.iter().map(|k| k.frame))
                    && is_strictly_sorted(tracks.scale.keys.iter().map(|k| k.frame))
                    && is_strictly_sorted(tracks.fx.keys.iter().map(|k| k.frame));
                if !sorted {
                    return Err(ValidationError::UnsortedKeys {
                        state: state.name.clone(),
                        idx: id.idx as usize,
                    });
                }
            }
        }

        // Каждая часть ровно один раз встречается в `roots` или в `children` своего родителя.
        let mut listed = HashSet::new();
        for &root in &self.rig.roots {
            let part = parts.get(root).ok_or(ValidationError::DanglingPart(root))?;
            if part.parent.is_some() || !listed.insert(root) {
                return Err(ValidationError::InconsistentTree { child: root });
            }
        }
        for (id, part) in parts.iter() {
            for &child in &part.children {
                let child_part = parts
                    .get(child)
                    .ok_or(ValidationError::DanglingPart(child))?;
                if child_part.parent != Some(id) || !listed.insert(child) {
                    return Err(ValidationError::InconsistentTree { child });
                }
            }
        }
        if let Some((orphan, _)) = parts.iter().find(|(id, _)| !listed.contains(id)) {
            return Err(ValidationError::InconsistentTree { child: orphan });
        }
        Ok(())
    }
}

fn check_slots<T>(slots: &SlotVec<T>, name: &str) -> Result<(), ValidationError> {
    match slots.slots().first() {
        Some(first) if first.version == 0 && first.value.is_none() => {}
        _ => return Err(ValidationError::MissingReservedSlot(name.to_owned())),
    }
    for (idx, slot) in slots.slots().iter().enumerate() {
        if slot.is_occupied() != slot.value.is_some() {
            return Err(ValidationError::SlotParity {
                container: name.to_owned(),
                idx,
            });
        }
    }
    Ok(())
}

fn is_strictly_sorted(frames: impl Iterator<Item = u32>) -> bool {
    let mut prev: Option<u32> = None;
    for frame in frames {
        if prev.is_some_and(|p| p >= frame) {
            return false;
        }
        prev = Some(frame);
    }
    true
}
