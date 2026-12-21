//! CPU rendering, with the same typeface and earbud illustrations as the control window.
//! Only redraw when readings change. Wayland handles the static image between transitions.

use crate::aap::Component;
use crate::art::{self, Art};
use crate::state::{Battery, Level};
use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size},
};
use std::{
    f64::consts::{FRAC_PI_2, TAU},
    sync::Arc,
};
use vello_cpu::{
    Glyph, Image, ImageSource, PixelMetadata, Pixmap, RenderContext, Resources,
    kurbo::{Affine, Arc as Ring, BezPath, Cap, Circle, Rect, Shape, Stroke},
    peniko::{Blob, Color, FontData, Gradient, ImageAlphaType},
};

pub const WIDTH: u16 = 364;
pub const HEIGHT: u16 = 138;
pub const SCALE: u16 = 2;
const WHITE: Color = Color::from_rgb8(250, 250, 252);
const MUTED: Color = Color::from_rgb8(177, 181, 194);
const GREEN: Color = Color::from_rgb8(54, 225, 129);
const FONT: &[u8] = epaint_default_fonts::UBUNTU_LIGHT;

struct Card {
    ctx: RenderContext,
    resources: Resources,
    font: FontData,
}

impl Card {
    fn text(&mut self, text: &str, pos: (f32, f32), size: f32, max_width: f32, color: Color) {
        let font = FontRef::new(FONT).expect("embedded font");
        let metrics = font.glyph_metrics(Size::new(size), LocationRef::default());
        let cmap = font.charmap();
        let mut glyphs: Vec<Glyph> = Vec::new();
        let (mut x, y) = pos;
        for c in text.chars().filter(|c| !c.is_control()) {
            let Some(id) = cmap.map(c) else { continue };
            let advance = metrics.advance_width(id).unwrap_or_default();
            if x + advance > pos.0 + max_width {
                if let Some(id) = cmap.map('…') {
                    while x + size > pos.0 + max_width {
                        let Some(last) = glyphs.pop() else { break };
                        x = last.x;
                    }
                    glyphs.push(Glyph { id: id.to_u32(), x, y });
                }
                break;
            }
            glyphs.push(Glyph { id: id.to_u32(), x, y });
            x += advance;
        }
        self.ctx.set_paint(color);
        let _ = self
            .ctx
            .glyph_run(&mut self.resources, &self.font)
            .font_size(size)
            .hint(false)
            .fill_glyphs(glyphs.into_iter());
    }

    fn image(&mut self, part: Art, x: f64, y: f64, height: u32) {
        let (pixels, [w, h]) = art::render(part, height * SCALE as u32);
        let pixmap = Pixmap::from_parts(
            pixels,
            w as u16,
            h as u16,
            PixelMetadata::new(ImageAlphaType::Alpha, true),
        );
        let bounds = Rect::from_center_size((x, y), (w as f64 / SCALE as f64, height as f64));
        self.ctx.set_paint(Image {
            image: ImageSource::Pixmap(Arc::new(pixmap)),
            sampler: Default::default(),
        });
        self.ctx
            .set_paint_transform(Affine::translate((bounds.x0, bounds.y0)) * Affine::scale(1. / SCALE as f64));
        self.ctx.fill_rect(&bounds);
        self.ctx.set_paint_transform(Affine::IDENTITY);
    }

    fn reading(&mut self, x: f64, part: Component, level: Level) {
        let y = 84.;
        let [r, g, b, _] = crate::ui::battery_color(level).to_array();
        self.ctx.set_stroke(Stroke::new(2.6).with_caps(Cap::Round));
        self.ctx.set_paint(Color::from_rgba8(255, 255, 255, 40));
        self.ctx.stroke_path(&Circle::new((x, y), 21.).to_path(0.05));
        if level.percent > 0 {
            self.ctx.set_paint(Color::from_rgb8(r, g, b));
            self.ctx.stroke_path(
                &Ring::new(
                    (x, y),
                    (21., 21.),
                    -FRAC_PI_2,
                    TAU * level.percent.min(100) as f64 / 100.,
                    0.,
                )
                .to_path(0.05),
            );
        }
        let label = match part {
            Component::Single => {
                self.image(Art::LeftPod, x - 6., y, 22);
                self.image(Art::RightPod, x + 6., y, 22);
                "Écouteurs"
            }
            Component::Left => {
                self.image(Art::LeftPod, x, y, 34);
                "Gauche"
            }
            Component::Right => {
                self.image(Art::RightPod, x, y, 34);
                "Droite"
            }
            Component::Case => {
                self.image(Art::Case, x, y, 27);
                "Boîtier"
            }
        };
        if level.charging {
            self.ctx.set_paint(GREEN);
            self.ctx.fill_path(&Circle::new((x + 15., y + 15.), 7.).to_path(0.05));
            let mut bolt = BezPath::new();
            bolt.move_to((x + 17., y + 10.));
            for (dx, dy) in [(-3., 0.), (0., 0.), (-2., 5.), (3., -1.), (0., -1.)] {
                bolt.line_to((x + 15. + dx, y + 15. + dy));
            }
            bolt.close_path();
            self.ctx.set_paint(Color::from_rgb8(10, 30, 18));
            self.ctx.fill_path(&bolt);
        }
        self.text(label, (x as f32 + 30., 80.), 12., 64., MUTED);
        self.text(&format!("{} %", level.percent), (x as f32 + 30., 98.), 16., 59., WHITE);
    }
}

pub fn render(name: &str, battery: &Battery) -> Pixmap {
    let (w, h) = (WIDTH * SCALE, HEIGHT * SCALE);
    let mut card = Card {
        ctx: RenderContext::new(w, h),
        resources: Resources::new(),
        font: FontData::new(Blob::new(Arc::new(FONT)), 0),
    };
    let ctx = &mut card.ctx;
    ctx.set_transform(Affine::scale(SCALE as f64));
    let rect = Rect::new(14., 12., 350., 122.);
    ctx.set_paint(Color::from_rgba8(0, 0, 0, 110));
    ctx.fill_blurred_rounded_rect(&Rect::new(14., 16., 350., 126.), 26., 5.);
    let outline = rect.to_rounded_rect(26.).to_path(0.05);
    ctx.set_paint(
        Gradient::new_linear((14., 12.), (120., 140.))
            .with_stops([Color::from_rgba8(38, 43, 56, 248), Color::from_rgba8(17, 18, 23, 248)]),
    );
    ctx.fill_path(&outline);
    ctx.set_stroke(Stroke::new(1.));
    ctx.set_paint(Color::from_rgba8(255, 255, 255, 42));
    ctx.stroke_path(&outline);
    ctx.set_paint(GREEN);
    ctx.fill_path(&Circle::new((257., 36.), 3.5).to_path(0.05));
    card.text("Connectés", (267., 40.), 13., 70., GREEN);
    card.text(name, (35., 42.), 17., 207., WHITE);
    let readings = battery.readings();
    if readings.is_empty() {
        card.image(Art::LeftPod, 53., 84., 46);
        card.image(Art::RightPod, 80., 84., 46);
        card.text("Lecture de la batterie…", (115., 89.), 15., 209., MUTED);
    } else {
        let spacing = if readings.len() == 3 { 105. } else { 136. };
        let first = 159. - (readings.len() - 1) as f64 * spacing / 2.;
        for (i, (part, level)) in readings.into_iter().enumerate() {
            card.reading(first + i as f64 * spacing, part, level);
        }
    }
    let mut pixels = Pixmap::new(w, h);
    card.ctx.flush();
    card.ctx.render(&mut pixels, &mut card.resources);
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn card_with_and_without_case() {
        let demo = crate::ui::demo_status();
        let mut b = demo.battery;
        for variant in ["full", "buds", "pending"] {
            let img = render("AirPods Pro de Camille", &b);
            assert_eq!(img.data()[0].a, 0);
            assert!(img.data()[img.data().len() / 2 + WIDTH as usize].a > 240);
            if let Some(dir) = std::env::var_os("PODLINK_ART") {
                let png = crate::platform::png_rect(
                    img.width().into(),
                    img.height().into(),
                    &img.take_rgba8(ImageAlphaType::Alpha),
                );
                std::fs::write(std::path::Path::new(&dir).join(format!("{variant}.png")), png).unwrap();
            }
            if b.case.take().is_none() {
                b = Battery::default();
            }
        }
    }
}
