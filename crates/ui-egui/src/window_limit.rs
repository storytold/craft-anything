//! Keep each window within the largest texture the GPU can draw (#3326). A size saved before a GPU
//! change, or a very wide desktop, can ask for more pixels than that.

use std::sync::Arc;

use egui::{Context, Id, Vec2, ViewportCommand};

/// What a window was last told. `max` and `min` are in whole points at the window's own scale,
/// without the zoom: that is what winit keeps.
#[derive(Clone, Copy, PartialEq)]
struct Told {
    native: f32,
    zoom: f32,
    max: f32,
    min: Vec2,
    /// The size, in egui points, last found over the limit.
    over: Option<Vec2>,
}

#[derive(Clone, Copy)]
struct WindowLimit {
    /// The smallest size the window was built with, at the zoom of its first pass.
    built_min: Vec2,
    told: Option<Told>,
}

/// Call once a pass from inside a window: the main one and each activity window, with the smallest
/// size it was built with.
pub(crate) fn keep_within_gpu(ctx: &Context, smallest: impl Into<Vec2>) {
    // All windows share the GPU limit, which eframe reports only with a window's first input.
    let side_id = Id::unique("gpu-max-texture-side");
    let first = ctx.input(|i| i.raw.max_texture_side);
    if let Some(side) = first {
        let install_callback = ctx.data_mut(|d| {
            let install = d.get_temp::<usize>(side_id).is_none();
            d.insert_temp(side_id, side);
            install
        });
        if install_callback {
            ctx.on_end_pass("gpu-window-limit", Arc::new(move |ui| apply_limit(ui.ctx(), side_id)));
        }
    } else if ctx.data(|d| d.get_temp::<usize>(side_id)).is_none() {
        return;
    }

    // Remember the built minimum even if the first pass is discarded. Start over on reopening.
    let id = Id::unique(("gpu-window-limit", ctx.viewport_id()));
    if first.is_some() || ctx.data(|d| d.get_temp::<WindowLimit>(id)).is_none() {
        let built_min = smallest.into() * ctx.zoom_factor();
        ctx.data_mut(|d| d.insert_temp(id, WindowLimit { built_min, told: None }));
    }
}

fn apply_limit(ctx: &Context, side_id: Id) {
    // By now the UI has requested any extra pass it needs. egui-winit applies all queued commands
    // at the final zoom, so only the pass that will finish this frame sends size commands.
    if ctx.will_discard() {
        return;
    }
    let id = Id::unique(("gpu-window-limit", ctx.viewport_id()));
    let (Some(side), Some(mut window)) = ctx.data(|d| (d.get_temp::<usize>(side_id), d.get_temp::<WindowLimit>(id))) else { return };
    let side = side as f32;
    let (ppp, zoom) = (ctx.pixels_per_point(), ctx.zoom_factor());
    let native = ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or(1.0);
    // winit rounds a size to whole points at the window's scale (on Wayland, to the nearest one),
    // so the largest to ask for is the last whole one that fits.
    let max = (side / native).floor();
    // Not `ctx.viewport_rect()`, which is rounded to 1/32 point; and compared in whole pixels.
    let size = ctx.input(|i| i.viewport_rect()).size();
    let over = ((size * ppp).max_elem().round() > side).then_some(size);

    // A GPU that can't draw the smallest size wins: nothing shows past its limit, and Wayland
    // rejects a largest size under the smallest one.
    let before = window.told;
    let now = Told { native, zoom, max, min: window.built_min.min(Vec2::splat(max)), over };
    // Ask only when something changed: a viewport command asks for another frame.
    if before == Some(now) {
        return;
    }
    let had = before.map_or(window.built_min, |b| b.min);
    let min = (now.min != had).then(|| ViewportCommand::MinInnerSize(now.min / zoom));
    window.told = Some(now);
    ctx.data_mut(|d| d.insert_temp(id, window));
    let limit = before.is_none_or(|b| (b.native, b.zoom, b.max) != (native, zoom, max)).then(|| ViewportCommand::MaxInnerSize(Vec2::splat(max / zoom)));
    // Lower the smallest before the largest and raise it after, so they never cross.
    let lowering = now.min.x < had.x || now.min.y < had.y;
    for command in (if lowering { [min, limit] } else { [limit, min] }).into_iter().flatten() {
        ctx.send_viewport_cmd(command);
    }
    if let Some(size) = over {
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size.min(Vec2::splat(max / zoom))));
    }
}
