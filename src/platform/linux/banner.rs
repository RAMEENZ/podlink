//! A short-lived Wayland layer, not a regular window. No keyboard focus, pointer
//! interception, taskbar entry, reserved screen space or persistent graphics context.
mod card;

use crate::state::Battery;
use card::{HEIGHT, SCALE, WIDTH};
use smithay_client_toolkit::{
    reexports::{
        client::{
            Connection, Dispatch, QueueHandle, delegate_noop,
            globals::{GlobalListContents, registry_queue_init},
            protocol::{wl_compositor, wl_region, wl_registry, wl_shm, wl_surface},
        },
        protocols_wlr::layer_shell::v1::client::{
            zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
            zwlr_layer_surface_v1::{Anchor, Event, KeyboardInteractivity, ZwlrLayerSurfaceV1},
        },
    },
    shm::{Shm, slot::SlotPool},
};
use std::{
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct LayerState {
    configured: bool,
    closed: bool,
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for LayerState {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            Event::Configure { serial, .. } => {
                layer.ack_configure(serial);
                state.configured = true;
            }
            Event::Closed => state.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for LayerState {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(LayerState: ignore wl_compositor::WlCompositor);
delegate_noop!(LayerState: ignore wl_region::WlRegion);
delegate_noop!(LayerState: ignore wl_shm::WlShm);
delegate_noop!(LayerState: ignore wl_surface::WlSurface);
delegate_noop!(LayerState: ignore ZwlrLayerShellV1);

const LIFETIME: Duration = Duration::from_secs(5);

fn visibility(elapsed: Duration) -> f32 {
    let edge = (elapsed.as_secs_f32() / 0.32).min(LIFETIME.saturating_sub(elapsed).as_secs_f32() / 0.24);
    1. - (1. - edge.min(1.)).powi(3)
}

pub(crate) fn available() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return false;
    }
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };
    let Ok((globals, queue)) = registry_queue_init::<LayerState>(&conn) else {
        return false;
    };
    globals
        .bind::<ZwlrLayerShellV1, _, _>(&queue.handle(), 1..=1, ())
        .is_ok()
}

/// The provider returns None as soon as the connection is no longer current.
pub(super) fn show(read: impl Fn() -> Option<(String, Battery)>) -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<LayerState>(&conn)?;
    let qh = queue.handle();
    let shell: ZwlrLayerShellV1 = globals.bind(&qh, 1..=1, ())?;
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=4, ())?;
    let shm = Shm::from(globals.bind::<wl_shm::WlShm, _, _>(&qh, 1..=1, ())?);
    let surface = compositor.create_surface(&qh, ());
    let layer = shell.get_layer_surface(&surface, None, Layer::Top, "podlink".into(), &qh, ());
    layer.set_size(WIDTH.into(), HEIGHT.into());
    layer.set_anchor(Anchor::Top);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    let empty = compositor.create_region(&qh, ());
    surface.set_input_region(Some(&empty));
    empty.destroy();
    surface.set_buffer_scale(SCALE.into());
    surface.commit();
    let mut state = LayerState::default();
    let start = Instant::now();
    while !state.configured && !state.closed {
        queue.roundtrip(&mut state)?;
        if start.elapsed() > Duration::from_secs(1) {
            return Err("Bandeau indisponible".into());
        }
        if !state.configured {
            thread::sleep(Duration::from_millis(10));
        }
    }
    let (w, h) = (i32::from(WIDTH * SCALE), i32::from(HEIGHT * SCALE));
    let mut pool = SlotPool::new((w * h * 8) as usize, &shm)?;
    let Some(mut reading) = read() else { return Ok(()) };
    let mut pixels = card::render(&reading.0, &reading.1);
    let start = Instant::now();
    let mut last_alpha = 0;
    while !state.closed && start.elapsed() < LIFETIME {
        let Some(next) = read() else { break };
        let changed = reading != next;
        if changed {
            reading = next;
            pixels = card::render(&reading.0, &reading.1);
        }
        let alpha = (visibility(start.elapsed()) * 255.).round() as u16;
        if changed || alpha != last_alpha {
            let (buffer, canvas) = pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888)?;
            // wl_shm ARGB8888 is a native-endian, premultiplied pixel.
            for (dst, pixel) in canvas.as_chunks_mut::<4>().0.iter_mut().zip(pixels.data()) {
                let fade = |v: u8| (v as u16 * alpha / 255) as u8;
                let argb = u32::from_be_bytes([fade(pixel.a), fade(pixel.r), fade(pixel.g), fade(pixel.b)]);
                dst.copy_from_slice(&argb.to_ne_bytes());
            }
            layer.set_margin(4 - ((255 - alpha) as i32 * 18 / 255), 0, 0, 0);
            buffer.attach_to(&surface)?;
            surface.damage_buffer(0, 0, w, h);
            surface.commit();
            queue.roundtrip(&mut state)?;
            last_alpha = alpha;
        }
        // The compositor keeps displaying the last frame. No redraws while idle.
        let delay = if alpha == 255 && start.elapsed() < Duration::from_millis(4600) {
            120
        } else {
            16
        };
        thread::sleep(Duration::from_millis(delay));
    }
    layer.destroy();
    surface.destroy();
    conn.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_entrance_and_exit() {
        assert_eq!(visibility(Duration::ZERO), 0.);
        assert_eq!(visibility(Duration::from_secs(2)), 1.);
        assert_eq!(visibility(LIFETIME), 0.);
        assert_eq!(visibility(LIFETIME + Duration::from_secs(1)), 0.);
    }
}
