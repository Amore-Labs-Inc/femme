//! `--inside`: the app in a rectangle of the runner's window, the way FEMME's desktop shows it.
//!
//! The runner draws the rest of the window itself ([`Chrome`]) and puts the app on a region
//! inside it ([`Region`], a Wayland sub-surface): the very code the desktop uses. So this
//! mode answers, with no FEMME, whether an app and its host can each draw with a GPU of
//! their own in one process and one window, and whether the region follows the window.

use crate::chrome::{Chrome, Rect};
use femme_app_abi::{FemmeSize, FemmeSurface};
use femme_app_host::wayland::{Layer, Region};
use std::sync::Arc;
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::Window;

/// Where the app's rectangle is: what is left of the window after these margins (left, top,
/// right, bottom, in logical pixels). Two of them, so a run can move and resize the
/// rectangle without the window changing.
const LAYOUTS: [[f64; 4]; 2] = [[220.0, 48.0, 24.0, 24.0], [120.0, 110.0, 170.0, 70.0]];

const BACK: [f32; 4] = [0.07, 0.08, 0.11, 1.0];
const BAR: [f32; 4] = [0.12, 0.14, 0.19, 1.0];
const MENU: [f32; 4] = [0.93, 0.55, 0.18, 1.0];
const MENU_ROW: [f32; 4] = [0.99, 0.80, 0.52, 1.0];
/// Alpha 0: nothing of the window here, so what is under it shows.
const HOLE: [f32; 4] = [0.0, 0.0, 0.0, 0.0];

pub struct Inside {
    // Before `chrome` and `window`: the region is a child of the window's surface.
    region: Region,
    chrome: Chrome,
    window: Arc<Window>,
    layout: usize,
}

impl Inside {
    pub fn new(window: Arc<Window>, layer: Layer) -> Result<Self, String> {
        let no_handle = |e| format!("the window has no handle to give: {e}");
        let surface = window.window_handle().map_err(no_handle)?.as_raw();
        let display = window.display_handle().map_err(no_handle)?.as_raw();
        let (RawWindowHandle::Wayland(surface), RawDisplayHandle::Wayland(display)) =
            (surface, display)
        else {
            return Err("--inside works on Wayland only".into());
        };
        // The runner's own drawing first, as in FEMME: its GPU device exists before any app.
        let chrome = Chrome::new(window.clone(), layer == Layer::Below)?;
        // SAFETY: both are this window's live handles, and `window` is held by the same
        // struct, after the region (fields drop in order).
        let region =
            unsafe { Region::new(display.display.as_ptr(), surface.surface.as_ptr(), layer) }
                .map_err(|e| e.to_string())?;
        let mut inside = Self {
            region,
            chrome,
            window,
            layout: 0,
        };
        inside.arrange();
        Ok(inside)
    }

    pub fn surface(&self) -> FemmeSurface {
        self.region.surface()
    }

    /// One line on how the two are stacked, for the log.
    pub fn describe(&self) -> String {
        let how = match (self.region.layer(), self.chrome.see_through) {
            (Layer::Above, _) => "over the window",
            (Layer::Below, true) => "under the window, seen through a hole",
            (Layer::Below, false) => {
                "under the window, but the window system gave no see-through window: it will not show"
            }
        };
        let scaled = if self.region.scales() {
            ""
        } else {
            " (no viewporter: wrong size at a display scale other than 1)"
        };
        format!("{how}{scaled}")
    }

    /// The app's rectangle in the window's logical pixels: x, y, width, height.
    fn rect(&self) -> [f64; 4] {
        let scale = self.window.scale_factor();
        let size = self.window.inner_size().to_logical::<f64>(scale);
        let [left, top, right, bottom] = LAYOUTS[self.layout];
        [
            left,
            top,
            (size.width - left - right).max(16.0),
            (size.height - top - bottom).max(16.0),
        ]
    }

    /// The app's rectangle in physical pixels: x, y, width, height.
    fn pixels(&self) -> [f64; 4] {
        let scale = self.window.scale_factor();
        self.rect().map(|n| (n * scale).round())
    }

    /// The size to tell the app.
    pub fn size(&self, scale: Option<f32>) -> FemmeSize {
        let [_, _, width, height] = self.pixels();
        FemmeSize {
            width: width as u32,
            height: height as u32,
            scale: scale.unwrap_or(self.window.scale_factor() as f32),
        }
    }

    /// A position in the window (physical pixels) as the app sees it, or `None` outside its
    /// rectangle.
    pub fn to_app(&self, x: f64, y: f64) -> Option<(f32, f32)> {
        let [left, top, width, height] = self.pixels();
        let (x, y) = (x - left, y - top);
        (x >= 0.0 && y >= 0.0 && x < width && y < height).then_some((x as f32, y as f32))
    }

    /// Puts the region where the layout says and draws the window again. A region moves
    /// only when its window commits a frame, so the two always go together.
    pub fn arrange(&mut self) {
        let [x, y, width, height] = self.rect().map(|n| n.round() as i32);
        self.region.place(x, y, width, height);
        self.paint();
    }

    pub fn paint(&mut self) {
        let size = self.window.inner_size();
        self.chrome.resize(size.width, size.height);
        let scale = self.window.scale_factor() as f32;
        let [x, y, width, height] = self.rect().map(|n| n as f32);
        let rect = |x: f32, y: f32, w: f32, h: f32, colour| Rect {
            x: x * scale,
            y: y * scale,
            w: w * scale,
            h: h * scale,
            colour,
        };
        let mut rects = vec![
            rect(0.0, 0.0, x - 12.0, size.height as f32 / scale, BAR),
            rect(x, 12.0, width, y - 24.0, BAR),
        ];
        if self.region.layer() == Layer::Below && self.chrome.see_through {
            rects.push(rect(x, y, width, height, HOLE));
        }
        // Something of the window's own that overlaps the app, as a menu of FEMME's would:
        // below, it is drawn over the app; above, the app covers the part inside its rectangle.
        rects.push(rect(x - 80.0, y + 60.0, 260.0, 150.0, MENU));
        for row in 0..3 {
            rects.push(rect(
                x - 64.0,
                y + 78.0 + row as f32 * 40.0,
                228.0,
                28.0,
                MENU_ROW,
            ));
        }
        self.chrome.paint(BACK, &rects);
    }

    /// Moves and resizes the app's rectangle inside the unchanged window.
    pub fn next_layout(&mut self) {
        self.layout = (self.layout + 1) % LAYOUTS.len();
        self.arrange();
    }

    pub fn pump(&mut self) {
        self.region.pump();
    }
}
