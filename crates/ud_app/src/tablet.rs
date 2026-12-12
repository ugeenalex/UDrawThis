//! Нажим пера графического планшета.
//!
//! winit 0.30 не отдаёт давление на Linux, а на Wayland вовсе не понимает
//! протокол планшетов (`zwp_tablet_v2`): перо там не двигает даже окно.
//! Поэтому под Wayland программа запускается через XWayland (см. `main.rs`), где
//! перо приходит обычным указателем, а давление читается здесь: отдельное
//! соединение с X-сервером подписывается на события XInput2 (`XI_Motion`)
//! окна программы и запоминает последние точки пера с давлением. Холст
//! сопоставляет их со своими событиями указателя по положению.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xinput::{self, ConnectionExt as _, DeviceClassData, Fp3232};
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

/// Сколько последних точек ввода хранится для сопоставления с событиями egui.
const HISTORY: usize = 256;
/// Точка пера считается той же, что событие egui, ближе этого расстояния (физ. пиксели).
const MATCH_DISTANCE: f32 = 3.0;
/// `XIAllDevices`: события и от ведомых устройств, в которых есть оси пера.
const ALL_DEVICES: xinput::DeviceId = 0;

/// Точка ввода в физических пикселях относительно окна.
#[derive(Clone, Copy, Debug)]
struct Sample {
    x: f32,
    y: f32,
    /// Давление 0..=1; `None` — устройство без оси давления (мышь, тачпад).
    pressure: Option<f32>,
    /// Когда пришло событие: перо, поднятое от планшета, событий больше не шлёт.
    at: Instant,
}

/// Перо считается у планшета, пока от него идут события: даже неподвижное
/// перо в воздухе дрожит и шлёт их. Дольше тишины — перо убрали.
const PEN_IDLE: Duration = Duration::from_millis(700);

/// Ось давления устройства: номер валюатора и диапазон значений.
#[derive(Clone, Copy, Debug)]
struct PressureAxis {
    number: u16,
    min: f64,
    max: f64,
}

impl PressureAxis {
    fn normalize(self, raw: f64) -> f32 {
        let span = self.max - self.min;
        let t = if span > 0.0 { (raw - self.min) / span } else { raw };
        // Сужение до f32 безопасно: значение в диапазоне 0..=1.
        #[allow(clippy::cast_possible_truncation)]
        let t = t.clamp(0.0, 1.0) as f32;
        t
    }
}

/// Нажим пера для холста. Без X11 или без планшета всегда отдаёт 1.0.
#[derive(Clone, Debug, Default)]
pub struct Tablet {
    samples: Option<Arc<Mutex<VecDeque<Sample>>>>,
}

impl Tablet {
    /// Слушать перо в X11-окне программы. Под Wayland (без XWayland) — пустышка.
    #[must_use]
    pub fn start(cc: &eframe::CreationContext<'_>) -> Self {
        use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
        let window = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xlib(h)) => u32::try_from(h.window).ok(),
            Ok(RawWindowHandle::Xcb(h)) => Some(h.window.get()),
            _ => None,
        };
        let Some(window) = window else {
            log::info!("окно не X11: нажим пера недоступен");
            return Self::default();
        };
        let samples = Arc::new(Mutex::new(VecDeque::with_capacity(HISTORY)));
        let shared = Arc::clone(&samples);
        let spawned = std::thread::Builder::new().name("tablet".into()).spawn(move || {
            if let Err(err) = listen(window, &shared) {
                log::warn!("нажим пера недоступен: {err}");
            }
        });
        match spawned {
            Ok(_) => Self { samples: Some(samples) },
            Err(err) => {
                log::warn!("не запустить поток планшета: {err}");
                Self::default()
            }
        }
    }

    /// Указатель сейчас ведёт перо: от него недавно шли события, и последняя
    /// точка ввода совпадает с последней точкой пера. XWayland дублирует движение
    /// пера событием обычного указателя без оси давления, поэтому одной последней
    /// точки мало: перо «мигало» бы с мышью, а вместе с ним и курсор.
    #[must_use]
    pub fn pen_active(&self) -> bool {
        let Some(samples) = &self.samples else { return false };
        let samples = samples.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(last) = samples.back() else { return false };
        recent_pen(&samples).is_some_and(|pen| pen.distance(last) <= MATCH_DISTANCE)
    }

    /// Через сколько перерисовать кадр, чтобы своё перекрестие пера исчезло,
    /// когда перо уберут: иначе egui не перерисует холст и оно останется на экране.
    #[must_use]
    pub const fn idle_check() -> Duration {
        PEN_IDLE
    }

    /// Давление в точке `pos_px` (физические пиксели окна): последняя точка
    /// пера рядом с ней, иначе последняя точка ввода. Мышь — 1.0.
    #[must_use]
    pub fn pressure_at(&self, pos_px: [f32; 2]) -> f32 {
        let Some(samples) = &self.samples else { return 1.0 };
        let samples = samples.lock().unwrap_or_else(PoisonError::into_inner);
        let at = |s: &&Sample| (s.x - pos_px[0]).hypot(s.y - pos_px[1]) <= MATCH_DISTANCE;
        // Сначала свежая точка пера рядом (дубль-событие указателя без давления
        // не должно сбить нажим), иначе любая точка рядом, иначе последняя.
        let near = samples
            .iter()
            .rev()
            .filter(|s| s.pressure.is_some() && s.at.elapsed() < PEN_IDLE)
            .find(at)
            .or_else(|| samples.iter().rev().find(at))
            .or_else(|| samples.back());
        near.and_then(|s| s.pressure).unwrap_or(1.0)
    }
}

/// Последняя точка пера, если перо ещё у планшета.
fn recent_pen(samples: &VecDeque<Sample>) -> Option<&Sample> {
    samples.iter().rev().find(|s| s.pressure.is_some()).filter(|s| s.at.elapsed() < PEN_IDLE)
}

impl Sample {
    fn distance(&self, other: &Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

type ListenError = Box<dyn std::error::Error + Send + Sync>;

fn listen(window: xproto::Window, samples: &Mutex<VecDeque<Sample>>) -> Result<(), ListenError> {
    let (conn, screen) = RustConnection::connect(None)?;
    let version = conn.xinput_xi_query_version(2, 2)?.reply()?;
    if version.major_version < 2 {
        return Err("нет XInput2".into());
    }
    let root = conn.setup().roots.get(screen).map(|s| s.root).ok_or("нет корневого окна")?;
    let pressure_atom = conn.intern_atom(false, b"Abs Pressure")?.reply()?.atom;
    // Свой выбор событий у каждого клиента: winit своих событий не теряет.
    conn.xinput_xi_select_events(
        window,
        &[xinput::EventMask { deviceid: ALL_DEVICES, mask: vec![xinput::XIEventMask::MOTION] }],
    )?;
    conn.xinput_xi_select_events(
        root,
        &[xinput::EventMask { deviceid: ALL_DEVICES, mask: vec![xinput::XIEventMask::HIERARCHY] }],
    )?;
    conn.flush()?;

    // Оси давления ведомых устройств; `None` — у устройства его нет.
    let mut axes: HashMap<xinput::DeviceId, Option<PressureAxis>> = HashMap::new();
    let mut last_source = None;
    loop {
        match conn.wait_for_event()? {
            Event::XinputMotion(ev) => {
                if last_source.replace(ev.sourceid) != Some(ev.sourceid) {
                    log::debug!("ввод от устройства {} (мастер {})", ev.sourceid, ev.deviceid);
                }
                let axis = match axes.get(&ev.sourceid) {
                    Some(&axis) => axis,
                    None => {
                        let axis = query_pressure_axis(&conn, ev.sourceid, pressure_atom);
                        axes.insert(ev.sourceid, axis);
                        axis
                    }
                };
                let pressure =
                    axis.map(|a| valuator(&ev.valuator_mask, &ev.axisvalues, a.number).map(|raw| a.normalize(raw)));
                let sample = Sample {
                    x: fp1616(ev.event_x),
                    y: fp1616(ev.event_y),
                    // Событие пера без оси давления (сдвиг без смены нажима) — давление прежнее.
                    pressure: match pressure {
                        None => None,
                        Some(Some(p)) => Some(p),
                        Some(None) => Some(last_pressure(samples).unwrap_or(1.0)),
                    },
                    at: Instant::now(),
                };
                let mut samples = samples.lock().unwrap_or_else(PoisonError::into_inner);
                if samples.len() == HISTORY {
                    samples.pop_front();
                }
                samples.push_back(sample);
            }
            // Подключили или сняли устройство: номера могли смениться.
            Event::XinputHierarchy(_) => axes.clear(),
            _ => {}
        }
    }
}

fn last_pressure(samples: &Mutex<VecDeque<Sample>>) -> Option<f32> {
    samples.lock().unwrap_or_else(PoisonError::into_inner).back().and_then(|s| s.pressure)
}

fn query_pressure_axis(conn: &RustConnection, device: xinput::DeviceId, atom: xproto::Atom) -> Option<PressureAxis> {
    let reply = conn.xinput_xi_query_device(device).ok()?.reply().ok()?;
    let axis = reply.infos.iter().flat_map(|info| &info.classes).find_map(|class| match &class.data {
        DeviceClassData::Valuator(v) if atom != x11rb::NONE && v.label == atom => {
            Some(PressureAxis { number: v.number, min: fp3232(v.min), max: fp3232(v.max) })
        }
        _ => None,
    });
    if let Some(info) = reply.infos.first() {
        log::info!("устройство ввода «{}»: давление {}", String::from_utf8_lossy(&info.name), axis.is_some());
    }
    axis
}

/// Значение валюатора `number` из события: значения упакованы по битам маски.
fn valuator(mask: &[u32], values: &[Fp3232], number: u16) -> Option<f64> {
    let bit = |n: usize| mask.get(n / 32).is_some_and(|w| w & (1 << (n % 32)) != 0);
    let n = usize::from(number);
    if !bit(n) {
        return None;
    }
    let index = (0..n).filter(|&i| bit(i)).count();
    values.get(index).copied().map(fp3232)
}

fn fp3232(v: Fp3232) -> f64 {
    f64::from(v.integral) + f64::from(v.frac) / 4_294_967_296.0
}

fn fp1616(v: xinput::Fp1616) -> f32 {
    // Точность f32 достаточна для координат окна.
    #[allow(clippy::cast_precision_loss)]
    let v = v as f32 / 65536.0;
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn fp(integral: i32) -> Fp3232 {
        Fp3232 { integral, frac: 0 }
    }

    #[test]
    fn valuator_unpacks_by_mask() {
        // Установлены оси 0, 1 и 2 (x, y, давление).
        let values = [fp(10), fp(20), fp(30_000)];
        assert_eq!(valuator(&[0b111], &values, 2), Some(30_000.0));
        // Ось 1 не пришла: давление — второе значение.
        assert_eq!(valuator(&[0b101], &values[..2], 2), Some(20.0));
        assert_eq!(valuator(&[0b011], &values[..2], 2), None);
    }

    #[test]
    fn pressure_is_normalized() {
        let axis = PressureAxis { number: 2, min: 0.0, max: 65535.0 };
        assert!((axis.normalize(65535.0) - 1.0).abs() < 1e-6);
        assert!(axis.normalize(-5.0).abs() < 1e-6);
    }

    fn tablet(points: &[(f32, f32, Option<f32>)]) -> Tablet {
        let at = Instant::now();
        let samples = points.iter().map(|&(x, y, pressure)| Sample { x, y, pressure, at }).collect();
        Tablet { samples: Some(Arc::new(Mutex::new(samples))) }
    }

    #[test]
    fn pointer_echo_of_pen_keeps_pen_active() {
        // XWayland: точка пера и тут же дубль обычного указателя в том же месте.
        let t = tablet(&[(10.0, 10.0, Some(0.4)), (10.0, 10.0, None)]);
        assert!(t.pen_active());
        assert!((t.pressure_at([10.0, 10.0]) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn mouse_moved_away_from_pen_is_mouse() {
        let t = tablet(&[(10.0, 10.0, Some(0.4)), (200.0, 50.0, None)]);
        assert!(!t.pen_active());
        assert!((t.pressure_at([200.0, 50.0]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn mouse_without_tablet_has_full_pressure() {
        assert!((Tablet::default().pressure_at([0.0, 0.0]) - 1.0).abs() < f32::EPSILON);
    }
}
