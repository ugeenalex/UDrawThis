use crate::slug::slug;
use crate::{ExportError, ExportReport, Exporter, LayerRaster, rasterize_layer, write_atomic};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::Path;
use ud_model::{BlendMode, Document, NodeId};
use ukey_format::{self as format, Canvas, FORMAT_VERSION, Part, PartId, Project, Rig, Slot, Transform};

/// Экспорт/обновление `.ukey`.
#[derive(Debug, Clone)]
pub struct UkeyExporter {
    /// FPS для нового проекта (существующий файл сохраняет свой).
    pub fps: u32,
    /// Положение мировой (0,0) на холсте для нового проекта, в долях холста.
    /// Допущение: как у UKeyAnimate по умолчанию (128, 224) на 256×256 — «под ногами».
    pub origin_fraction: [f32; 2],
}

impl Default for UkeyExporter {
    fn default() -> Self {
        Self { fps: 12, origin_fraction: [0.5, 0.875] }
    }
}

/// Слой, подготовленный к записи.
struct PreparedLayer<'a> {
    id: NodeId,
    name: &'a str,
    visible: bool,
    opacity: f32,
    sprite: String,
    raster: LayerRaster,
}

impl Exporter for UkeyExporter {
    fn id(&self) -> &'static str {
        "ukey"
    }

    fn export(&self, doc: &Document, path: &Path) -> Result<ExportReport, ExportError> {
        let project_dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("udrawthis");
        let sprite_dir = format!("{}_parts", slug(stem));

        let mut report = ExportReport::default();
        let mut project = match fs::read(path) {
            Ok(bytes) => parse_existing(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.new_project(doc),
            Err(e) => return Err(ExportError::io(path)(e)),
        };

        let layers = prepare_layers(doc, &sprite_dir, &mut report)?;
        let previous_sprites = merge(&mut project, &layers, &sprite_dir, &mut report);
        format::validate(&project).map_err(ExportError::UkeyInvalid)?;

        let abs_sprite_dir = project_dir.join(&sprite_dir);
        fs::create_dir_all(&abs_sprite_dir).map_err(ExportError::io(&abs_sprite_dir))?;
        for layer in &layers {
            let file = project_dir.join(&layer.sprite);
            write_atomic(&file, &layer.raster.encode_png(layer.name)?)?;
            report.files.push(file);
        }
        // Слой переименовали — старый PNG больше никем не используется.
        for old in previous_sprites {
            let _ = fs::remove_file(project_dir.join(old));
        }

        write_atomic(path, serde_json::to_string_pretty(&project)?.as_bytes())?;
        report.files.push(path.to_owned());
        Ok(report)
    }
}

impl UkeyExporter {
    fn new_project(&self, doc: &Document) -> Project {
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (doc.canvas.width as f32, doc.canvas.height as f32);
        Project {
            version: FORMAT_VERSION,
            fps: self.fps.clamp(1, 120),
            canvas: Canvas {
                width: doc.canvas.width,
                height: doc.canvas.height,
                origin: [(w * self.origin_fraction[0]).round(), (h * self.origin_fraction[1]).round()],
                extra: Map::new(),
            },
            export_canvas: true,
            rig: Rig {
                parts: vec![Slot::reserved()],
                roots: Vec::new(),
                // Допущение: одно зацикленное состояние, чтобы проект сразу был пригоден для анимации.
                states: vec![json!({
                    "name": "idle", "length": 1, "looped": true,
                    "overrides": [{ "value": null, "version": 0 }],
                    "tracks": [{ "value": null, "version": 0 }],
                })],
                extra: Map::new(),
            },
            extra: Map::new(),
        }
    }
}

fn parse_existing(bytes: &[u8]) -> Result<Project, ExportError> {
    // Сначала смотрим только на версию, чтобы дать понятную ошибку на новых файлах.
    let raw: Value = serde_json::from_slice(bytes).map_err(|e| ExportError::UkeyInvalid(e.to_string()))?;
    let version = raw.get("version").and_then(Value::as_u64).unwrap_or(0);
    if version != u64::from(FORMAT_VERSION) {
        return Err(ExportError::UkeyVersion(u32::try_from(version).unwrap_or(u32::MAX)));
    }
    let project: Project = serde_json::from_value(raw).map_err(|e| ExportError::UkeyInvalid(e.to_string()))?;
    format::validate(&project).map_err(ExportError::UkeyInvalid)?;
    Ok(project)
}

fn prepare_layers<'a>(
    doc: &'a Document,
    sprite_dir: &str,
    report: &mut ExportReport,
) -> Result<Vec<PreparedLayer<'a>>, ExportError> {
    // Папки не становятся частями: слои из них идут в корень с учётом видимости папок.
    doc.drawing_layers()
        .into_iter()
        .filter_map(|id| doc.node(id).map(|node| (id, node)))
        .map(|(id, node)| {
            let (visible, opacity) = doc.effective_visibility(id);
            if node.blend != BlendMode::Normal {
                report.warnings.push(format!(
                    "режим «{}» слоя «{}» в .ukey не переносится",
                    node.blend.label(),
                    node.name
                ));
            }
            Ok(PreparedLayer {
                id,
                name: &node.name,
                visible,
                opacity,
                sprite: format!("{sprite_dir}/{}_{}.png", id.raw(), slug(&node.name)),
                raster: rasterize_layer(doc, id)?,
            })
        })
        .collect()
}

/// Ключ слоя из пути спрайта `<dir>/<id>_<slug>.png`.
fn layer_key(sprite: &str, sprite_dir: &str) -> Option<u64> {
    let file = sprite.strip_prefix(sprite_dir)?.strip_prefix('/')?;
    file.split_once('_')?.0.parse().ok()
}

/// Вносит слои в проект. Возвращает пути спрайтов, которые больше не нужны.
fn merge(
    project: &mut Project,
    layers: &[PreparedLayer<'_>],
    sprite_dir: &str,
    report: &mut ExportReport,
) -> Vec<String> {
    let origin = project.canvas.origin;
    let mut stale = Vec::new();
    let mut next_z = project.rig.iter().map(|(_, p)| p.z + 1).max().unwrap_or(0);

    for layer in layers {
        let existing = project
            .rig
            .iter_mut()
            .find(|(_, part)| part.sprite.as_deref().and_then(|s| layer_key(s, sprite_dir)) == Some(layer.id.raw()));

        if let Some((_, part)) = existing {
            // Анимационные данные (pivot, base, z, эффекты) принадлежат UKeyAnimate — не трогаем.
            part.name = layer.name.to_owned();
            if part.sprite.as_deref() != Some(layer.sprite.as_str()) {
                stale.extend(part.sprite.replace(layer.sprite.clone()));
            }
            report.updated += 1;
            continue;
        }

        // Изображение размером с холст: его левый верхний угол лежит в мировой точке −origin.
        // M = T(pos)·T(−pivot) ⇒ pos = pivot − origin.
        let pivot = layer.raster.content_center();
        let mut extra = Map::new();
        if layer.opacity < 1.0 {
            extra.insert("effect".into(), json!({ "alpha_on": true, "alpha": layer.opacity }));
        }
        let id: PartId = project.rig.insert(Part {
            name: layer.name.to_owned(),
            parent: None,
            children: Vec::new(),
            sprite: Some(layer.sprite.clone()),
            pivot,
            base: Transform::at([pivot[0] - origin[0], pivot[1] - origin[1]]),
            z: next_z,
            visible: layer.visible,
            extra,
        });
        project.rig.roots.push(id);
        next_z += 1;
        report.created += 1;
    }
    stale
}

#[cfg(test)]
mod tests {
    use super::layer_key;

    #[test]
    fn parses_layer_key_from_sprite() {
        assert_eq!(layer_key("hero_parts/12_голова.png", "hero_parts"), Some(12));
        assert_eq!(layer_key("other/12_голова.png", "hero_parts"), None);
        assert_eq!(layer_key("hero_parts/x_y.png", "hero_parts"), None);
    }
}
