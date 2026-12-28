//! "Larp Hakkında" penceresi.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use gui::app::{App, Ctx, human};
use gui::gfx::{Canvas, Font, Rect};
use gui::icons::{self, Icon};
use gui::theme::*;

pub struct About {
    lines: Vec<(String, String)>,
    screen: (i32, i32),
    w: i32,
    h: i32,
    dirty: bool,
}

impl About {
    pub fn new(sw: i32, sh: i32) -> About {
        let mut a = About { lines: Vec::new(), screen: (sw, sh), w: 0, h: 0, dirty: true };
        a.refresh();
        a
    }

    fn refresh(&mut self) {
        self.lines.clear();
        if let Ok(si) = larp::system::info() {
            let up = si.uptime_ns / 1_000_000_000;
            let uptime = if up >= 3600 {
                dil!(alloc::format!("{} sa {} dk" => "{} h {} min", up / 3600, (up % 3600) / 60))
            } else {
                dil!(alloc::format!("{} dk {} sn" => "{} min {} s", up / 60, up % 60))
            };
            let l = &mut self.lines;
            l.push((dil!("Sürüm", "Version").into(), alloc::format!("Larp {}", larp::system::cstr(&si.kernel_version))));
            l.push((dil!("İşlemci", "Processor").into(), dil!(alloc::format!("{} ({} çekirdek)" => "{} ({} cores)", larp::system::cstr(&si.cpu_brand), si.cpu_count))));
            l.push((dil!("Bellek", "Memory").into(), alloc::format!("{} / {}", human(si.total_memory.saturating_sub(si.free_memory + si.cache_memory)), human(si.total_memory))));
            l.push((dil!("Ekran", "Display").into(), alloc::format!("{} × {}", self.screen.0, self.screen.1)));
            l.push((dil!("Süreçler", "Processes").into(), dil!(alloc::format!("{} süreç, {} iş parçacığı" => "{} processes, {} threads", si.process_count, si.thread_count))));
            l.push((dil!("Açık kalma", "Uptime").into(), uptime));
        }
        let net = match larp::net::interface(0) {
            Ok(n) if n.ip != [0; 4] => alloc::format!("eth0 {}", larp::net::fmt_ip(&n.ip)),
            Ok(_) => String::from(dil!("eth0 (adres yok)", "eth0 (no address)")),
            Err(_) => String::from(dil!("ağ kartı yok", "no network card")),
        };
        self.lines.push((dil!("Ağ", "Network").into(), net));
        let sound = larp::fs::read_to_string("/proc/sound").unwrap_or_default();
        let sound = sound.split(" · ").next().unwrap_or("").trim();
        self.lines.push((dil!("Ses", "Sound").into(), String::from(if sound.is_empty() { dil!("yok", "none") } else { sound })));
        self.dirty = true;
    }
}

impl App for About {
    fn screen(&mut self, w: i32, h: i32) {
        self.screen = (w, h);
        self.refresh();
        self.dirty = true;
    }

    fn title(&self) -> String {
        String::from(dil!("Larp Hakkında", "About Larp"))
    }

    fn icon(&self) -> Icon {
        Icon::About
    }

    fn initial_size(&self) -> (i32, i32) {
        (540, 380)
    }

    fn min_size(&self) -> (i32, i32) {
        (440, 340)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.dirty = true;
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.refresh();
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        c.fill(c.bounds(), WIN_BG);
        // Sol: logo bandı
        c.fill(Rect::new(0, 0, 152, self.h), SURFACE);
        c.vline(152, 0, self.h, HAIRLINE);
        icons::logo(c, 40, 40, 24);
        c.text_center(Rect::new(0, 148, 152, 32), "Larp", TEXT, Font::Large);
        c.text_center(Rect::new(0, 180, 152, 20), "x86_64", MUTED, Font::Regular);

        let x = 172;
        c.text(x, 24, dil!("Larp İşletim Sistemi", "Larp Operating System"), TEXT, Font::Large);
        c.text(x, 54, dil!("Rust ile sıfırdan yazılmış bir PC işletim sistemi", "A PC operating system written from scratch in Rust"), TEXT_DIM, Font::Regular);
        let mut y = 92;
        for (k, v) in &self.lines {
            c.text(x, y, k, MUTED, Font::Regular);
            c.text_fit(x + 96, y, v, TEXT, Font::Regular, self.w - x - 96 - 12);
            y += 24;
        }
        c.text(x, self.h - 30, dil!("Çekirdek, sürücüler, kabuk ve masaüstü: Larp", "Kernel, drivers, shell and desktop: Larp"), MUTED, Font::Regular);
        Some(c.bounds())
    }
}

larp::main!(main);

fn main() -> i32 {
    gui::client::run(About::new(0, 0))
}
