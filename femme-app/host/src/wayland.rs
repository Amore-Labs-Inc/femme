//! A place inside another program's Wayland window for an app to draw on.
//!
//! The host has a window of its own (FEMME's, or the runner's with `--inside`) and wants the
//! app in a rectangle of it. On Wayland that is a sub-surface: a second `wl_surface`, tied to
//! the window's, which the compositor puts together with it. The app draws on the second
//! surface from its own thread and the host never touches its pixels.
//!
//! The host's toolkit owns the connection to the compositor and does not hand out the objects
//! this needs (`wl_compositor`, `wl_subcompositor`). So [`Region`] talks to the same
//! connection through a second, borrowed handle of its own: it asks for the globals once more
//! and creates its two objects with them. The window's own `wl_surface` comes in as a bare
//! pointer and is only ever named as the parent.

use femme_app_abi::FemmeSurface;
use std::ffi::c_void;
use std::fmt;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

/// Whether the app is drawn over the window's own pixels or under them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// Over the window: whatever the window draws inside the rectangle is covered.
    Above,
    /// Under the window: it shows only where the window's own pixels are transparent, and
    /// anything the window draws there (a menu) is over the app.
    Below,
}

/// Why no region could be made.
#[derive(Debug)]
pub enum RegionError {
    /// The pointer is not a `wl_surface` of this connection.
    NotASurface,
    /// The compositor lacks something every desktop compositor has.
    Missing(&'static str),
    /// The connection to the compositor failed.
    Connection(String),
}

impl fmt::Display for RegionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotASurface => f.write_str("the window's surface could not be used"),
            Self::Missing(what) => write!(f, "the window system has no {what}"),
            Self::Connection(why) => write!(f, "the window system did not answer: {why}"),
        }
    }
}

impl std::error::Error for RegionError {}

// What the compositor offers, as far as a region needs it.
#[derive(Default)]
struct Globals {
    compositor: Option<WlCompositor>,
    subcompositor: Option<WlSubcompositor>,
    viewporter: Option<WpViewporter>,
}

impl Dispatch<WlRegistry, ()> for Globals {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        // Version 1 of each has everything used here. The compositor is bound up to 4 because
        // the surface inherits that version, and a graphics driver reports the changed part of
        // a frame in the better way (buffer coordinates) only from 4 on.
        match interface.as_str() {
            "wl_compositor" => {
                state.compositor = Some(registry.bind(name, version.min(4), queue, ()))
            }
            "wl_subcompositor" => state.subcompositor = Some(registry.bind(name, 1, queue, ())),
            "wp_viewporter" => state.viewporter = Some(registry.bind(name, 1, queue, ())),
            _ => {}
        }
    }
}

// None of these objects says anything a region acts on (a surface's enter and leave, its
// preferred scale): the events are taken off the queue and dropped.
delegate_noop!(Globals: ignore WlCompositor);
delegate_noop!(Globals: ignore WlSubcompositor);
delegate_noop!(Globals: ignore WpViewporter);
delegate_noop!(Globals: ignore WlSurface);
delegate_noop!(Globals: ignore WlSubsurface);
delegate_noop!(Globals: ignore WlRegion);
delegate_noop!(Globals: ignore WpViewport);

/// A rectangle of a window that an app draws on. Dropping it takes the rectangle away.
///
/// Stop the app before dropping this: the app draws on the surface until `stop` returns.
pub struct Region {
    connection: Connection,
    queue: EventQueue<Globals>,
    globals: Globals,
    display: *mut c_void,
    parent: WlSurface,
    child: WlSurface,
    sub: WlSubsurface,
    viewport: Option<WpViewport>,
    placed: Option<[i32; 4]>,
    layer: Layer,
}

impl Region {
    /// Makes an empty region in the window whose surface is `parent`.
    ///
    /// Nothing shows until the app has drawn a frame, and [`place`](Self::place) says where.
    ///
    /// # Safety
    /// `display` is the process's live `wl_display` and `parent` a live `wl_surface` of it
    /// (the handles a toolkit gives through `raw-window-handle`), and both outlive the region.
    pub unsafe fn new(
        display: *mut c_void,
        parent: *mut c_void,
        layer: Layer,
    ) -> Result<Self, RegionError> {
        if display.is_null() || parent.is_null() {
            return Err(RegionError::NotASurface);
        }
        // SAFETY: the caller's promise. "Foreign" means the display is not closed when this
        // handle goes: it belongs to the toolkit.
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);
        // A queue of our own, so the toolkit never sees events of our objects, nor we its.
        let mut queue = connection.new_event_queue::<Globals>();
        let handle = queue.handle();
        let _registry = connection.display().get_registry(&handle, ());
        let mut globals = Globals::default();
        queue
            .roundtrip(&mut globals)
            .map_err(|e| RegionError::Connection(e.to_string()))?;

        let compositor = globals
            .compositor
            .clone()
            .ok_or(RegionError::Missing("wl_compositor"))?;
        let subcompositor = globals
            .subcompositor
            .clone()
            .ok_or(RegionError::Missing("wl_subcompositor"))?;

        // SAFETY: the caller's promise; the interface is checked against the object's own.
        let parent = unsafe { ObjectId::from_ptr(WlSurface::interface(), parent.cast()) }
            .ok()
            .and_then(|id| WlSurface::from_id(&connection, id).ok())
            .ok_or(RegionError::NotASurface)?;

        let child = compositor.create_surface(&handle, ());
        let sub = subcompositor.get_subsurface(&child, &parent, &handle, ());
        // The app draws at its own pace: its frames must not wait for the window's.
        sub.set_desync();
        // The pointer and the keyboard stay the window's. With no input region the child
        // would take every click inside it, and the host could not forward anything.
        let nowhere = compositor.create_region(&handle, ());
        child.set_input_region(Some(&nowhere));
        nowhere.destroy();
        // With a viewport the app's pixels are shown at the size we say, whatever the
        // display's scale: the app draws physical pixels, the window is laid out in logical.
        let viewport = globals
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(&child, &handle, ()));

        let mut region = Self {
            connection,
            queue,
            globals,
            display,
            parent,
            child,
            sub,
            viewport,
            placed: None,
            layer: Layer::Above,
        };
        region.set_layer(layer);
        region.flush();
        Ok(region)
    }

    /// The surface to start the app on.
    pub fn surface(&self) -> FemmeSurface {
        FemmeSurface::wayland(self.display, self.child.id().as_ptr().cast())
    }

    /// False when the compositor cannot scale the app's pixels for us: then a display scale
    /// other than 1 shows the app at the wrong size.
    pub fn scales(&self) -> bool {
        self.viewport.is_some()
    }

    /// Puts the region at `x`, `y` of the window, `width` by `height`, in the window's own
    /// (logical) units.
    ///
    /// The position takes effect when the window next draws a frame (the protocol ties it to
    /// the parent), the size when the app next does.
    pub fn place(&mut self, x: i32, y: i32, width: i32, height: i32) {
        let wanted = [x, y, width.max(1), height.max(1)];
        if self.placed == Some(wanted) {
            return;
        }
        self.placed = Some(wanted);
        self.sub.set_position(x, y);
        if let Some(viewport) = &self.viewport {
            viewport.set_destination(wanted[2], wanted[3]);
        }
        self.flush();
    }

    pub fn layer(&self) -> Layer {
        self.layer
    }

    /// Moves the app over or under the window's own pixels. Takes effect when the window next
    /// draws a frame.
    pub fn set_layer(&mut self, layer: Layer) {
        self.layer = layer;
        match layer {
            Layer::Above => self.sub.place_above(&self.parent),
            Layer::Below => self.sub.place_below(&self.parent),
        }
        self.flush();
    }

    /// Takes what the compositor said to our objects off the queue. Call it now and then
    /// (every frame is fine): nothing is acted on, but an unread queue only grows.
    pub fn pump(&mut self) {
        let _ = self.queue.dispatch_pending(&mut self.globals);
    }

    fn flush(&self) {
        let _ = self.connection.flush();
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        self.sub.destroy();
        self.child.destroy();
        self.flush();
    }
}

impl fmt::Debug for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Region")
            .field("placed", &self.placed)
            .field("layer", &self.layer)
            .finish_non_exhaustive()
    }
}
