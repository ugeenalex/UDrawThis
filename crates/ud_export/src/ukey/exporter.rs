use crate::slug::slug;
use crate::{CroppedSprite, ExportError, ExportReport, Exporter, rasterize_layer, write_atomic};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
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

/// Файл компаньона в папке спрайтов. UKeyAnimate стирает незнакомые поля
/// `.ukey`, поэтому то, что нужно только UDrawThis, хранится отдельно.
const SIDECAR: &str = "udrawthis.json";

/// Где на холсте лежали спрайты при прошлом экспорте: по сдвигу обрезки
/// при повторном экспорте поправляются pivot и всё, что в координатах картинки.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Sidecar {
    /// Ключ слоя → левый верхний угол его PNG на холсте.
    #[serde(default)]
    offsets: BTreeMap<u64, [u32; 2]>,
    /// Ключ папки → её часть-родитель (у группы нет спрайта, по нему её не найти).
    #[serde(default)]
    folders: BTreeMap<u64, PartId>,
    /// Слои, которые были масками: сняли маску здесь — она снимается и в проекте, а маску,
    /// назначенную в UKeyAnimate, экспорт не трогает.
    #[serde(default)]
    masks: BTreeSet<u64>,
}

impl Sidecar {
    /// Файла нет или он испорчен — как экспорт до 0.8.2: спрайты размером с холст, смещение 0.
    fn load(path: &Path) -> Self {
        fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }
}

/// Слой, подготовленный к записи.
struct PreparedLayer<'a> {
    id: NodeId,
    name: &'a str,
    visible: bool,
    opacity: f32,
    /// Папка или слой, в котором лежит слой: его часть станет родителем.
    folder: Option<NodeId>,
    mask: bool,
    sprite: String,
    image: CroppedSprite,
}

/// Папка, подготовленная к записи: часть-группа без картинки.
struct PreparedFolder<'a> {
    id: NodeId,
    name: &'a str,
    visible: bool,
    opacity: f32,
    folder: Option<NodeId>,
    /// Габариты картинок всех слоёв папки на холсте: центр — точка вращения.
    bounds: [f32; 4],
}

/// Что вносится в риг, в прямом порядке обхода (папка раньше своего содержимого).
enum Prepared<'a> {
    Folder(PreparedFolder<'a>),
    Layer(PreparedLayer<'a>),
}

impl Prepared<'_> {
    const fn folder(&self) -> Option<NodeId> {
        match self {
            Self::Folder(f) => f.folder,
            Self::Layer(l) => l.folder,
        }
    }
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

        let abs_sprite_dir = project_dir.join(&sprite_dir);
        let sidecar_path = abs_sprite_dir.join(SIDECAR);
        let mut sidecar = Sidecar::load(&sidecar_path);

        let items = prepare(doc, &sprite_dir, &mut report)?;
        let (previous_sprites, folders) = merge(&mut project, &items, &sprite_dir, &sidecar, &mut report);
        format::validate(&project).map_err(ExportError::UkeyInvalid)?;
        sidecar.folders = folders;
        sidecar.masks.clear();

        fs::create_dir_all(&abs_sprite_dir).map_err(ExportError::io(&abs_sprite_dir))?;
        let layers = items.iter().filter_map(|item| match item {
            Prepared::Layer(layer) => Some(layer),
            Prepared::Folder(_) => None,
        });
        for layer in layers {
            let file = project_dir.join(&layer.sprite);
            write_atomic(&file, &layer.image.png)?;
            report.files.push(file);
            sidecar.offsets.insert(layer.id.raw(), layer.image.offset);
            if layer.mask {
                sidecar.masks.insert(layer.id.raw());
            }
        }
        write_atomic(&sidecar_path, serde_json::to_string_pretty(&sidecar)?.as_bytes())?;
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

/// Слои и папки документа для экспорта. Папка становится частью-группой,
/// её слои — дочерними частями; пустые папки и референсы пропускаются.
fn prepare<'a>(
    doc: &'a Document,
    sprite_dir: &str,
    report: &mut ExportReport,
) -> Result<Vec<Prepared<'a>>, ExportError> {
    fn walk<'a>(
        doc: &'a Document,
        ids: &[NodeId],
        exported: &[NodeId],
        sprite_dir: &str,
        report: &mut ExportReport,
        out: &mut Vec<Prepared<'a>>,
    ) -> Result<(), ExportError> {
        for &id in ids {
            let Some(node) = doc.node(id) else { continue };
            let folder = node.parent.filter(|p| doc.node(*p).is_some_and(ud_model::Node::is_layer));
            if node.blend != BlendMode::Normal && (node.is_folder() || exported.contains(&id)) {
                report.warnings.push(format!(
                    "режим «{}» слоя «{}» в .ukey не переносится",
                    node.blend.label(),
                    node.name
                ));
            }
            if node.is_folder() {
                let at = out.len();
                walk(doc, node.children(), exported, sprite_dir, report, out)?;
                let bounds = out[at..]
                    .iter()
                    .filter_map(|item| match item {
                        Prepared::Layer(l) => Some(sprite_rect(&l.image)),
                        Prepared::Folder(_) => None,
                    })
                    .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
                // Папка без экспортируемых слоёв (пустая, референсы) части не даёт.
                if let Some(bounds) = bounds {
                    let item = PreparedFolder {
                        id,
                        name: &node.name,
                        visible: node.visible,
                        opacity: node.opacity,
                        folder,
                        bounds,
                    };
                    out.insert(at, Prepared::Folder(item));
                }
            } else if exported.contains(&id) {
                out.push(Prepared::Layer(PreparedLayer {
                    id,
                    name: &node.name,
                    visible: node.visible,
                    opacity: node.opacity,
                    folder,
                    mask: node.is_mask(),
                    sprite: format!("{sprite_dir}/{}_{}.png", id.raw(), slug(&node.name)),
                    image: rasterize_layer(doc, id)?.cropped(&node.name)?,
                }));
                // вложенные в слой — его дочерние части
                walk(doc, node.children(), exported, sprite_dir, report, out)?;
            }
        }
        Ok(())
    }
    let exported = doc.export_layers();
    let mut out = Vec::new();
    walk(doc, doc.layers(), &exported, sprite_dir, report, &mut out)?;
    Ok(out)
}

/// Прямоугольник картинки на холсте: `[x0, y0, x1, y1]`.
#[allow(clippy::cast_precision_loss)]
fn sprite_rect(image: &CroppedSprite) -> [f32; 4] {
    let ([x, y], [w, h]) = (image.offset.map(|v| v as f32), image.size.map(|v| v as f32));
    [x, y, x + w, y + h]
}

/// Сдвиг пространства части относительно мира: мировая точка = локальная + сдвиг.
/// Повороты и масштабы родителей не учитываются: части-папки их не получают при экспорте.
fn space_offset(rig: &format::Rig, mut part: Option<PartId>) -> [f32; 2] {
    let mut offset = [0.0, 0.0];
    while let Some(p) = part.and_then(|id| rig.get(id)) {
        offset[0] += p.base.pos[0] - p.pivot[0];
        offset[1] += p.base.pos[1] - p.pivot[1];
        part = p.parent;
    }
    offset
}

/// Добавляет часть в конец детей родителя (или корней).
fn attach(rig: &mut format::Rig, id: PartId, parent: Option<PartId>) {
    let list = match parent.and_then(|p| rig.get_mut(p)) {
        Some(p) => &mut p.children,
        None => &mut rig.roots,
    };
    if !list.contains(&id) {
        list.push(id);
    }
}

/// Переносит существующую часть к другому родителю (слой положили в папку или вынули
/// из неё), сохраняя её место в мире: анимация — смещения от эталона и не меняется.
fn ensure_parent(rig: &mut format::Rig, id: PartId, parent: Option<PartId>) {
    let Some(old) = rig.get(id).map(|p| p.parent) else { return };
    if old == parent || parent == Some(id) {
        return;
    }
    let (from, to) = (space_offset(rig, old), space_offset(rig, parent));
    match old.and_then(|p| rig.get_mut(p)) {
        Some(p) => p.children.retain(|&c| c != id),
        None => rig.roots.retain(|&c| c != id),
    }
    if let Some(part) = rig.get_mut(id) {
        part.parent = parent;
        part.base.pos[0] += from[0] - to[0];
        part.base.pos[1] += from[1] - to[1];
    }
    attach(rig, id, parent);
}

/// Эффект прозрачности для новой части.
fn alpha_extra(opacity: f32) -> Map<String, Value> {
    let mut extra = Map::new();
    if opacity < 1.0 {
        extra.insert("effect".into(), json!({ "alpha_on": true, "alpha": opacity }));
    }
    extra
}

/// Ключ слоя из пути спрайта `<dir>/<id>_<slug>.png`.
fn layer_key(sprite: &str, sprite_dir: &str) -> Option<u64> {
    let file = sprite.strip_prefix(sprite_dir)?.strip_prefix('/')?;
    file.split_once('_')?.0.parse().ok()
}

/// Вносит слои и папки в проект. Возвращает пути спрайтов, которые больше не
/// нужны, и части папок для файла компаньона.
fn merge(
    project: &mut Project,
    items: &[Prepared<'_>],
    sprite_dir: &str,
    sidecar: &Sidecar,
    report: &mut ExportReport,
) -> (Vec<String>, BTreeMap<u64, PartId>) {
    let origin = project.canvas.origin;
    let mut stale = Vec::new();
    let mut folders = BTreeMap::new();
    let mut parts: HashMap<NodeId, PartId> = HashMap::new();
    let mut next_z = project.rig.iter().map(|(_, p)| p.z + 1).max().unwrap_or(0);

    for item in items {
        let parent = item.folder().and_then(|f| parts.get(&f).copied());
        match item {
            Prepared::Folder(folder) => {
                let key = folder.id.raw();
                let existing = sidecar
                    .folders
                    .get(&key)
                    .copied()
                    .filter(|&id| project.rig.get(id).is_some_and(|p| p.sprite.is_none()));
                let id = if let Some(id) = existing {
                    ensure_parent(&mut project.rig, id, parent);
                    if let Some(part) = project.rig.get_mut(id) {
                        part.name = folder.name.to_owned();
                    }
                    report.updated += 1;
                    id
                } else {
                    // Локальные координаты группы — пиксели холста, pivot — центр её слоёв.
                    let [x0, y0, x1, y1] = folder.bounds;
                    let pivot = [f32::midpoint(x0, x1), f32::midpoint(y0, y1)];
                    let space = space_offset(&project.rig, parent);
                    let id = project.rig.insert(Part {
                        name: folder.name.to_owned(),
                        parent,
                        children: Vec::new(),
                        sprite: None,
                        pivot,
                        base: Transform::at([pivot[0] - origin[0] - space[0], pivot[1] - origin[1] - space[1]]),
                        z: next_z,
                        visible: folder.visible,
                        extra: alpha_extra(folder.opacity),
                    });
                    attach(&mut project.rig, id, parent);
                    next_z += 1;
                    report.created += 1;
                    id
                };
                parts.insert(folder.id, id);
                folders.insert(key, id);
            }
            Prepared::Layer(layer) => {
                let key = layer.id.raw();
                let existing = project
                    .rig
                    .iter()
                    .find(|(_, part)| part.sprite.as_deref().and_then(|s| layer_key(s, sprite_dir)) == Some(key))
                    .map(|(id, _)| id);

                if let Some(id) = existing {
                    // Анимационные данные (pivot, base, z, эффекты) принадлежат UKeyAnimate. Меняется
                    // только привязка к картинке, если рисунок сдвинул границы обрезки, и родитель.
                    let [ox, oy] = sidecar.offsets.get(&key).copied().unwrap_or([0, 0]);
                    let [nx, ny] = layer.image.offset;
                    #[allow(clippy::cast_precision_loss)]
                    let shift = [ox as f32 - nx as f32, oy as f32 - ny as f32];
                    shift_image_space(&mut project.rig, id, shift);
                    ensure_parent(&mut project.rig, id, parent);
                    let Some(part) = project.rig.get_mut(id) else { continue };
                    part.name = layer.name.to_owned();
                    if layer.mask {
                        part.extra.insert("mask".into(), Value::Bool(true));
                    } else if sidecar.masks.contains(&key) {
                        part.extra.remove("mask");
                    }
                    if part.sprite.as_deref() != Some(layer.sprite.as_str()) {
                        stale.extend(part.sprite.replace(layer.sprite.clone()));
                    }
                    parts.insert(layer.id, id);
                    report.updated += 1;
                    continue;
                }

                // Картинка обрезана по рисунку: её левый верхний угол лежит на холсте в `offset`,
                // то есть в мировой точке offset − origin. Pivot — центр картинки в её пикселях.
                // M = T(pos)·T(−pivot) ⇒ pos = offset + pivot − origin − сдвиг пространства родителя.
                let [x0, y0, x1, y1] = sprite_rect(&layer.image);
                let pivot = [(x1 - x0) / 2.0, (y1 - y0) / 2.0];
                let space = space_offset(&project.rig, parent);
                let id: PartId = project.rig.insert(Part {
                    name: layer.name.to_owned(),
                    parent,
                    children: Vec::new(),
                    sprite: Some(layer.sprite.clone()),
                    pivot,
                    base: Transform::at([x0 + pivot[0] - origin[0] - space[0], y0 + pivot[1] - origin[1] - space[1]]),
                    z: next_z,
                    visible: layer.visible,
                    extra: {
                        let mut extra = alpha_extra(layer.opacity);
                        if layer.mask {
                            extra.insert("mask".into(), Value::Bool(true));
                        }
                        extra
                    },
                });
                parts.insert(layer.id, id);
                attach(&mut project.rig, id, parent);
                next_z += 1;
                report.created += 1;
            }
        }
    }
    (stale, folders)
}

/// Картинка части сдвинулась внутри холста: точка, бывшая в пикселе `q`, теперь
/// в `q + shift`. Pivot, градиентная маска и `base.pos` детей (они в пикселях
/// картинки родителя) сдвигаются так же, и часть остаётся на месте во всех
/// позах: ключи анимации — смещения от эталона и не меняются.
fn shift_image_space(rig: &mut format::Rig, id: PartId, shift: [f32; 2]) {
    if shift == [0.0, 0.0] {
        return;
    }
    let add = |p: &mut [f32; 2]| {
        p[0] += shift[0];
        p[1] += shift[1];
    };
    let Some(part) = rig.get_mut(id) else { return };
    add(&mut part.pivot);
    if let Some(gradient) = part.extra.get_mut("effect").and_then(|e| e.get_mut("gradient")).filter(|g| g.is_object()) {
        // Значения по умолчанию из §8 спецификации.
        for (key, default) in [("from", [0.0, 0.0]), ("to", [0.0, 50.0])] {
            let mut point =
                gradient.get(key).and_then(|v| serde_json::from_value::<[f32; 2]>(v.clone()).ok()).unwrap_or(default);
            add(&mut point);
            gradient[key] = json!(point);
        }
    }
    let children = part.children.clone();
    for child in children {
        if let Some(c) = rig.get_mut(child) {
            add(&mut c.base.pos);
        }
    }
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
