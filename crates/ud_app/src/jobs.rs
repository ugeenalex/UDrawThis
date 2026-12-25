//! Системные диалоги и долгая работа с файлами в фоновом потоке.
//!
//! Пока открыт синхронный `rfd::FileDialog`, цикл событий стоит, окно не отвечает на проверки
//! системы, и GNOME через несколько секунд показывает «приложение не отвечает». Поэтому диалог
//! и чтение, импорт или экспорт файлов идут в потоке, а результат — замыкание над программой —
//! выполняется в кадре. На это время окно закрыто подложкой: цель задания (вкладка, слой,
//! выделение) не может смениться у него под рукой.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use crate::app::UDrawApp;
use eframe::egui;
use rfd::FileDialog;

/// Короткая работа обходится без надписи: она бы только мигнула.
const SHOW_AFTER: Duration = Duration::from_millis(300);

/// Что сделать с программой, когда задание готово.
pub type Apply = Box<dyn FnOnce(&mut UDrawApp, &egui::Context) + Send>;
type Work = Box<dyn FnOnce(&AtomicBool) -> Option<Apply> + Send>;

enum State {
    /// Диалог ждёт кадра: окно-родитель известно только там.
    Asked(FileDialog, Box<dyn FnOnce(FileDialog) -> Work + Send>),
    Running {
        result: Receiver<Option<Apply>>,
        /// Файлы выбраны, идёт работа с ними.
        working: Arc<AtomicBool>,
        /// Когда работа замечена.
        since: Option<Instant>,
    },
}

/// Текущее задание; второе, пока идёт первое, не запускается.
pub struct Jobs {
    ctx: egui::Context,
    state: Option<(&'static str, State)>,
}

impl Jobs {
    pub fn new(ctx: &egui::Context) -> Self {
        Self { ctx: ctx.clone(), state: None }
    }

    pub const fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    /// Открыт диалог или идёт работа: клавиши и брошенные файлы программа не принимает.
    pub const fn busy(&self) -> bool {
        self.state.is_some()
    }

    /// Показывает `dialog`: `pick` — что в нём выбрать, `work` — работа с выбранным в том же
    /// потоке. `label` — надпись на время работы. Отмена диалога ничего не меняет.
    pub fn ask<T: 'static>(
        &mut self,
        label: &'static str,
        dialog: FileDialog,
        pick: impl FnOnce(FileDialog) -> Option<T> + Send + 'static,
        work: impl FnOnce(T) -> Apply + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        let start = |dialog| -> Work {
            Box::new(move |working| {
                let picked = pick(dialog)?;
                working.store(true, Ordering::Relaxed);
                Some(work(picked))
            })
        };
        self.state = Some((label, State::Asked(dialog, Box::new(start))));
        self.ctx.request_repaint();
    }

    /// Работа без диалога.
    pub fn run(&mut self, label: &'static str, work: impl FnOnce() -> Apply + Send + 'static) {
        if self.busy() {
            return;
        }
        let work = |working: &AtomicBool| {
            working.store(true, Ordering::Relaxed);
            Some(work())
        };
        self.state = Some((label, self.spawn(Box::new(work))));
    }

    fn spawn(&self, work: Work) -> State {
        let (send, result) = channel();
        let working = Arc::new(AtomicBool::new(false));
        let (flag, ctx) = (working.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            // паника в потоке закроет канал, и окно всё равно освободится
            let wake = Wake(ctx);
            let _ = send.send(work(&flag));
            drop(send);
            drop(wake);
        });
        State::Running { result, working, since: None }
    }
}

/// Будит окно, когда поток закончил — в том числе паникой.
struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

impl UDrawApp {
    /// Каждый кадр: открывает заказанный диалог и применяет готовый результат.
    pub(crate) fn tick_jobs(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        match self.jobs.state.take() {
            Some((label, State::Asked(dialog, start))) => {
                let state = self.jobs.spawn(start(dialog.set_parent(frame)));
                self.jobs.state = Some((label, state));
            }
            Some((label, State::Running { result, working, since })) => match result.try_recv() {
                Ok(Some(apply)) => apply(self, ctx),
                Ok(None) => {}
                Err(TryRecvError::Disconnected) => self.error(crate::i18n::tr("Не удалось выполнить действие")),
                Err(TryRecvError::Empty) => {
                    let since = since.or_else(|| working.load(Ordering::Relaxed).then(Instant::now));
                    self.jobs.state = Some((label, State::Running { result, working, since }));
                }
            },
            None => {}
        }
    }

    /// Подложка поверх окна, пока открыт диалог, и надпись, пока идёт работа.
    pub(crate) fn jobs_overlay(&self, ctx: &egui::Context) {
        let Some((label, state)) = &self.jobs.state else { return };
        let (dialog, since) = match state {
            State::Asked(..) => (true, None),
            State::Running { since, .. } => (since.is_none(), *since),
        };
        let shown = since.is_some_and(|s| s.elapsed() >= SHOW_AFTER);
        let dim = if dialog || shown { egui::Color32::from_black_alpha(100) } else { egui::Color32::TRANSPARENT };
        let frame = if shown { uare_ui::theme::modal_frame(ctx) } else { egui::Frame::NONE };
        egui::Modal::new(egui::Id::unique("job")).backdrop_color(dim).frame(frame).show(ctx, |ui| {
            if shown {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(crate::i18n::tr(label));
                });
            }
        });
        if !shown {
            // начало работы и срок надписи поток сам не сообщает
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finished(jobs: &Jobs) -> Result<Option<Apply>, TryRecvError> {
        let Some((_, State::Running { result, .. })) = &jobs.state else { panic!("задание не идёт") };
        for _ in 0..200 {
            match result.try_recv() {
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                done => return done,
            }
        }
        Err(TryRecvError::Empty)
    }

    #[test]
    fn second_job_waits_its_turn() {
        let mut jobs = Jobs::new(&egui::Context::default());
        jobs.run("первое", || Box::new(|_, _| {}));
        jobs.run("второе", || panic!("не должно запуститься"));
        assert_eq!(jobs.state.as_ref().map(|s| s.0), Some("первое"));
        assert!(matches!(finished(&jobs), Ok(Some(_))));
    }

    #[test]
    fn panic_releases_the_window() {
        let mut jobs = Jobs::new(&egui::Context::default());
        jobs.run("работа", || panic!("сбой в потоке"));
        assert!(matches!(finished(&jobs), Err(TryRecvError::Disconnected)));
    }
}
