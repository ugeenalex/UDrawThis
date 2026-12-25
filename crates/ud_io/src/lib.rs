//! Собственный формат `.udt`: zip-архив с `mimetype`, `document.ron` и
//! `assets/` — исходными файлами картинок (`assets/<ключ>.<png|jpg>`).
//! Версия схемы хранится в заголовке; файл более новой версии не открывается.

pub mod abr;

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use ud_model::{Document, DocumentError, ImageAsset, ImageId, Pixels};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const EXTENSION: &str = "udt";
pub const MIME_TYPE: &str = "application/x-udrawthis";
pub const FORMAT_VERSION: u32 = 1;

const MIMETYPE_ENTRY: &str = "mimetype";
const DOCUMENT_ENTRY: &str = "document.ron";
const ASSETS_DIR: &str = "assets";
/// Большая сторона картинки при импорте: больше не держит атлас GPU и не нужно для обрисовки.
pub const MAX_IMAGE_SIDE: u32 = 4096;

#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("ошибка файла: {0}")]
    Fs(#[from] std::io::Error),
    #[error("повреждённый архив: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("не удалось записать документ: {0}")]
    Serialize(#[from] ron::Error),
    #[error("не удалось прочитать документ: {0}")]
    Deserialize(#[from] ron::error::SpannedError),
    #[error("это не файл UDrawThis")]
    NotUdt,
    #[error("файл создан более новой версией UDrawThis (формат {found}, поддерживается {FORMAT_VERSION})")]
    UnsupportedVersion { found: u32 },
    #[error("документ повреждён: {0}")]
    Invalid(#[from] DocumentError),
    #[error("не удалось прочитать картинку: {0}")]
    Image(#[from] image::ImageError),
    #[error("в файле нет картинки {0}")]
    MissingAsset(ImageId),
}

fn asset_entry(id: ImageId, format: &str) -> String {
    format!("{ASSETS_DIR}/{}.{format}", id.raw())
}

/// Читает PNG или JPEG в картинку документа. Картинка больше `max_side`
/// уменьшается и хранится как PNG; иначе исходный файл сохраняется как есть.
pub fn decode_image(name: &str, bytes: Vec<u8>, max_side: u32) -> Result<ImageAsset, IoError> {
    let format = image::guess_format(&bytes)?;
    let ext = match format {
        image::ImageFormat::Png => "png",
        image::ImageFormat::Jpeg => "jpg",
        other => return Err(image::ImageError::Unsupported(image::error::ImageFormatHint::Exact(other).into()).into()),
    };
    let mut decoded = image::load_from_memory_with_format(&bytes, format)?;
    let (source, ext): (Arc<[u8]>, &str) = if decoded.width().max(decoded.height()) > max_side {
        decoded = decoded.resize(max_side, max_side, image::imageops::FilterType::Triangle);
        let mut png = std::io::Cursor::new(Vec::new());
        decoded.write_to(&mut png, image::ImageFormat::Png)?;
        (png.into_inner().into(), "png")
    } else {
        (bytes.into(), ext)
    };
    Ok(ImageAsset::new(name, ext, source, premultiplied(&decoded.into_rgba8())))
}

/// Картинка документа из маски краски (отпечаток кисти): чёрная, непрозрачна там, где 255.
pub fn mask_image(name: &str, width: u32, height: u32, mask: &[u8], max_side: u32) -> Result<ImageAsset, IoError> {
    let mask = image::GrayImage::from_fn(width, height, |x, y| {
        let i = y as usize * width as usize + x as usize;
        image::Luma([mask.get(i).copied().unwrap_or(0)])
    });
    // уменьшается маска, а не готовая картинка: сжимать PNG из миллионов точек незачем
    let mask = if width.max(height) > max_side {
        image::DynamicImage::from(mask).resize(max_side, max_side, image::imageops::FilterType::Triangle).into_luma8()
    } else {
        mask
    };
    let img = image::RgbaImage::from_fn(mask.width(), mask.height(), |x, y| {
        image::Rgba([0, 0, 0, mask.get_pixel(x, y).0[0]])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png)?;
    decode_image(name, png.into_inner(), max_side)
}

/// RGBA8 с премультиплицированной альфой: так пиксели читают оба рендера без копий.
fn premultiplied(rgba: &image::RgbaImage) -> Pixels {
    let mut data = rgba.as_raw().clone();
    for px in data.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        for c in &mut px[..3] {
            // (c·a + 127) / 255 не превышает 255.
            #[allow(clippy::cast_possible_truncation)]
            let v = ((u16::from(*c) * a + 127) / 255) as u8;
            *c = v;
        }
    }
    Pixels::new(rgba.width(), rgba.height(), data).expect("размер буфера совпадает с картинкой")
}

#[derive(Serialize)]
struct FileOut<'a> {
    format_version: u32,
    generator: Cow<'a, str>,
    document: &'a Document,
}

#[derive(Deserialize)]
struct FileIn {
    format_version: u32,
    document: Document,
}

/// Сохраняет атомарно: пишет во временный файл рядом и переименовывает.
/// Картинки и кисти, от которых отказались (отменённая вставка, удалённая фигура), в файл не идут.
pub fn save(doc: &Document, path: &Path) -> Result<(), IoError> {
    write(&doc.without_unused(), path)
}

/// Сохраняет библиотеку кистей: все кисти, хотя фигур с ними в ней нет.
pub fn save_library(doc: &Document, path: &Path) -> Result<(), IoError> {
    write(&doc.without_unused_images(), path)
}

fn write(doc: &Document, path: &Path) -> Result<(), IoError> {
    let body = ron::ser::to_string_pretty(
        &FileOut {
            format_version: FORMAT_VERSION,
            generator: Cow::Borrowed(concat!("UDrawThis ", env!("CARGO_PKG_VERSION"))),
            document: doc,
        },
        ron::ser::PrettyConfig::default(),
    )?;

    let tmp = tmp_path(path);
    let result = write_zip(&tmp, &body, doc).and_then(|()| fs::rename(&tmp, path).map_err(IoError::from));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_zip(path: &Path, body: &str, doc: &Document) -> Result<(), IoError> {
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(BufWriter::new(File::create(path)?));
    zip.start_file(MIMETYPE_ENTRY, stored)?;
    zip.write_all(MIME_TYPE.as_bytes())?;
    zip.start_file(DOCUMENT_ENTRY, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated))?;
    zip.write_all(body.as_bytes())?;
    // PNG и JPEG уже сжаты: повторное сжатие только тратит время.
    for (id, asset) in doc.images() {
        zip.start_file(asset_entry(id, &asset.format), stored)?;
        zip.write_all(&asset.source)?;
    }
    // на диск до переименования: иначе после сбоя питания на месте файла мог бы остаться пустой
    zip.finish()?.into_inner().map_err(std::io::IntoInnerError::into_error)?.sync_all()?;
    Ok(())
}

pub fn load(path: &Path) -> Result<Document, IoError> {
    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?)).map_err(|_| IoError::NotUdt)?;

    let mut mime = String::new();
    zip.by_name(MIMETYPE_ENTRY).map_err(|_| IoError::NotUdt)?.read_to_string(&mut mime)?;
    if mime.trim() != MIME_TYPE {
        return Err(IoError::NotUdt);
    }

    let mut body = String::new();
    zip.by_name(DOCUMENT_ENTRY)?.read_to_string(&mut body)?;
    let file: FileIn = ron::from_str(&body)?;
    if file.format_version > FORMAT_VERSION {
        return Err(IoError::UnsupportedVersion { found: file.format_version });
    }
    let mut doc = file.document;
    doc.validate()?;
    doc.restore_angles();
    let images: Vec<(ImageId, String, String)> =
        doc.images().map(|(id, a)| (id, a.name.clone(), asset_entry(id, &a.format))).collect();
    for (id, name, entry) in images {
        let mut bytes = Vec::new();
        zip.by_name(&entry).map_err(|_| IoError::MissingAsset(id))?.read_to_end(&mut bytes)?;
        // Размер не трогаем: текстуры заданы в пикселях сохранённой картинки.
        let asset = decode_image(&name, bytes, u32::MAX)?;
        if let Some(slot) = doc.image_mut(id) {
            *slot = asset;
        }
    }
    Ok(doc)
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;
    use ud_model::command::AddNode;
    use ud_model::{BezierNode, BezierPath, Geometry, History, Node, StrokeSample, Style};

    #[test]
    fn roundtrip_preserves_document() {
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let fitted = BezierPath {
            nodes: vec![BezierNode::corner(Point::ZERO), BezierNode::smooth(Point::new(5.0, 5.0), (1.0, 0.0).into())],
            closed: false,
        };
        let geom = Geometry::Freehand {
            samples: vec![StrokeSample { pos: Point::ZERO, pressure: 0.7, t: 0.0 }],
            smoothing: 0.5,
            fitted,
        };
        History::default()
            .execute(
                &mut doc,
                Box::new(AddNode::new("", Node::shape("Штрих", geom, Style::default()), Some(layer), None)),
            )
            .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("рисунок.udt");
        save(&doc, &path).unwrap();
        let loaded = load(&path).unwrap();

        assert_eq!(loaded.layers(), doc.layers());
        let shape = doc.children_of(Some(layer))[0];
        assert_eq!(loaded.node(shape), doc.node(shape));
        assert!(!dir.path().join("рисунок.udt.tmp").exists());
    }

    /// PNG 3×2 с полупрозрачным пикселем.
    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 100, 0, 255]));
        img.put_pixel(0, 0, image::Rgba([255, 255, 255, 128]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn decodes_premultiplied_and_downscales() {
        let asset = decode_image("a", png_bytes(3, 2), MAX_IMAGE_SIDE).unwrap();
        let px = asset.pixels.as_ref().unwrap();
        assert_eq!((px.width(), px.height(), asset.format.as_str()), (3, 2, "png"));
        assert_eq!(&px.data()[..4], &[128, 128, 128, 128]);
        let small = decode_image("b", png_bytes(40, 20), 10).unwrap();
        assert_eq!(small.size(), (10, 5));
        assert!(decode_image("c", b"nope".to_vec(), 10).is_err());
    }

    #[test]
    fn roundtrip_keeps_used_images_only() {
        use ud_model::{Paint, Texture};
        let mut doc = Document::default();
        let layer = doc.layers()[0];
        let used = doc.add_image(decode_image("used", png_bytes(3, 2), MAX_IMAGE_SIDE).unwrap());
        let unused = doc.add_image(decode_image("unused", png_bytes(3, 2), MAX_IMAGE_SIDE).unwrap());
        let style = Style { fill: Some(Paint::Texture(Texture::at(used, Point::ZERO, 2.0))), ..Style::default() };
        let geom = Geometry::Bezier(BezierPath { nodes: vec![BezierNode::corner(Point::ZERO)], closed: false });
        History::default()
            .execute(&mut doc, Box::new(AddNode::new("", Node::shape("t", geom, style), Some(layer), None)))
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.udt");
        save(&doc, &path).unwrap();
        let loaded = load(&path).unwrap();
        assert!(loaded.image(unused).is_none());
        let image = loaded.image(used).unwrap();
        assert_eq!(image.pixels.as_ref().unwrap().data(), doc.image(used).unwrap().pixels.as_ref().unwrap().data());
    }

    #[test]
    fn rejects_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.udt");
        fs::write(&path, b"not a zip").unwrap();
        assert!(matches!(load(&path), Err(IoError::NotUdt)));
    }
}
