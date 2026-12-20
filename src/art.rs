//! Illustrations of the earbuds and the case, rendered pixel by pixel from
//! signed distance fields: glossy white plastic lit from the top left, with a
//! soft shadow, silicone tips, grilles and the case's lid seam.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Art {
    LeftPod,
    RightPod,
    Case,
}

impl Art {
    /// Width / height of the drawing.
    pub fn aspect(self) -> f32 {
        match self {
            Art::LeftPod | Art::RightPod => 0.78,
            Art::Case => 1.18,
        }
    }
}

// ------------------------------------------------------------------ distance fields

fn len(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

fn ellipse(x: f32, y: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    (len((x - cx) / rx, (y - cy) / ry) - 1.0) * rx.min(ry)
}

fn capsule(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    let (px, py, dx, dy) = (x - ax, y - ay, bx - ax, by - ay);
    let h = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    len(px - dx * h, py - dy * h) - r
}

fn rounded_box(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw + r;
    let qy = (y - cy).abs() - hh + r;
    len(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Smooth union: blends the bud into the stem like moulded plastic.
fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

/// One point of a drawing: its distance field and its colour (0-1 grey, or RGB).
struct Sample {
    d: f32,
    albedo: [f32; 3],
}

const WHITE: [f32; 3] = [0.965, 0.965, 0.97];
const SILICONE: [f32; 3] = [0.86, 0.865, 0.875];
const MESH: [f32; 3] = [0.26, 0.26, 0.29];
const SEAM: [f32; 3] = [0.70, 0.70, 0.72];

/// Left earbud seen from outside, in a 0.78 × 1 box: bud and tip on top, stem down.
fn pod(x: f32, y: f32) -> Sample {
    let head = ellipse(x, y, 0.43, 0.30, 0.25, 0.235);
    let tip = ellipse(x, y, 0.205, 0.335, 0.135, 0.165);
    let stem = capsule(x, y, 0.50, 0.42, 0.545, 0.93, 0.072);
    let body = smin(head, stem, 0.07);
    let d = body.min(tip);
    let mut albedo = WHITE;
    if tip < body - 0.004 {
        albedo = SILICONE;
    }
    // Speaker grille on the bud, proximity sensor, microphone at the stem's end.
    let grille = ellipse(x, y, 0.40, 0.445, 0.04, 0.018);
    let sensor = ellipse(x, y, 0.52, 0.19, 0.017, 0.017);
    let mic = ellipse(x, y, 0.548, 0.94, 0.026, 0.011);
    if grille < 0.0 || sensor < 0.0 || mic < 0.0 {
        albedo = MESH;
    }
    // Pressure sensor: a flat, slightly darker band on the stem.
    let band = capsule(x, y, 0.527, 0.62, 0.535, 0.76, 0.016);
    if band < 0.0 && albedo == WHITE {
        albedo = [0.90, 0.90, 0.91];
    }
    Sample { d, albedo }
}

/// The charging case seen from the front, in a 1.18 × 1 box.
fn case(x: f32, y: f32) -> Sample {
    let d = rounded_box(x, y, 0.59, 0.50, 0.55, 0.44, 0.30);
    let mut albedo = WHITE;
    // Lid seam.
    if (y - 0.36).abs() < 0.007 && d < -0.01 {
        albedo = SEAM;
    }
    // Status light.
    if ellipse(x, y, 0.59, 0.60, 0.022, 0.022) < 0.0 {
        albedo = [0.55, 0.56, 0.58];
    }
    Sample { d, albedo }
}

fn sample(art: Art, x: f32, y: f32) -> Sample {
    // Leave a margin for the shadow: draw at 88% of the box, a bit above centre.
    let k = 0.88;
    let (x, y) = ((x - art.aspect() * (1.0 - k) / 2.0) / k, (y - 0.03) / k);
    let mut s = match art {
        Art::LeftPod => pod(x, y),
        Art::RightPod => pod(Art::LeftPod.aspect() - x, y),
        Art::Case => case(x, y),
    };
    s.d *= k;
    s
}

// ------------------------------------------------------------------ rendering

/// Renders `art` into an RGBA image `height` pixels tall (not premultiplied).
pub fn render(art: Art, height: u32) -> (Vec<u8>, [usize; 2]) {
    let h = height as f32;
    let w = (h * art.aspect()).round() as u32;
    let px = 1.0 / h; // one pixel in drawing units
    let bevel = 0.11;
    // Height of the rounded surface: flat on top, curving down at the edges.
    let surface = |x: f32, y: f32| {
        let t = (-sample(art, x, y).d / bevel).clamp(0.0, 1.0);
        (1.0 - (1.0 - t) * (1.0 - t)).sqrt()
    };
    let light = norm([-0.45, -0.75, 0.62]);
    let half = norm([light[0], light[1], light[2] + 1.0]);
    let mut out = vec![0u8; (w * height * 4) as usize];
    for j in 0..height {
        for i in 0..w {
            let (x, y) = ((i as f32 + 0.5) * px, (j as f32 + 0.5) * px);
            let s = sample(art, x, y);
            let coverage = (0.5 - s.d / px).clamp(0.0, 1.0);
            // Soft shadow under the object, offset downwards.
            let sd = sample(art, x - 0.01, y - 0.035).d;
            let shadow = (1.0 - smoothstep(-0.02, 0.07, sd)) * 0.45;
            let k = ((j * w + i) * 4) as usize;
            if coverage <= 0.0 {
                out[k + 3] = (shadow * 255.0) as u8;
                continue;
            }
            let e = px * 1.5;
            let dx = surface(x + e, y) - surface(x - e, y);
            let dy = surface(x, y + e) - surface(x, y - e);
            let n = norm([-dx / (2.0 * e) * bevel, -dy / (2.0 * e) * bevel, 1.0]);
            let lambert = dot(n, light).max(0.0);
            let spec = dot(n, half).max(0.0).powf(48.0) * 0.55;
            // Ambient falls off towards the bottom, like a studio shot.
            let ambient = 0.74 - 0.08 * y;
            let glossy = if s.albedo == MESH { 0.2 } else { 1.0 };
            let c = s
                .albedo
                .map(|a| (a * (ambient + 0.32 * lambert) + spec * glossy).clamp(0.0, 1.0));
            // Over the shadow: alpha-composite.
            let a = coverage + shadow * (1.0 - coverage);
            for (ch, v) in c.iter().enumerate() {
                out[k + ch] = ((v * coverage / a.max(1e-3)) * 255.0) as u8;
            }
            out[k + 3] = (a * 255.0) as u8;
        }
    }
    (out, [w as usize, height as usize])
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt();
    v.map(|c| c / l)
}

// ------------------------------------------------------------------ app icon

/// The PodLink icon: the two earbuds on a blue gradient disc, as RGBA.
pub fn app_icon(size: u32) -> Vec<u8> {
    let s = size as f32;
    let pod_h = (s * 0.66).round() as u32;
    let (left, [lw, lh]) = render(Art::LeftPod, pod_h);
    let (right, _) = render(Art::RightPod, pod_h);
    let mut px = vec![0u8; (size * size * 4) as usize];
    for j in 0..size {
        for i in 0..size {
            let (x, y) = ((i as f32 + 0.5) / s, (j as f32 + 0.5) / s);
            let disc = len(x - 0.5, y - 0.5) - 0.48;
            let a = (0.5 - disc * s).clamp(0.0, 1.0);
            let k = ((j * size + i) * 4) as usize;
            px[k] = (20.0 + 40.0 * y) as u8;
            px[k + 1] = (150.0 - 70.0 * y) as u8;
            px[k + 2] = (255.0 - 25.0 * y) as u8;
            px[k + 3] = (a * 255.0) as u8;
        }
    }
    // Pods side by side, slightly overlapping the centre.
    let top = ((s - lh as f32) / 2.0) as usize;
    let gap = (s * 0.02) as usize;
    let lx = (size as usize / 2).saturating_sub(lw + gap / 2) + lw / 8;
    let rx = size as usize / 2 + gap / 2 - lw / 8;
    for (img, ox) in [(&left, lx), (&right, rx)] {
        for j in 0..lh {
            for i in 0..lw {
                let (x, y) = (ox + i, top + j);
                if x >= size as usize || y >= size as usize {
                    continue;
                }
                let src = (j * lw + i) * 4;
                let dst = (y * size as usize + x) * 4;
                let sa = img[src + 3] as f32 / 255.0;
                let da = px[dst + 3] as f32 / 255.0;
                for c in 0..3 {
                    let v = img[src + c] as f32 * sa + px[dst + c] as f32 * (1.0 - sa);
                    px[dst + c] = v as u8;
                }
                px[dst + 3] = ((sa + da * (1.0 - sa)) * 255.0) as u8;
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `PODLINK_ART=dir cargo test art -- --ignored` writes the drawings as PNG.
    #[test]
    #[ignore]
    #[cfg(target_os = "linux")]
    fn export() {
        let dir = std::path::PathBuf::from(std::env::var("PODLINK_ART").unwrap());
        for (art, name) in [(Art::LeftPod, "left"), (Art::RightPod, "right"), (Art::Case, "case")] {
            let (img, [w, h]) = render(art, 240);
            let png = crate::platform::png_rect(w as u32, h as u32, &img);
            std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
        }
        let icon = app_icon(256);
        std::fs::write(dir.join("icon.png"), crate::platform::png_rect(256, 256, &icon)).unwrap();
    }

    #[test]
    fn renders_opaque_white_bodies() {
        for art in [Art::LeftPod, Art::RightPod, Art::Case] {
            let (img, [w, h]) = render(art, 120);
            assert_eq!(img.len(), w * h * 4);
            // Centre of the bud / case: opaque and bright.
            let (cx, cy) = match art {
                Art::LeftPod => (0.47, 0.27),
                Art::RightPod => (0.78 - 0.47, 0.27),
                Art::Case => (0.40, 0.70),
            };
            let k = (((cy * h as f32) as usize) * w + (cx * h as f32) as usize) * 4;
            assert_eq!(img[k + 3], 255, "{art:?}");
            assert!(img[k] > 180, "{art:?} too dark: {}", img[k]);
            // Corners stay transparent.
            assert!(img[3] < 10);
        }
    }
}
