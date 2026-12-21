//! Translucent control window. It is only a client: all state lives in the
//! daemon, read and driven over the local socket.

use std::f32::consts::{PI, TAU};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Stroke, pos2, vec2,
};

use crate::aap::ctl;
use crate::ipc;
use crate::state::{Level, MODES, Status};

// ------------------------------------------------------------------ palette

const ACCENT: Color32 = Color32::from_rgb(10, 132, 255);
const GREEN: Color32 = Color32::from_rgb(48, 209, 88);
const ORANGE: Color32 = Color32::from_rgb(255, 159, 10);
const RED: Color32 = Color32::from_rgb(255, 69, 58);
const TEXT: Color32 = Color32::from_rgb(242, 242, 247);
const DIM: Color32 = Color32::from_rgb(152, 152, 160);
const FAINT: Color32 = Color32::from_rgb(99, 99, 105);
/// Cards: white at low opacity over the glass.
const CARD: Color32 = Color32::from_rgba_premultiplied(14, 14, 14, 14);
const LINE: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 20);

/// None until the daemon answers.
type Shared = Arc<Mutex<Option<Status>>>;

/// Sample state for `podlink ui --demo`: screenshots and trying the window without AirPods.
pub(crate) fn demo_status() -> Status {
    let mut st = Status {
        name: Some("AirPods Pro".into()),
        model: Some("AirPods Pro 3".into()),
        connected: true,
        aap: true,
        ear: Some((0, 0)),
        autostart: true,
        banner_available: cfg!(target_os = "linux"),
        ..Default::default()
    };
    st.caps = crate::state::Caps {
        connect: true,
        aap: true,
        audio_mode: true,
    };
    st.config.mac = Some("00:00:00:00:00:00".into());
    st.battery.left = Some(Level {
        percent: 92,
        charging: false,
    });
    st.battery.right = Some(Level {
        percent: 88,
        charging: false,
    });
    st.battery.case = Some(Level {
        percent: 64,
        charging: true,
    });
    for (id, v) in [
        (ctl::LISTENING_MODE, 4),
        (ctl::ADAPTIVE_LEVEL, 50),
        (ctl::CONVERSATION_AWARENESS, 1),
        (ctl::PERSONALIZED_VOLUME, 1),
        (ctl::ONE_BUD_ANC, 1),
        (ctl::VOLUME_SWIPE, 1),
        (ctl::SLEEP_DETECTION, 1),
        (ctl::CHIME_VOLUME, 85),
    ] {
        st.controls.insert(id, v);
    }
    st
}

pub fn run(demo: bool) -> Result<(), String> {
    let lock = if demo { None } else { single_instance() };
    if !demo && lock.is_none() {
        return Ok(()); // already open
    }
    let icon = egui::IconData {
        rgba: crate::platform::app_icon(64),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PodLink")
            .with_app_id("podlink")
            .with_icon(Arc::new(icon))
            .with_inner_size([400.0, 700.0])
            .with_min_inner_size([360.0, 460.0])
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    let shared: Shared = Arc::new(Mutex::new(demo.then(demo_status)));
    let s = shared.clone();
    let r = eframe::run_native(
        "PodLink",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, s, demo)))),
    )
    .map_err(|e| e.to_string());
    // Don't leave Bluetooth discovery running (it hurts audio) once the window is gone.
    if shared.lock().unwrap().as_ref().is_some_and(|st| st.scanning) {
        let _ = ipc::command("scan", "off");
    }
    r
}

/// Holds a lock on a runtime file for as long as the window lives.
fn single_instance() -> Option<std::fs::File> {
    let path = crate::platform::config_dir().join("ui.lock");
    let _ = std::fs::create_dir_all(path.parent()?);
    let file = std::fs::File::create(path).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

fn backend(ctx: egui::Context, shared: Shared, rx: Receiver<(String, String)>) {
    let mut spawned = false;
    let mut seen = false;
    loop {
        let reply = ipc::status();
        if reply.is_some() {
            seen = true;
        } else if seen {
            // The service was quit: nothing left to control.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        } else if !spawned {
            // Window opened from the menu without the daemon: start it.
            spawned = true;
            crate::state::spawn_daemon();
        }
        *shared.lock().unwrap() = reply;
        ctx.request_repaint();
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(first) => {
                for (cmd, arg) in std::iter::once(first).chain(rx.try_iter()) {
                    if cmd == "retry_service" {
                        spawned = false;
                    } else {
                        let _ = ipc::command(&cmd, &arg);
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Applies the window's commands to the sample state, so the demo reacts.
fn demo_backend(shared: Shared, rx: Receiver<(String, String)>) {
    for (cmd, arg) in rx {
        let mut guard = shared.lock().unwrap();
        let Some(st) = guard.as_mut() else { continue };
        match cmd.as_str() {
            "noise" => {
                if let Some(m) = MODES.iter().find(|m| m.1 == arg) {
                    st.controls.insert(ctl::LISTENING_MODE, m.0);
                }
            }
            "control" => {
                if let Some((id, v)) = arg.split_once(':')
                    && let (Ok(id), Ok(v)) = (id.parse(), v.parse())
                {
                    st.controls.insert(id, v);
                }
            }
            "set" => {
                let on = arg.ends_with("=true");
                match arg.split('=').next() {
                    Some("connection_banner") => st.config.connection_banner = on,
                    Some("auto_pause") => st.config.auto_pause = on,
                    Some("auto_resume") => st.config.auto_resume = on,
                    Some("duck_on_speech") => st.config.duck_on_speech = on,
                    _ => {}
                }
            }
            "audio_mode" => {
                st.config.audio_mode = if arg == "call" {
                    crate::state::AudioMode::Call
                } else {
                    crate::state::AudioMode::Music
                }
            }
            "autostart" => st.autostart = arg == "on",
            "connect" | "disconnect" => st.connected = cmd == "connect",
            _ => {}
        }
    }
}

struct App {
    shared: Shared,
    tx: Sender<(String, String)>,
    pairing: bool,
    started: std::time::Instant,
    /// Slider being dragged (control id, value): sent to the AirPods on release.
    slider: Option<(u8, f32)>,
    /// Mode clicked but not yet confirmed by the AirPods, for instant feedback.
    pending_mode: Option<(u8, f64)>,
    icon: Option<egui::TextureHandle>,
    art: Art,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, shared: Shared, demo: bool) -> Self {
        let ctx = &cc.egui_ctx;
        ctx.set_visuals(egui::Visuals::dark());
        ctx.global_style_mut(|s| {
            s.spacing.item_spacing = vec2(8.0, 8.0);
            s.spacing.button_padding = vec2(12.0, 6.0);
            for w in [
                &mut s.visuals.widgets.inactive,
                &mut s.visuals.widgets.hovered,
                &mut s.visuals.widgets.active,
                &mut s.visuals.widgets.noninteractive,
            ] {
                w.corner_radius = CornerRadius::same(10);
            }
            s.visuals.widgets.inactive.weak_bg_fill = Color32::from_white_alpha(18);
            s.visuals.widgets.hovered.weak_bg_fill = Color32::from_white_alpha(30);
            s.visuals.widgets.active.weak_bg_fill = Color32::from_white_alpha(40);
            s.visuals.widgets.hovered.bg_stroke = Stroke::NONE;
            s.visuals.selection.bg_fill = ACCENT;
            s.visuals.hyperlink_color = ACCENT;
            s.visuals.override_text_color = Some(TEXT);
            s.visuals.panel_fill = Color32::TRANSPARENT;
            s.visuals.window_fill = Color32::TRANSPARENT;
        });
        let icon = ctx.load_texture(
            "podlink-icon",
            egui::ColorImage::from_rgba_unmultiplied([64, 64], &crate::platform::app_icon(64)),
            egui::TextureOptions::LINEAR,
        );
        let (tx, rx) = mpsc::channel();
        let (c, s) = (ctx.clone(), shared.clone());
        if demo {
            std::thread::spawn(move || demo_backend(s, rx));
        } else {
            std::thread::spawn(move || backend(c, s, rx));
        }
        Self {
            shared,
            tx,
            pairing: false,
            started: std::time::Instant::now(),
            slider: None,
            pending_mode: None,
            icon: Some(icon),
            art: Art::load(ctx),
        }
    }

    fn send(&self, cmd: &str, arg: impl Into<String>) {
        let _ = self.tx.send((cmd.into(), arg.into()));
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let st = self.shared.lock().unwrap().clone();
        glass(ui, ui.max_rect());
        egui::Frame::new().inner_margin(18).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            self.header(ui, st.as_ref());
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    // Keep cards clear of the scroll bar.
                    ui.set_max_width(ui.available_width() - 8.0);
                    match &st {
                        None => {
                            ui.add_space(40.0);
                            ui.vertical_centered(|ui| {
                                if self.started.elapsed() < Duration::from_secs(10) {
                                    ui.spinner();
                                    ui.label(RichText::new("Démarrage du service PodLink…").color(DIM));
                                } else {
                                    ui.label(RichText::new("Le service PodLink ne répond pas").strong());
                                    ui.label(
                                        RichText::new(
                                            "Lance « podlink daemon » dans un terminal pour afficher les erreurs.",
                                        )
                                        .color(DIM),
                                    );
                                    if ui.button("Réessayer").clicked() {
                                        self.started = std::time::Instant::now();
                                        self.send("retry_service", "");
                                    }
                                }
                            });
                        }
                        Some(st) => {
                            if let Some(err) = &st.error {
                                self.error(ui, err);
                            }
                            if self.pairing || st.config.mac.is_none() {
                                self.pairing_view(ui, st);
                            } else {
                                self.main_view(ui, st);
                            }
                        }
                    }
                });
        });
    }
}

// ------------------------------------------------------------------ drawing helpers

/// Frosted background: a dark vertical gradient with a faint blue glow on top.
fn glass(ui: &egui::Ui, rect: Rect) {
    let p = ui.painter();
    let top = Color32::from_rgba_unmultiplied(28, 32, 44, 238);
    let bottom = Color32::from_rgba_unmultiplied(14, 15, 19, 242);
    let mut mesh = egui::Mesh::default();
    let r = rect.shrink(0.5);
    let steps = 24;
    // Rounded corners: clip the gradient to the shape by painting it inside a rounded rect mask.
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let y = egui::lerp(r.top()..=r.bottom(), t);
        let c = top.lerp_to_gamma(bottom, t);
        mesh.colored_vertex(pos2(r.left(), y), c);
        mesh.colored_vertex(pos2(r.right(), y), c);
        if i > 0 {
            let k = (i * 2) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    // The gradient is square-cornered: draw it between two rounded caps.
    let radius = 20.0;
    let clip = p.with_clip_rect(Rect::from_min_max(
        pos2(r.left(), r.top() + radius),
        pos2(r.right(), r.bottom() - radius),
    ));
    clip.add(Shape::mesh(mesh));
    let cap = |rect: Rect, top_corners: bool, color: Color32| {
        let (t, b) = if top_corners {
            (radius as u8, 0)
        } else {
            (0, radius as u8)
        };
        p.rect_filled(
            rect,
            CornerRadius {
                nw: t,
                ne: t,
                sw: b,
                se: b,
            },
            color,
        );
    };
    cap(Rect::from_min_max(r.min, pos2(r.right(), r.top() + radius)), true, top);
    cap(
        Rect::from_min_max(pos2(r.left(), r.bottom() - radius), r.max),
        false,
        bottom,
    );
    // Soft accent glow behind the header.
    let glow = Rect::from_center_size(pos2(r.center().x, r.top() + 40.0), vec2(r.width() * 0.60, 120.0));
    for i in 0..6 {
        let k = i as f32;
        p.rect_filled(
            glow.expand(k * 10.0),
            60.0 + k * 10.0,
            Color32::from_rgba_unmultiplied(10, 132, 255, (6.0 - k) as u8),
        );
    }
    p.rect_stroke(
        r,
        radius,
        Stroke::new(1.0, Color32::from_white_alpha(28)),
        egui::StrokeKind::Inside,
    );
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(14)
        .stroke(Stroke::new(1.0, Color32::from_white_alpha(10)))
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).size(11.5).strong().color(DIM));
    ui.add_space(-2.0);
}

/// Thin separator between rows of a grouped list.
fn row_separator(ui: &mut egui::Ui) {
    let r = ui.available_rect_before_wrap();
    ui.painter()
        .hline(r.left()..=r.right(), r.top() + 1.0, Stroke::new(1.0, LINE));
    ui.add_space(4.0);
}

/// iOS-like switch.
fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(44.0, 26.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.15);
    let p = ui.painter();
    p.rect_filled(rect, 13.0, Color32::from_white_alpha(40).lerp_to_gamma(GREEN, t));
    let x = egui::lerp(rect.left() + 13.0..=rect.right() - 13.0, t);
    let c = pos2(x, rect.center().y);
    p.circle_filled(c + vec2(0.0, 1.0), 11.0, Color32::from_black_alpha(50));
    p.circle_filled(c, 11.0, Color32::WHITE);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A labelled switch row; returns the new value when it was flipped.
fn setting(ui: &mut egui::Ui, label: &str, hint: &str, value: bool) -> Option<bool> {
    let mut v = value;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width(ui.available_width() - 54.);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(label).size(14.0));
            if !hint.is_empty() {
                ui.label(RichText::new(hint).size(11.5).color(DIM));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            changed = switch(ui, &mut v).changed();
        });
    });
    changed.then_some(v)
}

pub(crate) fn battery_color(l: Level) -> Color32 {
    if l.charging {
        GREEN
    } else if l.percent <= 20 {
        RED
    } else if l.percent <= 40 {
        ORANGE
    } else {
        GREEN
    }
}

/// Arc from `from` to `to` radians (0 = right, clockwise on screen).
fn arc(center: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
    let n = ((to - from).abs() / TAU * 72.0).ceil().max(2.0) as usize;
    (0..=n)
        .map(|i| {
            let a = egui::lerp(from..=to, i as f32 / n as f32);
            center + radius * vec2(a.cos(), a.sin())
        })
        .collect()
}

/// Lightning bolt, for charging.
fn bolt(p: &egui::Painter, c: Pos2, h: f32, color: Color32) {
    let k = h / 12.0;
    let pts = [
        (1.5, -6.0),
        (-3.5, 1.0),
        (0.0, 1.0),
        (-1.5, 6.0),
        (3.5, -1.0),
        (0.0, -1.0),
    ]
    .map(|(x, y)| c + vec2(x * k, y * k))
    .to_vec();
    p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// Rendered drawings of the earbuds and case, uploaded once.
struct Art {
    left: egui::TextureHandle,
    right: egui::TextureHandle,
    case: egui::TextureHandle,
}

impl Art {
    fn load(ctx: &egui::Context) -> Self {
        let load = |name: &str, art: crate::art::Art| {
            // Twice the displayed size, for sharp edges on HiDPI screens.
            let (rgba, size) = crate::art::render(art, 220);
            ctx.load_texture(
                name,
                egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                egui::TextureOptions::LINEAR,
            )
        };
        Self {
            left: load("pod-left", crate::art::Art::LeftPod),
            right: load("pod-right", crate::art::Art::RightPod),
            case: load("case", crate::art::Art::Case),
        }
    }
}

/// Keep the percentage readable even when the ring is empty or still moving.
fn battery_item(ui: &mut egui::Ui, images: &[&egui::TextureHandle], label: &str, level: Option<Level>) {
    ui.vertical_centered(|ui| {
        let (area, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 90.), Sense::hover());
        let center = area.center();
        let radius = (area.width() / 2. - 4.).clamp(28., 40.);
        let id = egui::Id::unique(("battery", label));
        let present = ui
            .ctx()
            .animate_bool_with_time(id.with("available"), level.is_some(), 0.24);
        let fraction =
            ui.ctx()
                .animate_value_with_time(id, level.map_or(0., |l| l.percent.min(100) as f32 / 100.), 0.36);
        let p = ui.painter();
        p.circle_stroke(center, radius, Stroke::new(4., Color32::from_white_alpha(30)));
        if let Some(l) = level
            && fraction > 0.
        {
            let from = -PI / 2.;
            let color = battery_color(l);
            let points = arc(center, radius, from, from + fraction * TAU);
            p.circle_filled(points[0], 2., color);
            p.circle_filled(points[points.len() - 1], 2., color);
            p.add(Shape::line(points, Stroke::new(4., color)));
        }
        let tint = Color32::from_white_alpha((94. + 161. * present) as u8);
        let h = radius
            * if images.len() > 1 {
                1.02
            } else if images[0].resolution()[0] > images[0].resolution()[1] {
                1.25
            } else {
                1.65
            };
        for (i, image) in images.iter().enumerate() {
            let x = (i as f32 - (images.len() - 1) as f32 / 2.) * h * 0.61;
            let width = h * image.resolution()[0] as f32 / image.resolution()[1] as f32;
            let r = Rect::from_center_size(center + vec2(x, 1. + (1. - present) * 3.), vec2(width, h));
            p.image(image.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)), tint);
        }
        let text = if let Some(l) = level {
            if l.charging {
                let badge = center + vec2(0.707, 0.707) * radius;
                p.circle_filled(badge, 10., GREEN);
                bolt(p, badge, 13., Color32::from_rgb(8, 38, 19));
                resp.on_hover_text("En charge");
            }
            format!("{} %", l.percent)
        } else {
            resp.on_hover_text("Niveau non communiqué par les AirPods");
            "—".into()
        };
        ui.label(
            RichText::new(text)
                .size(17.)
                .strong()
                .color(if level.is_some() { TEXT } else { DIM }),
        );
        ui.add_space(-6.);
        ui.label(RichText::new(label).size(12.).color(DIM));
    });
}

/// Icons of the four listening modes.
fn mode_icon(p: &egui::Painter, c: Pos2, mode: u8, color: Color32) {
    let s = Stroke::new(1.8, color);
    match mode {
        // Off: an empty circle crossed out.
        1 => {
            p.circle_stroke(c, 8.0, s);
            p.line_segment([c + vec2(-6.0, 6.0), c + vec2(6.0, -6.0)], s);
        }
        // Noise cancellation: a solid core inside a closed ring.
        2 => {
            p.circle_filled(c, 4.5, color);
            p.circle_stroke(c, 9.0, s);
        }
        // Transparency: core with a dotted ring (sound passes through).
        3 => {
            p.circle_filled(c, 4.5, color);
            for i in 0..10 {
                let a = i as f32 / 10.0 * TAU;
                p.circle_filled(c + 9.0 * vec2(a.cos(), a.sin()), 1.2, color);
            }
        }
        // Adaptive: half solid, half dotted.
        _ => {
            p.circle_filled(c, 4.5, color);
            p.add(Shape::line(arc(c, 9.0, PI / 2.0, PI * 1.5), s));
            for i in 0..5 {
                let a = -PI / 2.0 + (i as f32 + 0.5) / 5.0 * PI;
                p.circle_filled(c + 9.0 * vec2(a.cos(), a.sin()), 1.2, color);
            }
        }
    }
}

/// Capsule button filling the width, text centred.
fn wide_button(ui: &mut egui::Ui, label: &str, fill: Color32, enabled: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let fill = if !enabled {
        fill.gamma_multiply(0.4)
    } else if resp.is_pointer_button_down_on() {
        fill.gamma_multiply(0.8)
    } else if resp.hovered() {
        fill.lerp_to_gamma(Color32::WHITE, 0.12)
    } else {
        fill
    };
    let p = ui.painter();
    p.rect_filled(rect, 20.0, fill);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(14.5),
        Color32::WHITE,
    );
    enabled && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Round "×" button, painted (the default fonts lack a nice cross).
fn close_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.circle_filled(rect.center(), 12.0, Color32::from_white_alpha(24));
    }
    let c = rect.center();
    let s = Stroke::new(1.6, if resp.hovered() { TEXT } else { DIM });
    p.line_segment([c + vec2(-4.5, -4.5), c + vec2(4.5, 4.5)], s);
    p.line_segment([c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5)], s);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ------------------------------------------------------------------ views

impl App {
    fn header(&mut self, ui: &mut egui::Ui, st: Option<&Status>) {
        let resp = ui
            .horizontal(|ui| {
                if let Some(icon) = &self.icon {
                    ui.add(egui::Image::new(icon).fit_to_exact_size(vec2(34.0, 34.0)));
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.set_max_width(ui.available_width() - 34.);
                    let configured = st.filter(|s| s.config.mac.is_some() && !self.pairing);
                    let title = configured.map(|s| s.display_name()).unwrap_or_else(|| "PodLink".into());
                    ui.add(egui::Label::new(RichText::new(title).size(18.0).strong()).truncate());
                    match configured {
                        Some(st) => {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let model = st.model.clone().unwrap_or_else(|| "AirPods".into());
                                ui.label(RichText::new(model).size(12.0).color(DIM));
                                status_dot(ui, st);
                            });
                        }
                        None => {
                            ui.label(RichText::new("AirPods sur ton ordinateur").size(12.0).color(DIM));
                        }
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if close_button(ui).on_hover_text("Fermer (Échap)").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            })
            .response;
        // Drag the frameless window by its header.
        let drag = ui.interact(resp.rect, ui.scope_id().with("drag"), Sense::drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
    }

    fn error(&self, ui: &mut egui::Ui, err: &str) {
        ui.add_space(4.0);
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(255, 69, 58, 36))
            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 69, 58, 70)))
            .corner_radius(12)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(err).size(12.5).color(Color32::from_rgb(255, 200, 196))).wrap(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                        if close_button(ui).clicked() {
                            self.send("dismiss", "");
                        }
                    });
                });
            });
    }

    fn main_view(&mut self, ui: &mut egui::Ui, st: &Status) {
        // battery and ears
        ui.add_space(4.0);
        card(ui, |ui| {
            let b = &st.battery;
            let art = &self.art;
            if b.single.is_some() && b.left.is_none() && b.right.is_none() {
                ui.columns(if b.case.is_some() { 2 } else { 1 }, |c| {
                    battery_item(&mut c[0], &[&art.left, &art.right], "Écouteurs", b.single);
                    if let Some(case) = c.get_mut(1) {
                        battery_item(case, &[&art.case], "Boîtier", b.case);
                    }
                });
            } else {
                ui.columns(3, |c| {
                    battery_item(&mut c[0], &[&art.left], "Gauche", b.left);
                    battery_item(&mut c[1], &[&art.right], "Droite", b.right);
                    battery_item(&mut c[2], &[&art.case], "Boîtier", b.case);
                });
            }
            if st.speaking {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("Conversation en cours · volume réduit")
                            .size(12.)
                            .color(GREEN),
                    );
                });
            } else if let Some(n) = st.pods_in_ear() {
                ui.add_space(2.0);
                ui.vertical_centered(|ui| {
                    let text = match n {
                        0 => "Aucun écouteur porté".to_string(),
                        1 => "1 écouteur porté".to_string(),
                        _ => "2 écouteurs portés".to_string(),
                    };
                    ui.label(RichText::new(text).size(12.0).color(DIM));
                });
            } else if !st.connected {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("Batterie affichée une fois connectés")
                            .size(12.0)
                            .color(FAINT),
                    );
                });
            }
        });

        // connection
        ui.add_space(8.0);
        if !st.caps.connect {
            if wide_button(
                ui,
                "Paramètres Bluetooth de Windows",
                Color32::from_white_alpha(28),
                true,
            ) {
                self.send("bt_settings", "");
            }
        } else if st.busy.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(st.busy.clone().unwrap_or_default()).color(DIM));
            });
        } else if st.connected {
            if wide_button(ui, "Déconnecter", Color32::from_white_alpha(28), true) {
                self.send("disconnect", "");
            }
        } else if wide_button(ui, "Connecter", ACCENT, true) {
            self.send("connect", "");
        }

        if st.connected && st.caps.aap && !st.aap {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Ouverture du canal des AirPods (bruit, oreilles, réglages)…")
                        .size(12.0)
                        .color(DIM),
                );
            });
        }

        if st.aap {
            self.noise_control(ui, st);
            self.airpods_settings(ui, st);
        } else if !st.caps.aap {
            ui.add_space(8.0);
            card(ui, |ui| {
                ui.label(
                    RichText::new(
                        "Sous Windows, le contrôle du bruit, la détection des oreilles et les réglages des AirPods ne sont pas disponibles : Windows réserve ce canal Bluetooth aux pilotes signés par Microsoft.",
                    )
                    .size(12.0)
                    .color(DIM),
                );
            });
        }

        self.pc_settings(ui, st);

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.link(RichText::new("Changer d'AirPods").size(12.5)).clicked() {
                self.pairing = true;
                self.send("scan", "on");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .link(
                        RichText::new("Oublier ces AirPods")
                            .size(12.5)
                            .color(Color32::from_rgb(255, 120, 110)),
                    )
                    .clicked()
                {
                    self.send("forget", "");
                }
            });
        });
        ui.add_space(4.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(format!("PodLink {}", env!("CARGO_PKG_VERSION")))
                    .size(11.0)
                    .color(FAINT),
            );
        });
    }

    fn noise_control(&mut self, ui: &mut egui::Ui, st: &Status) {
        section(ui, "CONTRÔLE DU BRUIT");
        let now = ui.input(|i| i.time);
        // Show the clicked mode right away, until the AirPods confirm (or 2 s pass).
        let reported = st.listening_mode();
        if let Some((m, t)) = self.pending_mode
            && (reported == Some(m) || now - t > 2.0)
        {
            self.pending_mode = None;
        }
        let current = self.pending_mode.map(|(m, _)| m).or(reported);
        card(ui, |ui| {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
            let seg = rect.width() / 4.0;
            let p = ui.painter();
            p.rect_filled(rect, 12.0, Color32::from_black_alpha(60));
            if let Some(m @ 1..=4) = current {
                let x = ui
                    .ctx()
                    .animate_value_with_time(ui.scope_id().with("seg"), (m - 1) as f32 * seg, 0.18);
                let hl = Rect::from_min_size(pos2(rect.left() + x, rect.top()), vec2(seg, rect.height())).shrink(3.0);
                p.rect_filled(hl, 10.0, ACCENT);
            }
            for (i, (value, key, label)) in MODES.into_iter().enumerate() {
                let r = Rect::from_min_size(pos2(rect.left() + i as f32 * seg, rect.top()), vec2(seg, rect.height()));
                let resp = ui
                    .interact(r, ui.scope_id().with(("mode", value)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(label);
                let selected = current == Some(value);
                if resp.hovered() && !selected {
                    ui.painter()
                        .rect_filled(r.shrink(3.0), 10.0, Color32::from_white_alpha(12));
                }
                let color = if selected { Color32::WHITE } else { DIM };
                mode_icon(ui.painter(), r.center() - vec2(0.0, 9.0), value, color);
                let short = ["Désactivé", "Réduction", "Transparence", "Adaptatif"][i];
                ui.painter().text(
                    r.center() + vec2(0.0, 16.0),
                    Align2::CENTER_CENTER,
                    short,
                    FontId::proportional(11.0),
                    color,
                );
                if resp.clicked() {
                    self.pending_mode = Some((value, now));
                    self.send("noise", key);
                }
            }
            if current == Some(4) {
                ui.add_space(6.0);
                self.control_slider(
                    ui,
                    st,
                    ctl::ADAPTIVE_LEVEL,
                    "Moins de bruit",
                    "Plus d'environnement",
                    50,
                );
            }
        });
    }

    /// 0-100 slider for an AirPods control; sends once, when released.
    fn control_slider(&mut self, ui: &mut egui::Ui, st: &Status, id: u8, left: &str, right: &str, default: u8) {
        let reported = st.controls.get(&id).copied().unwrap_or(default) as f32;
        let mut v = match self.slider {
            Some((i, v)) if i == id => v,
            _ => reported,
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(left).size(11.5).color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(right).size(11.5).color(DIM));
            });
        });
        ui.spacing_mut().slider_width = ui.available_width();
        let resp = ui.add(egui::Slider::new(&mut v, 0.0..=100.0).show_value(false));
        if resp.dragged() || resp.changed() {
            self.slider = Some((id, v));
        }
        if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
            self.send("control", format!("{id}:{}", v.round() as u8));
            self.slider = None;
        }
    }

    fn airpods_settings(&mut self, ui: &mut egui::Ui, st: &Status) {
        // Only what these AirPods reported: unsupported options stay hidden.
        let toggles = [
            (
                ctl::CONVERSATION_AWARENESS,
                "Détection de conversation",
                "Baisse le son et laisse passer les voix",
            ),
            (
                ctl::PERSONALIZED_VOLUME,
                "Volume personnalisé",
                "Ajuste le volume selon l'environnement",
            ),
            (ctl::ONE_BUD_ANC, "Réduction de bruit avec un écouteur", ""),
            (ctl::VOLUME_SWIPE, "Réglage du volume", "Glisser le doigt sur la tige"),
            (
                ctl::SLEEP_DETECTION,
                "Pause si je m'endors",
                "Met la lecture en pause quand tu t'endors",
            ),
        ];
        let available: Vec<_> = toggles.iter().filter(|t| st.controls.contains_key(&t.0)).collect();
        let cycle = st.controls.get(&ctl::LONG_PRESS_MODES).copied();
        let chime = st.controls.contains_key(&ctl::CHIME_VOLUME);
        if available.is_empty() && cycle.is_none() && !chime {
            return;
        }
        section(ui, "RÉGLAGES DES AIRPODS");
        card(ui, |ui| {
            for (i, (id, label, hint)) in available.into_iter().enumerate() {
                if i > 0 {
                    row_separator(ui);
                }
                let on = st.controls.get(id) == Some(&ctl::ON);
                if let Some(v) = setting(ui, label, hint, on) {
                    self.send("control", format!("{id}:{}", if v { ctl::ON } else { ctl::OFF }));
                }
            }
            if chime {
                row_separator(ui);
                ui.label(RichText::new("Volume des sons des AirPods").size(14.0));
                self.control_slider(ui, st, ctl::CHIME_VOLUME, "Doux", "Fort", 85);
            }
            if let Some(mask) = cycle {
                row_separator(ui);
                ui.label(RichText::new("Appui long : modes parcourus").size(14.0));
                ui.horizontal_wrapped(|ui| {
                    for (bit, (_, _, label)) in [1u8, 2, 4, 8].into_iter().zip(MODES) {
                        let on = mask & bit != 0;
                        let chip = egui::Button::new(RichText::new(label).size(12.0))
                            .selected(on)
                            .corner_radius(14);
                        if ui.add(chip).clicked() {
                            let new = if on { mask & !bit } else { mask | bit };
                            // The AirPods need at least two modes to cycle through.
                            if new.count_ones() >= 2 {
                                self.send("control", format!("{}:{new}", ctl::LONG_PRESS_MODES));
                            }
                        }
                    }
                });
            }
        });
    }

    fn pc_settings(&mut self, ui: &mut egui::Ui, st: &Status) {
        section(ui, "SUR CET ORDINATEUR");
        card(ui, |ui| {
            let c = &st.config;
            let mut rows = 0;
            let mut sep = |ui: &mut egui::Ui| {
                if rows > 0 {
                    row_separator(ui);
                }
                rows += 1;
            };
            if st.caps.aap {
                sep(ui);
                if let Some(v) = setting(ui, "Pause en retirant un écouteur", "", c.auto_pause) {
                    self.send("set", format!("auto_pause={v}"));
                }
                sep(ui);
                if let Some(v) = setting(ui, "Reprise en le remettant", "", c.auto_resume) {
                    self.send("set", format!("auto_resume={v}"));
                }
                if st.caps.audio_mode {
                    sep(ui);
                    if let Some(v) = setting(
                        ui,
                        "Baisser le son quand je parle",
                        "Avec la détection de conversation",
                        c.duck_on_speech,
                    ) {
                        self.send("set", format!("duck_on_speech={v}"));
                    }
                } else {
                    sep(ui);
                    ui.label(
                        RichText::new(
                            "Installe pactl (pipewire-pulse ou pulseaudio-utils) pour choisir la sortie audio et baisser le son quand tu parles.",
                        )
                        .size(11.5)
                        .color(DIM),
                    );
                }
            }
            if st.caps.audio_mode {
                use crate::state::AudioMode;
                sep(ui);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new("Audio").size(14.0));
                        let hint = if c.audio_mode == AudioMode::Call {
                            "Micro actif, qualité réduite"
                        } else {
                            "Meilleure qualité, sans micro"
                        };
                        ui.label(RichText::new(hint).size(11.5).color(DIM));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (mode, key, label) in [
                            (AudioMode::Call, "call", "Appel"),
                            (AudioMode::Music, "music", "Musique"),
                        ] {
                            let b = egui::Button::new(RichText::new(label).size(12.5))
                                .selected(c.audio_mode == mode)
                                .corner_radius(14);
                            if ui.add(b).clicked() {
                                self.send("audio_mode", key);
                            }
                        }
                    });
                });
            }
            if st.banner_available {
                sep(ui);
                if let Some(v) = setting(
                    ui,
                    "Bandeau à la connexion",
                    if c.connection_banner {
                        "Batteries pendant cinq secondes"
                    } else {
                        "Notification système uniquement"
                    },
                    c.connection_banner,
                ) {
                    self.send("set", format!("connection_banner={v}"));
                }
            }
            sep(ui);
            if let Some(v) = setting(
                ui,
                "Lancer à l'ouverture de session",
                "Garder PodLink en arrière-plan",
                st.autostart,
            ) {
                self.send("autostart", if v { "on" } else { "off" });
            }
        });
    }

    fn pairing_view(&mut self, ui: &mut egui::Ui, st: &Status) {
        if st.caps.connect && !st.scanning && st.busy.is_none() && st.found.is_empty() && !self.pairing {
            // First run: start looking right away.
            self.pairing = true;
            self.send("scan", "on");
        }
        if !st.caps.connect && !st.scanning && !self.pairing {
            // Windows: list the paired devices.
            self.pairing = true;
            self.send("scan", "on");
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Ajouter des AirPods").size(16.0).strong());
        card(ui, |ui| {
            let steps: &[&str] = if st.caps.connect {
                &[
                    "Mets les AirPods dans le boîtier et ouvre-le près de l'ordinateur.",
                    "Fais clignoter le voyant en blanc. Selon le boîtier, maintiens le bouton arrière ou touche deux fois la face avant.",
                    "Choisis-les ci-dessous.",
                ]
            } else {
                &[
                    "Ouvre les paramètres Bluetooth de Windows.",
                    "Ajoute les AirPods (bouton du boîtier maintenu, voyant blanc).",
                    "Reviens ici et choisis-les ci-dessous.",
                ]
            };
            for (i, s) in steps.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 11.0, ACCENT);
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        (i + 1).to_string(),
                        FontId::proportional(12.0),
                        Color32::WHITE,
                    );
                    ui.add(egui::Label::new(RichText::new(*s).size(13.0)).wrap());
                });
            }
            if !st.caps.connect {
                ui.add_space(4.0);
                if wide_button(ui, "Paramètres Bluetooth", ACCENT, true) {
                    self.send("bt_settings", "");
                }
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if st.busy.is_some() || st.scanning {
                ui.spinner();
            }
            let text = st.busy.clone().unwrap_or_else(|| match (st.caps.connect, st.scanning) {
                (true, true) => "Recherche en cours…".into(),
                (true, false) => "Recherche arrêtée.".into(),
                (false, _) => "Appareils appairés à Windows".into(),
            });
            ui.label(RichText::new(text).color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !st.caps.connect {
                    // Windows: re-read the devices paired in the system settings.
                    if ui.button("Actualiser").clicked() {
                        self.send("scan", "on");
                    }
                } else {
                    let label = if st.scanning { "Arrêter" } else { "Rechercher" };
                    if ui.button(label).clicked() {
                        self.send("scan", if st.scanning { "off" } else { "on" });
                    }
                }
            });
        });
        for d in &st.found {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                    ui.painter().circle_filled(
                        r.center(),
                        18.0,
                        Color32::from_white_alpha(if d.apple { 30 } else { 14 }),
                    );
                    ui.painter().image(
                        self.art.left.id(),
                        Rect::from_center_size(r.center(), vec2(24.0 * 0.78, 24.0) * 1.2),
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new(&d.name).strong().color(if d.apple { TEXT } else { DIM }));
                        let mut info = vec![d.mac.clone()];
                        if d.paired {
                            info.push("déjà appairé".into());
                        }
                        ui.label(RichText::new(info.join(" · ")).size(11.5).color(DIM));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let b =
                            egui::Button::new(RichText::new(if d.paired { "Utiliser" } else { "Appairer" }).strong())
                                .corner_radius(14);
                        let b = if d.apple { b.fill(ACCENT) } else { b };
                        if ui.add_enabled(st.busy.is_none(), b).clicked() {
                            self.send("pair", d.mac.clone());
                            self.pairing = false;
                        }
                    });
                });
            });
        }
        if st.config.mac.is_some() {
            ui.add_space(8.0);
            if ui.link("← Retour").clicked() {
                self.pairing = false;
                if st.scanning {
                    self.send("scan", "off");
                }
            }
        }
    }
}

/// "● Connectés" after the model name.
fn status_dot(ui: &mut egui::Ui, st: &Status) {
    let (text, color) = if let Some(b) = &st.busy {
        (b.trim_end_matches('…').to_string(), ORANGE)
    } else if st.connected {
        ("Connectés".into(), GREEN)
    } else {
        ("Déconnectés".into(), FAINT)
    };
    let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 3.5, color);
    ui.label(
        RichText::new(text)
            .size(12.0)
            .color(if st.connected { TEXT } else { DIM }),
    );
}
