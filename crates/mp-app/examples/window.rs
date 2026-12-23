//! Proves eframe, egui_extras and the screenshot request: opens a window with a
//! small table, saves one frame when a path is given, and closes itself.
//! `cargo run -p mp-app --example window -- /tmp/frame.png`

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use egui_extras::{Column, TableBuilder};

struct Probe {
    out: Option<PathBuf>,
    frames: u32,
    shot: Option<Receiver<Arc<egui::ColorImage>>>,
}

impl eframe::App for Probe {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            TableBuilder::new(ui)
                .column(Column::remainder())
                .body(|body| {
                    body.rows(54.0, 4_604, |mut row| {
                        let index = row.index();
                        row.col(|ui| {
                            ui.label(format!("row {index}"));
                        });
                    });
                });
        });

        let ctx = ui.ctx().clone();
        self.frames += 1;
        if self.frames == 3 {
            let (send, receive) = channel();
            let waker = ctx.clone();
            ctx.request_screenshot(move |image| {
                let _ = send.send(image);
                waker.request_repaint();
            });
            self.shot = Some(receive);
        }
        if let Some(image) = self.shot.as_ref().and_then(|r| r.try_recv().ok()) {
            println!("captured {:?}", image.resolution());
            if let Some(path) = &self.out {
                let [w, h] = image.resolution().map(|v| v as u32);
                let saved = image::save_buffer(path, image.as_raw(), w, h, image::ColorType::Rgba8);
                println!("saved: {saved:?}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.request_repaint();
        }
    }
}

fn main() -> eframe::Result {
    let out = std::env::args_os().nth(1).map(PathBuf::from);
    eframe::run_native(
        "eframe probe",
        eframe::NativeOptions::default(),
        Box::new(move |_cc| {
            Ok(Box::new(Probe {
                out,
                frames: 0,
                shot: None,
            }))
        }),
    )
}
