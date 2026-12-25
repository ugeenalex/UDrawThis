//! Кисти Photoshop (`.abr`): отпечатки, имена, интервал и папки.
//!
//! Версии 1–2 — список кистей подряд. Версии 6–10 — секции `8BIM`: `samp` с отпечатками,
//! `desc` с настройками (дескриптор Photoshop), `phry` с папками. Повреждённая кисть
//! пропускается, остальные читаются. Кисти без отпечатка (круглые, щетина) не переносятся.

use std::collections::HashMap;

/// Сторона отпечатка в Photoshop не больше 5000.
const MAX_SIDE: i32 = 10_000;
/// Столько вложенных дескрипторов в настоящих файлах не бывает: это повреждение.
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub struct AbrBrush {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Краска 0..=255 по пикселям.
    pub mask: Vec<u8>,
    /// Шаг между отпечатками в долях диаметра.
    pub spacing: f32,
    /// Отпечаток поворачивается вслед за линией.
    pub follows_path: bool,
    /// Папка в Photoshop.
    pub folder: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Abr {
    pub brushes: Vec<AbrBrush>,
    /// Кисти без отпечатка и повреждённые.
    pub skipped: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AbrError {
    #[error("это не файл кистей Photoshop")]
    NotAbr,
    #[error("в файле нет кистей с отпечатком")]
    Empty,
}

impl AbrError {
    /// Текст для интерфейса (исходный, до перевода).
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::NotAbr => "это не файл кистей Photoshop",
            Self::Empty => "в файле нет кистей с отпечатком",
        }
    }
}

/// Чтение подряд; `None` — данные кончились.
#[derive(Clone, Copy, Debug)]
struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.data.split_at_checked(n)?;
        self.data = tail;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|[b]| b)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.array().map(i32::from_be_bytes)
    }

    fn f64(&mut self) -> Option<f64> {
        self.array().map(f64::from_be_bytes)
    }

    fn len(&mut self) -> Option<usize> {
        self.u32().and_then(|n| usize::try_from(n).ok())
    }

    /// Строка UTF-16 с длиной; завершающие нули отбрасываются.
    fn text(&mut self) -> Option<String> {
        let n = self.len()?;
        let units: Vec<u16> =
            self.take(n.checked_mul(2)?)?.as_chunks::<2>().0.iter().map(|&b| u16::from_be_bytes(b)).collect();
        Some(String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned())
    }

    /// Ключ дескриптора: длина 0 — четыре буквы.
    fn key(&mut self) -> Option<String> {
        let n = self.len()?;
        Some(String::from_utf8_lossy(self.take(if n == 0 { 4 } else { n })?).trim_end().to_owned())
    }
}

/// Значение дескриптора. Остальные типы читаются, чтобы пройти мимо них.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Object(Object),
    List(Vec<Value>),
    Number(f64),
    Text(String),
    Bool(bool),
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Object {
    class: String,
    items: HashMap<String, Value>,
}

impl Object {
    fn read(r: &mut Reader<'_>, depth: usize) -> Option<Self> {
        if depth > MAX_DEPTH {
            return None;
        }
        r.text()?;
        let class = r.key()?;
        let mut items = HashMap::new();
        for _ in 0..r.u32()? {
            let key = r.key()?;
            items.insert(key, Value::read(r, depth)?);
        }
        Some(Self { class, items })
    }

    fn object(&self, key: &str) -> Option<&Self> {
        match self.items.get(key)? {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        match self.items.get(key)? {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    fn number(&self, key: &str) -> Option<f64> {
        match self.items.get(key)? {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    fn list(&self, key: &str) -> &[Value] {
        match self.items.get(key) {
            Some(Value::List(l)) => l,
            _ => &[],
        }
    }
}

impl Value {
    fn read(r: &mut Reader<'_>, depth: usize) -> Option<Self> {
        Some(match &r.array::<4>()? {
            b"Objc" | b"GlbO" => Self::Object(Object::read(r, depth + 1)?),
            b"VlLs" => {
                if depth > MAX_DEPTH {
                    return None;
                }
                let n = r.u32()?;
                Self::List((0..n).map(|_| Self::read(r, depth + 1)).collect::<Option<_>>()?)
            }
            b"doub" => Self::Number(r.f64()?),
            b"UntF" => {
                r.take(4)?;
                Self::Number(r.f64()?)
            }
            b"UnFl" => {
                r.take(4)?;
                let n = r.len()?;
                r.take(n.checked_mul(8)?)?;
                Self::Other
            }
            b"TEXT" => Self::Text(r.text()?),
            b"long" => Self::Number(f64::from(r.i32()?)),
            b"comp" => {
                r.take(8)?;
                Self::Other
            }
            b"bool" => Self::Bool(r.u8()? != 0),
            b"enum" => {
                r.key()?;
                r.key()?;
                Self::Other
            }
            b"type" | b"GlbC" | b"Clss" => {
                r.text()?;
                r.key()?;
                Self::Other
            }
            b"tdta" | b"alis" | b"Pth " => {
                let n = r.len()?;
                r.take(n)?;
                Self::Other
            }
            // ссылки (`obj `) в кистях не встречаются, а длины у них нет
            _ => return None,
        })
    }
}

/// Отпечаток.
#[derive(Clone, Debug)]
struct Tip {
    width: u32,
    height: u32,
    mask: Vec<u8>,
}

impl Tip {
    /// Рамка, глубина, сжатие и пиксели.
    fn read(r: &mut Reader<'_>) -> Option<Self> {
        let [top, left, bottom, right] = [r.i32()?, r.i32()?, r.i32()?, r.i32()?];
        let (w, h) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
        if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
            return None;
        }
        let (width, height) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
        let bytes = match r.u16()? {
            8 => 1,
            16 => 2,
            _ => return None,
        };
        let row = width as usize * bytes;
        let rows = height as usize;
        let data = match r.u8()? {
            0 => r.take(row * rows)?.to_vec(),
            1 => unpack(r, row, rows)?,
            _ => return None,
        };
        let mask = if bytes == 1 {
            data
        } else {
            let wide: Vec<u16> = data.as_chunks::<2>().0.iter().map(|&b| u16::from_be_bytes(b)).collect();
            // Photoshop хранит 16 бит в 0..=32768; полный диапазон — у сторонних программ
            let top = if wide.iter().any(|&v| v > 32_768) { 65_535 } else { 32_768 };
            // Частное не больше 255.
            #[allow(clippy::cast_possible_truncation)]
            wide.iter().map(|&v| ((u32::from(v) * 255 + top / 2) / top) as u8).collect()
        };
        Some(Self { width, height, mask })
    }
}

/// `PackBits` построчно: сначала длины всех строк, затем сами строки.
fn unpack(r: &mut Reader<'_>, row: usize, rows: usize) -> Option<Vec<u8>> {
    let lengths: Vec<usize> = (0..rows).map(|_| r.u16().map(usize::from)).collect::<Option<_>>()?;
    let mut out = Vec::with_capacity(row * rows);
    for n in lengths {
        let mut line = Reader { data: r.take(n)? };
        let end = out.len() + row;
        while out.len() < end {
            let Some(code) = line.u8() else { break };
            match code {
                0..=127 => out.extend_from_slice(line.take(usize::from(code) + 1)?),
                128 => {}
                129..=255 => out.extend(std::iter::repeat_n(line.u8()?, 257 - usize::from(code))),
            }
        }
        out.resize(end, 0);
    }
    Some(out)
}

/// Читает файл кистей; кисти без имени зовутся по `fallback` с номером.
pub fn read(data: &[u8], fallback: &str) -> Result<Abr, AbrError> {
    let mut r = Reader { data };
    let mut abr = match r.u16() {
        Some(version @ (1 | 2)) => old(&mut r, version),
        Some(6..=10) => sections(&mut r),
        _ => None,
    }
    .ok_or(AbrError::NotAbr)?;
    abr.brushes.retain(|b| b.mask.iter().any(|&m| m > 0));
    if abr.brushes.is_empty() {
        return Err(AbrError::Empty);
    }
    for (i, brush) in abr.brushes.iter_mut().enumerate() {
        if brush.name.trim().is_empty() {
            brush.name = format!("{fallback} {}", i + 1);
        }
    }
    Ok(abr)
}

/// Версии 1 и 2 (до Photoshop 7).
fn old(r: &mut Reader<'_>, version: u16) -> Option<Abr> {
    let mut abr = Abr::default();
    for _ in 0..r.u16()? {
        let (Some(kind), Some(size)) = (r.u16(), r.len()) else { break };
        let Some(body) = r.take(size) else { break };
        match (kind == 2).then(|| old_brush(&mut Reader { data: body }, version)).flatten() {
            Some(brush) => abr.brushes.push(brush),
            None => abr.skipped += 1,
        }
    }
    Some(abr)
}

fn old_brush(r: &mut Reader<'_>, version: u16) -> Option<AbrBrush> {
    r.take(4)?;
    let spacing = f32::from(r.u16()?) / 100.0;
    let name = if version == 2 { r.text()? } else { String::new() };
    // сглаживание и рамка в 16 битах; дальше та же рамка в 32
    r.take(1 + 8)?;
    let Tip { width, height, mask } = Tip::read(r)?;
    Some(AbrBrush { name, width, height, mask, spacing, follows_path: false, folder: None })
}

/// Версии 6–10: секции `8BIM`.
fn sections(r: &mut Reader<'_>) -> Option<Abr> {
    // байты до рамки отпечатка: у подверсии 1 — рамка в 16 битах, у 2 — ещё и настройки
    let skip = match r.u16()? {
        1 => 10,
        2 => 264,
        _ => return None,
    };
    let mut abr = Abr::default();
    let mut tips: Vec<(String, Option<Tip>)> = Vec::new();
    let (mut presets, mut tree) = (Object::default(), Object::default());
    while let Some(b"8BIM") = r.array::<4>().as_ref() {
        let (Some(kind), Some(size)) = (r.array::<4>(), r.len()) else { break };
        // последняя секция бывает короче заявленного
        let size = size.min(r.data.len());
        let mut body = Reader { data: r.take(size)? };
        r.take((4 - size % 4) % 4);
        match &kind {
            b"samp" => {
                while let Some(size) = body.len() {
                    let size = size.checked_next_multiple_of(4)?.min(body.data.len());
                    let mut one = Reader { data: body.take(size)? };
                    let id = one.u8().and_then(|n| one.take(usize::from(n)));
                    let Some(id) = id.map(|b| String::from_utf8_lossy(b).into_owned()) else { continue };
                    tips.push((id, one.take(skip).and_then(|_| Tip::read(&mut one))));
                }
            }
            // перед дескриптором — его версия
            b"desc" => presets = body.u32().and_then(|_| Object::read(&mut body, 0)).unwrap_or_default(),
            b"phry" => tree = body.u32().and_then(|_| Object::read(&mut body, 0)).unwrap_or_default(),
            _ => {}
        }
    }
    let folders = folders(&tree);
    let mut used: Vec<usize> = Vec::new();
    for (i, preset) in presets.list("Brsh").iter().enumerate() {
        let Value::Object(preset) = preset else { continue };
        let shape = preset.object("Brsh");
        let data = shape.and_then(|s| s.text("sampledData"));
        let Some(at) = data.and_then(|d| tips.iter().position(|(id, _)| id == d)) else {
            abr.skipped += 1;
            continue;
        };
        used.push(at);
        let Some(tip) = &tips[at].1 else {
            abr.skipped += 1;
            continue;
        };
        let shape = shape.cloned().unwrap_or_default();
        let name = [preset.text("Nm"), shape.text("Nm")].into_iter().flatten().find(|n| !n.is_empty());
        let turn = preset.object("angleDynamics").and_then(|d| d.number("bVTy"));
        #[allow(clippy::cast_possible_truncation)]
        let spacing = shape.number("Spcn").map_or(0.25, |p| (p / 100.0) as f32);
        abr.brushes.push(AbrBrush {
            name: clean_name(name.unwrap_or_default()),
            width: tip.width,
            height: tip.height,
            mask: tip.mask.clone(),
            spacing,
            // 5 и 6 — «начальное направление» и «направление»
            follows_path: matches!(turn, Some(5.0 | 6.0)),
            folder: folders.get(i).cloned().flatten(),
        });
    }
    // отпечатки без настроек: секция `desc` не прочиталась или кисть удалена из набора
    if used.is_empty() {
        abr.skipped = tips.iter().filter(|t| t.1.is_none()).count();
        abr.brushes = tips
            .into_iter()
            .filter_map(|(_, tip)| tip)
            .map(|Tip { width, height, mask }| AbrBrush {
                name: String::new(),
                width,
                height,
                mask,
                spacing: 0.25,
                follows_path: false,
                folder: None,
            })
            .collect();
    }
    Some(abr)
}

/// Имена встроенных наборов записаны ключом перевода: `$$$/Presets/Brushes/…=Имя`.
fn clean_name(name: &str) -> String {
    let name = if name.starts_with("$$$") { name.rsplit_once('=').map_or(name, |(_, n)| n) } else { name };
    name.trim().to_owned()
}

/// Папка каждой кисти по порядку. Вложенные папки сводятся к ближайшей.
fn folders(tree: &Object) -> Vec<Option<String>> {
    let (mut open, mut out): (Vec<String>, Vec<Option<String>>) = (Vec::new(), Vec::new());
    for item in tree.list("hierarchy") {
        let Value::Object(item) = item else { continue };
        match item.class.as_str() {
            "Grup" => open.push(clean_name(item.text("Nm").unwrap_or_default())),
            "groupEnd" => drop(open.pop()),
            "preset" => out.push(open.last().filter(|n| !n.is_empty()).cloned()),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().chain([0]).collect();
        let mut out = u32::try_from(units.len()).unwrap().to_be_bytes().to_vec();
        out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        out
    }

    fn key(s: &str) -> Vec<u8> {
        if s.len() == 4 {
            return [&[0; 4], s.as_bytes()].concat();
        }
        [&u32::try_from(s.len()).unwrap().to_be_bytes(), s.as_bytes()].concat()
    }

    fn object(class: &str, items: &[(&str, &[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = [text(""), key(class), u32::try_from(items.len()).unwrap().to_be_bytes().to_vec()].concat();
        for (k, tag, value) in items {
            out.extend([key(k), tag.to_vec(), value.clone()].concat());
        }
        out
    }

    fn list(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = u32::try_from(items.len()).unwrap().to_be_bytes().to_vec();
        items.iter().for_each(|i| out.extend([b"Objc".as_slice(), i].concat()));
        out
    }

    fn section(kind: &[u8; 4], mut body: Vec<u8>) -> Vec<u8> {
        let size = u32::try_from(body.len()).unwrap().to_be_bytes();
        body.resize(body.len().next_multiple_of(4), 0);
        [b"8BIM".as_slice(), kind, &size, &body].concat()
    }

    /// Рамка `w × h`, 8 бит, строки в PackBits.
    fn tip(w: i32, h: i32, rows: &[&[u8]]) -> Vec<u8> {
        let mut out: Vec<u8> = [5, 7, 5 + h, 7 + w].iter().flat_map(|v| v.to_be_bytes()).collect();
        out.extend([0, 8, 1]);
        rows.iter().for_each(|r| out.extend(u16::try_from(r.len()).unwrap().to_be_bytes()));
        rows.iter().for_each(|r| out.extend(*r));
        out
    }

    fn sample(id: &str, tip: &[u8]) -> Vec<u8> {
        let body = [&[u8::try_from(id.len()).unwrap()], id.as_bytes(), &[0; 264], tip].concat();
        let size = u32::try_from(body.len()).unwrap().to_be_bytes();
        let mut out = [size.as_slice(), &body].concat();
        out.resize(out.len().next_multiple_of(4), 0);
        out
    }

    fn preset(name: &str, id: Option<&str>, spacing: f64, turn: i32) -> Vec<u8> {
        let percent = |v: f64| [b"#Prc".as_slice(), &v.to_be_bytes()].concat();
        let shape = match id {
            Some(id) => {
                object("sampledBrush", &[("Spcn", b"UntF", percent(spacing)), ("sampledData", b"TEXT", text(id))])
            }
            None => object("computedBrush", &[("Spcn", b"UntF", percent(spacing))]),
        };
        let angle = object("brVr", &[("bVTy", b"long", turn.to_be_bytes().to_vec())]);
        object(
            "brushPreset",
            &[
                ("Nm  ", b"TEXT", text(name)),
                ("Brsh", b"Objc", shape),
                ("useScatter", b"bool", vec![0]),
                ("BlnM", b"enum", [key("BlnM"), key("Nrml")].concat()),
                ("angleDynamics", b"Objc", angle),
            ],
        )
    }

    fn file() -> Vec<u8> {
        // 4×2: строка «255 ×4» повтором и строка «1 2 3 4» как есть
        let a = tip(4, 2, &[&[253, 255], &[3, 1, 2, 3, 4]]);
        let samples = [sample("aaaa", &a), sample("bbbbb", &tip(1, 1, &[&[0, 200]]))].concat();
        let presets = [
            preset("$$$/Presets/Brushes/Chalk=Мел", Some("aaaa"), 12.0, 6),
            preset("Круглая", None, 25.0, 0),
            preset("Точка", Some("bbbbb"), 150.0, 0),
        ];
        let version = 16_u32.to_be_bytes().to_vec();
        let tree = [
            object("Grup", &[("Nm  ", b"TEXT", text("Сухие"))]),
            object("preset", &[]),
            object("preset", &[]),
            object("groupEnd", &[]),
            object("preset", &[]),
        ];
        [
            vec![0, 10, 0, 2],
            section(b"samp", samples),
            section(b"patt", vec![1, 2, 3]),
            section(b"desc", [version.clone(), object("null", &[("Brsh", b"VlLs", list(&presets))])].concat()),
            section(b"phry", [version, object("null", &[("hierarchy", b"VlLs", list(&tree))])].concat()),
        ]
        .concat()
    }

    #[test]
    fn reads_modern_file_with_names_and_folders() {
        let abr = read(&file(), "набор").unwrap();
        assert_eq!((abr.brushes.len(), abr.skipped), (2, 1), "круглая кисть без отпечатка пропущена");
        let chalk = &abr.brushes[0];
        assert_eq!((chalk.name.as_str(), chalk.width, chalk.height), ("Мел", 4, 2));
        assert_eq!(chalk.mask, [255, 255, 255, 255, 1, 2, 3, 4]);
        assert!((chalk.spacing - 0.12).abs() < 1e-6 && chalk.follows_path);
        assert_eq!(chalk.folder.as_deref(), Some("Сухие"));
        let dot = &abr.brushes[1];
        assert_eq!((dot.name.as_str(), dot.mask.as_slice(), &dot.folder), ("Точка", [200].as_slice(), &None));
        assert!(!dot.follows_path);
    }

    #[test]
    fn reads_old_files() {
        let mut body = vec![0, 0, 0, 0, 0, 30];
        body.extend(text("Старая"));
        body.extend([0; 9]);
        body.extend(tip(2, 1, &[&[1, 9, 8]]));
        let size = u32::try_from(body.len()).unwrap().to_be_bytes();
        let data = [&[0, 2, 0, 2, 0, 1, 0, 0, 0, 2, 7, 7, 0, 2], size.as_slice(), &body].concat();
        let abr = read(&data, "").unwrap();
        assert_eq!((abr.brushes[0].name.as_str(), abr.brushes[0].mask.as_slice()), ("Старая", [9, 8].as_slice()));
        assert_eq!(abr.skipped, 1);
    }

    /// Любой обрыв и любой испорченный байт дают ошибку или меньше кистей, но не панику.
    #[test]
    fn damaged_files_do_not_panic() {
        let good = file();
        for n in 0..good.len() {
            let _ = read(&good[..n], "");
            for v in [0, 127, 255] {
                let mut bad = good.clone();
                bad[n] = v;
                let _ = read(&bad, "");
            }
        }
        assert_eq!(read(b"PNG", ""), Err(AbrError::NotAbr));
    }

    #[test]
    fn sixteen_bit_and_raw_tips() {
        let mut data: Vec<u8> = [0_i32, 0, 1, 2].iter().flat_map(|v| v.to_be_bytes()).collect();
        data.extend([0, 16, 0, 0x80, 0, 0x40, 0]);
        assert_eq!(Tip::read(&mut Reader { data: &data }).unwrap().mask, [255, 128]);
    }
}
