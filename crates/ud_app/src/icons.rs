//! Иконки интерфейса — Tabler Icons (MIT, `assets/icons/LICENSE-tabler`).
//! SVG перекрашены в белый, цвет задаётся оттенком (`tint`) при выводе.

use eframe::egui::{ImageSource, include_image};
pub use uare_ui::icons::{EYEDROPPER, HOME as FIT, ROTATE_CCW, ROTATE_CW};

pub const SELECT: ImageSource<'static> = include_image!("../../../assets/icons/pointer.svg");
pub const NODES: ImageSource<'static> = include_image!("../../../assets/icons/vector.svg");
pub const PENCIL: ImageSource<'static> = include_image!("../../../assets/icons/pencil.svg");
pub const PEN: ImageSource<'static> = include_image!("../../../assets/icons/ballpen.svg");
pub const BSPLINE: ImageSource<'static> = include_image!("../../../assets/icons/vector-spline.svg");
pub const FILL: ImageSource<'static> = include_image!("../../../assets/icons/bucket-droplet.svg");
pub const RECTANGLE: ImageSource<'static> = include_image!("../../../assets/icons/square.svg");
pub const ELLIPSE: ImageSource<'static> = include_image!("../../../assets/icons/circle.svg");
pub const TRIANGLE: ImageSource<'static> = include_image!("../../../assets/icons/triangle.svg");
pub const PAN: ImageSource<'static> = include_image!("../../../assets/icons/hand-stop.svg");
pub const EYE: ImageSource<'static> = include_image!("../../../assets/icons/eye.svg");
pub const EYE_OFF: ImageSource<'static> = include_image!("../../../assets/icons/eye-off.svg");
pub const LOCK: ImageSource<'static> = include_image!("../../../assets/icons/lock.svg");
pub const LOCK_OPEN: ImageSource<'static> = include_image!("../../../assets/icons/lock-open.svg");
pub const PLUS: ImageSource<'static> = include_image!("../../../assets/icons/plus.svg");
pub const STAR: ImageSource<'static> = include_image!("../../../assets/icons/star.svg");
pub const STAR_FILLED: ImageSource<'static> = include_image!("../../../assets/icons/star-filled.svg");
pub const TRASH: ImageSource<'static> = include_image!("../../../assets/icons/trash.svg");
pub const COPY: ImageSource<'static> = include_image!("../../../assets/icons/copy.svg");
pub const CHEVRON_DOWN: ImageSource<'static> = include_image!("../../../assets/icons/chevron-down.svg");
pub const CHEVRON_RIGHT: ImageSource<'static> = include_image!("../../../assets/icons/chevron-right.svg");
pub const FOLDER: ImageSource<'static> = include_image!("../../../assets/icons/folder.svg");
pub const FOLDER_PLUS: ImageSource<'static> = include_image!("../../../assets/icons/folder-plus.svg");
pub const LAYER_PLUS: ImageSource<'static> = include_image!("../../../assets/icons/square-plus.svg");
pub const SWAP: ImageSource<'static> = include_image!("../../../assets/icons/arrows-exchange.svg");
/// Параллелограмм (свой рисунок в стиле Tabler): наклон.
pub const SKEW: ImageSource<'static> = include_image!("../../../assets/icons/skew.svg");
pub const FLIP_H: ImageSource<'static> = include_image!("../../../assets/icons/flip-horizontal.svg");
pub const FLIP_V: ImageSource<'static> = include_image!("../../../assets/icons/flip-vertical.svg");
pub const PHOTO_PLUS: ImageSource<'static> = include_image!("../../../assets/icons/photo-plus.svg");
pub const REFERENCE: ImageSource<'static> = include_image!("../../../assets/icons/photo-scan.svg");
pub const GRADIENT: ImageSource<'static> = include_image!("../../../assets/icons/gradient.svg");
pub const TEXTURE: ImageSource<'static> = include_image!("../../../assets/icons/texture.svg");
pub const PALETTE: ImageSource<'static> = include_image!("../../../assets/icons/palette.svg");
/// Книги на полке: взять кисть из рисунка в библиотеку.
pub const LIBRARY: ImageSource<'static> = include_image!("../../../assets/icons/books.svg");
pub const BRUSH: ImageSource<'static> = include_image!("../../../assets/icons/brush.svg");
pub const UNION: ImageSource<'static> = include_image!("../../../assets/icons/layers-union.svg");
pub const SUBTRACT: ImageSource<'static> = include_image!("../../../assets/icons/layers-subtract.svg");
pub const INTERSECT: ImageSource<'static> = include_image!("../../../assets/icons/layers-intersect.svg");
pub const EXCLUDE: ImageSource<'static> = include_image!("../../../assets/icons/layers-difference.svg");
pub const MINUS: ImageSource<'static> = include_image!("../../../assets/icons/minus.svg");
pub const PASTE: ImageSource<'static> = include_image!("../../../assets/icons/clipboard.svg");
pub const EFFECTS: ImageSource<'static> = include_image!("../../../assets/icons/sparkles.svg");
pub const ALIGN_LEFT: ImageSource<'static> = include_image!("../../../assets/icons/layout-align-left.svg");
pub const ALIGN_CENTER: ImageSource<'static> = include_image!("../../../assets/icons/layout-align-center.svg");
pub const ALIGN_RIGHT: ImageSource<'static> = include_image!("../../../assets/icons/layout-align-right.svg");
pub const ALIGN_TOP: ImageSource<'static> = include_image!("../../../assets/icons/layout-align-top.svg");
pub const ALIGN_MIDDLE: ImageSource<'static> = include_image!("../../../assets/icons/layout-align-middle.svg");
pub const ALIGN_BOTTOM: ImageSource<'static> = include_image!("../../../assets/icons/layout-align-bottom.svg");
pub const DISTRIBUTE_X: ImageSource<'static> = include_image!("../../../assets/icons/layout-distribute-vertical.svg");
pub const DISTRIBUTE_Y: ImageSource<'static> = include_image!("../../../assets/icons/layout-distribute-horizontal.svg");
