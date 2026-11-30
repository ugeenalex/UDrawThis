//! Собственный формат `.udt`: zip-архив с `mimetype` и `document.ron`.
//!
//! Внутри zip позже появится `assets/` для текстур. Версия схемы хранится
//! в заголовке; файл более новой версии не открывается.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use ud_model::{Document, DocumentError};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const EXTENSION: &str = "udt";
pub const MIME_TYPE: &str = "application/x-udrawthis";
pub const FORMAT_VERSION: u32 = 1;

const MIMETYPE_ENTRY: &str = "mimetype";
const DOCUMENT_ENTRY: &str = "document.ron";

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
pub fn save(doc: &Document, path: &Path) -> Result<(), IoError> {
    let body = ron::ser::to_string_pretty(
        &FileOut {
            format_version: FORMAT_VERSION,
            generator: Cow::Borrowed(concat!("UDrawThis ", env!("CARGO_PKG_VERSION"))),
            document: doc,
        },
        ron::ser::PrettyConfig::default(),
    )?;

    let tmp = tmp_path(path);
    let result = write_zip(&tmp, &body).and_then(|()| fs::rename(&tmp, path).map_err(IoError::from));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_zip(path: &Path, body: &str) -> Result<(), IoError> {
    let mut zip = ZipWriter::new(BufWriter::new(File::create(path)?));
    zip.start_file(MIMETYPE_ENTRY, SimpleFileOptions::default().compression_method(CompressionMethod::Stored))?;
    zip.write_all(MIME_TYPE.as_bytes())?;
    zip.start_file(DOCUMENT_ENTRY, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated))?;
    zip.write_all(body.as_bytes())?;
    zip.finish()?.flush()?;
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
    file.document.validate()?;
    Ok(file.document)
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

    #[test]
    fn rejects_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.udt");
        fs::write(&path, b"not a zip").unwrap();
        assert!(matches!(load(&path), Err(IoError::NotUdt)));
    }
}
