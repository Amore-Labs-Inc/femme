//! One GPU device for the life of the process, shared by every run of the app.
//!
//! Left alone, Bevy makes a new GPU instance and device each time an app starts and drops
//! them when it ends. Dropped is not destroyed, though: shader pipelines are compiled on
//! worker threads that outlive the app, and each holds the device until its compile is
//! done. So after a quick stop the old device could still be alive, and be torn down a
//! moment later, while the next run was already drawing on the same surface. On the NVIDIA
//! driver that crashed the whole process inside `vkQueuePresentKHR` (seen on the second of
//! a hundred one-second runs; a crash here is a crash of FEMME).
//!
//! Keeping the first run's instance, adapter, device and queue and handing them to every
//! later run (Bevy calls this manual render creation) removes the teardown altogether:
//! nothing is destroyed while anything else draws. It also makes a second start faster,
//! and FEMME's own GPU device never sees one of ours go away next to it.
//!
//! What a stopped app still frees is everything it made *on* the device: the swapchain,
//! its pipelines, buffers and textures. An idle device costs no GPU time.
//!
//! `FEMME_APP_FRESH_GPU=1` turns the keeping off, for measuring the difference only: with
//! it a stopped app's memory use is lower (the driver's share goes with the device) and
//! the crash above is back.
//!
//! The kept device is never replaced. If the driver ever loses it (a GPU reset), the app
//! will not draw again until FEMME is restarted; that trade is deliberate, since the way
//! to replace it is the teardown this module exists to avoid.

use bevy::prelude::*;
use bevy::render::renderer::{
    RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue,
};
use bevy::render::settings::RenderCreation;
use bevy::render::{RenderApp, RenderPlugin};
use std::sync::{Mutex, MutexGuard};

struct Gpu {
    device: RenderDevice,
    queue: RenderQueue,
    adapter_info: RenderAdapterInfo,
    adapter: RenderAdapter,
    instance: RenderInstance,
}

static KEPT: Mutex<Option<Gpu>> = Mutex::new(None);

// A panic elsewhere while this was locked leaves it whole: it is only ever replaced.
fn kept() -> MutexGuard<'static, Option<Gpu>> {
    KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn fresh_every_run() -> bool {
    std::env::var_os("FEMME_APP_FRESH_GPU").is_some()
}

/// The render plugin for a run that reuses the kept GPU. `None` on the first run, when
/// there is none yet and Bevy's own plugin picks an adapter for the surface.
pub(crate) fn render_plugin() -> Option<RenderPlugin> {
    if fresh_every_run() {
        return None;
    }
    let kept = kept();
    let gpu = kept.as_ref()?;
    Some(RenderPlugin {
        render_creation: RenderCreation::manual(
            gpu.device.clone(),
            gpu.queue.clone(),
            gpu.adapter_info.clone(),
            gpu.adapter.clone(),
            gpu.instance.clone(),
        ),
        ..default()
    })
}

/// Keeps the GPU this app was given, if none is kept yet. Call it once the plugins have
/// finished (the device exists) and before the render world moves to its own thread.
pub(crate) fn keep(app: &App) {
    let mut kept = kept();
    if kept.is_some() || fresh_every_run() {
        return;
    }
    let main = app.world();
    let render = app.get_sub_app(RenderApp).map(SubApp::world);
    let found = (
        main.get_resource::<RenderDevice>(),
        main.get_resource::<RenderQueue>(),
        main.get_resource::<RenderAdapterInfo>(),
        main.get_resource::<RenderAdapter>(),
        render.and_then(|world| world.get_resource::<RenderInstance>()),
    );
    if let (Some(device), Some(queue), Some(adapter_info), Some(adapter), Some(instance)) = found {
        *kept = Some(Gpu {
            device: device.clone(),
            queue: queue.clone(),
            adapter_info: adapter_info.clone(),
            adapter: adapter.clone(),
            instance: instance.clone(),
        });
    }
}
