//! Sistem izleyici: işlemci ve bellek grafikleri, süreç listesi.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

use larp::abi::ProcInfo;
use larp::process;

use super::{App, Ctx, KeyEv, MouseEv, MouseKind, button, focus_ring, human, key, next_focus};
use crate::gfx::{Canvas, Font, Rect, mix};
use crate::icons::Icon;
use crate::theme::*;

const HISTORY: usize = 60;
const GRAPH_H: i32 = 120;
const ROW_H: i32 = 22;

pub struct Monitor {
    cpu: VecDeque<u32>,
    mem: VecDeque<u32>,
    prev: (u64, u64),
    procs: Vec<ProcInfo>,
    total_mem: u64,
    used_mem: u64,
    sel_pid: Option<u32>,
    w: i32,
    h: i32,
    dirty: bool,
    btn_down: bool,
    scroll: usize,
    /// Klavye odağı: 0 tablo, 1 "Süreci sonlandır"
    focus: usize,
}

impl Monitor {
    pub fn new() -> Monitor {
        let mut m = Monitor {
            cpu: VecDeque::new(),
            mem: VecDeque::new(),
            prev: (0, 0),
            procs: Vec::new(),
            total_mem: 0,
            used_mem: 0,
            sel_pid: None,
            w: 0,
            h: 0,
            dirty: true,
            btn_down: false,
            scroll: 0,
            focus: 0,
        };
        m.sample();
        m
    }

    fn sample(&mut self) {
        if let Ok(si) = larp::system::info() {
            let (busy, total) = (si.cpu_busy_ticks, si.cpu_total_ticks);
            if self.prev.1 != 0 && total > self.prev.1 {
                let pct = ((busy - self.prev.0) * 100 / (total - self.prev.1)).min(100) as u32;
                push(&mut self.cpu, pct);
            }
            self.prev = (busy, total);
            self.total_mem = si.total_memory;
            self.used_mem = si.total_memory.saturating_sub(si.free_memory);
            let pct = if si.total_memory > 0 { (self.used_mem * 100 / si.total_memory) as u32 } else { 0 };
            push(&mut self.mem, pct);
        }
        if let Ok(mut list) = process::list() {
            list.sort_by_key(|p| p.pid);
            self.procs = list;
        }
        self.dirty = true;
    }

    fn table_top(&self) -> i32 {
        12 + GRAPH_H + 16 + 28
    }

    fn kill_rect(&self) -> Rect {
        Rect::new(self.w - 150, self.h - 38, 138, 28)
    }

    fn visible_rows(&self) -> usize {
        ((self.h - self.table_top() - 48) / ROW_H).max(1) as usize
    }

    fn selected_index(&self) -> Option<usize> {
        self.sel_pid.and_then(|pid| self.procs.iter().position(|p| p.pid == pid))
    }
}

fn push(q: &mut VecDeque<u32>, v: u32) {
    if q.len() >= HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

/// Alanı doldurulmuş çizgi grafiği.
fn graph(c: &mut Canvas, r: Rect, data: &VecDeque<u32>, color: u32, title: &str, value: &str) {
    c.round_rect(r, 8, SURFACE);
    c.text(r.x + 12, r.y + 12, title, TEXT_DIM, Font::Regular);
    let vw = Font::Regular.width(value);
    c.text(r.right() - 12 - vw, r.y + 12, value, TEXT, Font::Regular);
    let g = Rect::new(r.x + 12, r.y + 36, r.w - 24, r.h - 48);
    for i in 1..4 {
        c.hline(g.x, g.y + g.h * i / 4, g.w, HAIRLINE);
    }
    if data.is_empty() {
        return;
    }
    let n = HISTORY as i32 - 1;
    let pt = |i: usize, v: u32| {
        let x = g.x + g.w * (HISTORY - data.len() + i) as i32 / n;
        let y = g.bottom() - 1 - (g.h - 1) * v.min(100) as i32 / 100;
        (x, y)
    };
    // Dolgu: her sütunda çizginin altını yarı saydam boya
    for i in 0..data.len().saturating_sub(1) {
        let (x0, y0) = pt(i, data[i]);
        let (x1, y1) = pt(i + 1, data[i + 1]);
        for x in x0..x1.max(x0 + 1) {
            let t = if x1 > x0 { (x - x0) * 256 / (x1 - x0) } else { 0 };
            let y = y0 + (y1 - y0) * t / 256;
            c.blend(Rect::new(x, y, 1, g.bottom() - y), color, 50);
        }
    }
    for i in 0..data.len().saturating_sub(1) {
        let (x0, y0) = pt(i, data[i]);
        let (x1, y1) = pt(i + 1, data[i + 1]);
        c.line(x0, y0, x1, y1, 2, color);
    }
}

impl App for Monitor {
    fn title(&self) -> String {
        String::from("Sistem İzleyici")
    }

    fn icon(&self) -> Icon {
        Icon::Monitor
    }

    fn initial_size(&self) -> (i32, i32) {
        (640, 520)
    }

    fn min_size(&self) -> (i32, i32) {
        (460, 360)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.dirty = true;
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.sample();
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        let (w, h) = (self.w, self.h);
        c.fill(c.bounds(), WIN_BG);

        let gw = (w - 36) / 2;
        let cpu_now = self.cpu.back().copied().unwrap_or(0);
        graph(c, Rect::new(12, 12, gw, GRAPH_H), &self.cpu, ACCENT, "İşlemci", &alloc::format!("%{cpu_now}"));
        let mem_txt = alloc::format!("{} / {}", human(self.used_mem), human(self.total_mem));
        graph(c, Rect::new(24 + gw, 12, gw, GRAPH_H), &self.mem, TEXT_DIM, "Bellek", &mem_txt);

        // Süreç tablosu
        let top = self.table_top();
        let cols = [(16, "PID"), (72, "Ad"), (w - 300, "Durum"), (w - 200, "Bellek"), (w - 100, "İşlemci")];
        c.fill(Rect::new(8, top - 26, w - 16, 24), SURFACE);
        for (x, name) in cols {
            c.text(x, top - 20, name, MUTED, Font::Regular);
        }
        let vis = self.visible_rows();
        let sel = self.selected_index();
        self.scroll = self.scroll.min(self.procs.len().saturating_sub(vis));
        for (row, i) in (self.scroll..self.procs.len()).take(vis).enumerate() {
            let p = &self.procs[i];
            let y = top + row as i32 * ROW_H;
            if sel == Some(i) {
                c.round_rect(Rect::new(8, y, w - 16, ROW_H), 4, SELECTION);
            } else if row % 2 == 1 {
                c.fill(Rect::new(8, y, w - 16, ROW_H), mix(WIN_BG, SURFACE, 120));
            }
            let ty = y + 3;
            c.text(16, ty, &alloc::format!("{}", p.pid), TEXT_DIM, Font::Regular);
            c.text_fit(72, ty, process::proc_name(p), TEXT, Font::Regular, w - 300 - 72 - 8);
            c.text(w - 300, ty, process::state_name(p.state), TEXT_DIM, Font::Regular);
            c.text(w - 200, ty, &human(p.memory), TEXT_DIM, Font::Regular);
            let secs = p.cpu_ticks / 1000;
            let t = alloc::format!("{}.{:02} sn", secs, (p.cpu_ticks % 1000) / 10);
            c.text(w - 100, ty, &t, TEXT_DIM, Font::Regular);
        }

        let info = alloc::format!("{} süreç", self.procs.len());
        c.text(16, h - 32, &info, MUTED, Font::Regular);
        let enabled = sel.is_some_and(|i| self.procs[i].pid > 1);
        let kr = self.kill_rect();
        if self.focus == 1 {
            focus_ring(c, kr, 8, WIN_BG);
        }
        if enabled {
            button(c, kr, "Süreci sonlandır", if self.btn_down { 2 } else { 0 }, true);
        } else {
            c.round_rect(kr, 8, SURFACE);
            c.text_center(kr, "Süreci sonlandır", MUTED, Font::Regular);
        }
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, _ctx: &mut Ctx) {
        if !ev.pressed || self.procs.is_empty() {
            return;
        }
        if ev.code == key::TAB {
            self.focus = next_focus(self.focus, 2, ev);
            self.dirty = true;
            return;
        }
        let cur = self.selected_index();
        if self.focus == 1 && matches!(ev.code, key::ENTER | key::KP_ENTER | key::SPACE) {
            if let Some(i) = cur
                && self.procs[i].pid > 1
            {
                let _ = process::kill(self.procs[i].pid as u64);
                self.sel_pid = None;
                self.sample();
                self.dirty = true;
            }
            return;
        }
        let n = self.procs.len();
        let next = match ev.code {
            key::UP => cur.map(|i| i.saturating_sub(1)).unwrap_or(0),
            key::DOWN => cur.map(|i| (i + 1).min(n - 1)).unwrap_or(0),
            key::DELETE => {
                if let Some(i) = cur
                    && self.procs[i].pid > 1
                {
                    let _ = process::kill(self.procs[i].pid as u64);
                    self.sample();
                }
                return;
            }
            _ => return,
        };
        self.sel_pid = Some(self.procs[next].pid);
        let vis = self.visible_rows();
        if next < self.scroll {
            self.scroll = next;
        } else if next >= self.scroll + vis {
            self.scroll = next + 1 - vis;
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Down if ev.button == 1 => {
                if self.kill_rect().contains(ev.x, ev.y) {
                    if let Some(i) = self.selected_index()
                        && self.procs[i].pid > 1
                    {
                        self.btn_down = true;
                        let _ = process::kill(self.procs[i].pid as u64);
                        self.sel_pid = None;
                        self.sample();
                    }
                    return;
                }
                let top = self.table_top();
                if ev.y >= top {
                    let i = self.scroll + ((ev.y - top) / ROW_H) as usize;
                    if i < self.procs.len() && ev.y < top + self.visible_rows() as i32 * ROW_H {
                        self.sel_pid = Some(self.procs[i].pid);
                        self.dirty = true;
                    }
                }
            }
            MouseKind::Up => {
                if self.btn_down {
                    self.btn_down = false;
                    self.dirty = true;
                }
            }
            MouseKind::Wheel(d) => {
                self.scroll = (self.scroll as isize + d as isize * 2).max(0) as usize;
                self.dirty = true;
            }
            _ => {}
        }
    }
}
