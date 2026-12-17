//! FEMME's surface as Bevy's window.
//!
//! Bevy normally opens its own window through winit. Here there is no winit: the host made
//! the surface, and Bevy only has to draw on it. Bevy's renderer creates its swapchain for
//! any window entity that carries a `RawHandleWrapper` (the pair of raw window and display
//! handles), wherever those handles came from. So the bed spawns the window entity itself,
//! with a `RawHandleWrapper` made from the host's handles, and does by hand the little that
//! winit would have done for it: keep the size, the scale and the cursor up to date and
//! write the window messages.

use bevy::ecs::message::Message;
use bevy::prelude::*;
use bevy::window::{
    PrimaryWindow, RawHandleWrapper, RawHandleWrapperHolder, WindowBackendScaleFactorChanged,
    WindowCreated, WindowEvent, WindowResized, WindowResolution, WindowScaleFactorChanged,
    WindowWrapper,
};
use femme_app_abi::{FemmeSize, FemmeSurface};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle, WindowHandle, XcbDisplayHandle,
    XcbWindowHandle, XlibDisplayHandle, XlibWindowHandle,
};
use std::num::NonZeroU32;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

/// The host's surface, in the handle types Bevy and wgpu take.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ForeignSurface {
    window: RawWindowHandle,
    display: RawDisplayHandle,
}

// SAFETY: these are the host's pointers and ids, copied. The interface promises they stay
// valid from `femme_app_start` until `femme_app_stop` has returned, and `femme_app_stop`
// returns only after the thread that uses them has ended. Drawing on them from a thread
// other than the host's is what the interface is for: Vulkan gives a Wayland surface its own
// event queue, and X11 connections are thread-safe as the interface requires them to be.
unsafe impl Send for ForeignSurface {}
// SAFETY: as above; the struct is never mutated.
unsafe impl Sync for ForeignSurface {}

impl ForeignSurface {
    /// Reads the host's description. `None` for a kind this build does not know or a
    /// description with a null handle.
    pub(crate) fn from_abi(surface: &FemmeSurface) -> Option<Self> {
        if let Some(w) = surface.as_wayland() {
            return Some(Self {
                window: WaylandWindowHandle::new(NonNull::new(w.surface)?).into(),
                display: WaylandDisplayHandle::new(NonNull::new(w.display)?).into(),
            });
        }
        if let Some(x) = surface.as_xcb() {
            let mut window = XcbWindowHandle::new(NonZeroU32::new(x.window)?);
            window.visual_id = NonZeroU32::new(x.visual_id);
            return Some(Self {
                window: window.into(),
                display: XcbDisplayHandle::new(NonNull::new(x.connection), x.screen).into(),
            });
        }
        if let Some(x) = surface.as_xlib() {
            let mut window = XlibWindowHandle::new(x.window as _);
            window.visual_id = x.visual_id as _;
            return Some(Self {
                window: window.into(),
                display: XlibDisplayHandle::new(NonNull::new(x.display), x.screen).into(),
            });
        }
        None
    }
}

impl HasWindowHandle for ForeignSurface {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the handle is live for as long as the app runs (see the Send impl).
        Ok(unsafe { WindowHandle::borrow_raw(self.window) })
    }
}

impl HasDisplayHandle for ForeignSurface {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        // SAFETY: as above.
        Ok(unsafe { DisplayHandle::borrow_raw(self.display) })
    }
}

/// A size the renderer can use: no zero side, and a scale that is a real positive number.
pub(crate) fn sane(size: FemmeSize) -> FemmeSize {
    FemmeSize {
        width: size.width.max(1),
        height: size.height.max(1),
        scale: if size.scale.is_finite() && size.scale > 0.0 {
            size.scale
        } else {
            1.0
        },
    }
}

/// The window entity the bed made for the host's surface: Bevy's primary window.
#[derive(Resource, Debug, Clone, Copy)]
pub struct FemmeWindow(pub Entity);

/// The window component for a surface of this size, with no handles yet.
pub(crate) fn window(size: FemmeSize) -> Window {
    let size = sane(size);
    let mut resolution = WindowResolution::new(size.width, size.height);
    resolution.set_scale_factor(size.scale);
    Window {
        resolution,
        title: "FEMME app".into(),
        // The host owns the frame around the surface, and says when the screen has the focus.
        decorations: false,
        focused: false,
        ..default()
    }
}

/// Spawns Bevy's primary window on the host's surface.
///
/// This must happen before the render plugin is added: when it starts, it looks for the
/// primary window's handles and picks a GPU adapter that can present to that surface.
pub(crate) fn spawn_window(
    world: &mut World,
    surface: ForeignSurface,
    size: FemmeSize,
) -> Result<Entity, HandleError> {
    let handles = RawHandleWrapper::new(&WindowWrapper::new(surface))?;
    let holder = RawHandleWrapperHolder(Arc::new(Mutex::new(Some(handles.clone()))));
    Ok(world
        .spawn((window(size), PrimaryWindow, handles, holder))
        .id())
}

/// Writes a window message the two ways Bevy reads them: by its own type, and inside the
/// `WindowEvent` list (which picking reads).
pub(crate) fn send<M>(world: &mut World, message: M)
where
    M: Message + Clone + Into<WindowEvent>,
{
    world.write_message(message.clone());
    world.write_message::<WindowEvent>(message.into());
}

/// Tells Bevy the window exists. After the window plugin is added: it defines the message.
pub(crate) fn announce(world: &mut World, window: Entity) {
    send(world, WindowCreated { window });
}

/// The surface changed size or scale. The renderer sees the new physical size at its next
/// extract and reconfigures the swapchain.
pub(crate) fn resize(world: &mut World, window: Entity, size: FemmeSize) {
    let size = sane(size);
    let Some(mut win) = world.get_mut::<Window>(window) else {
        return;
    };
    let old_scale = win.resolution.scale_factor();
    let unchanged = win.resolution.physical_width() == size.width
        && win.resolution.physical_height() == size.height
        && old_scale == size.scale;
    if unchanged {
        return;
    }
    win.resolution
        .set_physical_resolution(size.width, size.height);
    win.resolution.set_scale_factor(size.scale);
    let (width, height) = (win.width(), win.height());

    if old_scale != size.scale {
        let scale_factor = f64::from(size.scale);
        send(
            world,
            WindowBackendScaleFactorChanged {
                window,
                scale_factor,
            },
        );
        send(
            world,
            WindowScaleFactorChanged {
                window,
                scale_factor,
            },
        );
    }
    send(
        world,
        WindowResized {
            window,
            width,
            height,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ffi::c_void;

    fn pointer() -> *mut c_void {
        // Never dereferenced: the handle types only carry it.
        NonNull::<u8>::dangling().as_ptr().cast()
    }

    #[test]
    fn each_kind_of_surface_becomes_its_handles() {
        let p = pointer();
        let wayland = ForeignSurface::from_abi(&FemmeSurface::wayland(p, p)).unwrap();
        assert!(matches!(wayland.window, RawWindowHandle::Wayland(_)));
        assert!(matches!(wayland.display, RawDisplayHandle::Wayland(_)));

        let xcb = ForeignSurface::from_abi(&FemmeSurface::xcb(p, 41, 7, 2)).unwrap();
        let RawWindowHandle::Xcb(window) = xcb.window else {
            panic!("not xcb")
        };
        assert_eq!(
            (window.window.get(), window.visual_id.map(NonZeroU32::get)),
            (41, Some(7))
        );
        let RawDisplayHandle::Xcb(display) = xcb.display else {
            panic!("not xcb")
        };
        assert_eq!(display.screen, 2);

        let xlib = ForeignSurface::from_abi(&FemmeSurface::xlib(p, 42, 0, 1)).unwrap();
        let RawWindowHandle::Xlib(window) = xlib.window else {
            panic!("not xlib")
        };
        assert_eq!(window.window, 42);
    }

    #[test]
    fn a_surface_this_build_cannot_use_is_refused() {
        let p = pointer();
        assert!(
            ForeignSurface::from_abi(&FemmeSurface::wayland(p, std::ptr::null_mut())).is_none()
        );
        let mut later = FemmeSurface::wayland(p, p);
        later.kind = 4;
        assert!(ForeignSurface::from_abi(&later).is_none());
    }

    #[test]
    fn a_size_is_made_usable() {
        let s = sane(FemmeSize {
            width: 0,
            height: 0,
            scale: 0.0,
        });
        assert_eq!((s.width, s.height, s.scale), (1, 1, 1.0));
        assert_eq!(
            sane(FemmeSize {
                width: 9,
                height: 9,
                scale: f32::NAN
            })
            .scale,
            1.0
        );
        assert_eq!(
            sane(FemmeSize {
                width: 9,
                height: 9,
                scale: 1.25
            })
            .scale,
            1.25
        );
    }

    #[test]
    fn the_window_has_the_pixels_it_was_given_and_logical_size_by_scale() {
        let w = window(FemmeSize {
            width: 2000,
            height: 1000,
            scale: 1.25,
        });
        assert_eq!((w.physical_width(), w.physical_height()), (2000, 1000));
        assert_eq!((w.width(), w.height()), (1600.0, 800.0));
        assert!(!w.focused && !w.decorations);
    }
}
