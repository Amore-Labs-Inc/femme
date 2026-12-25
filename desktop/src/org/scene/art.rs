//! A scene's pictures, cut out of their sheets and enlarged to the size they are painted in, each
//! frame a small texture of its own. All of it is made on a background thread; the window only
//! paints. Enlarging by whole steps here, and not on the GPU, is what keeps the pixels sharp: gpui
//! smooths a picture that is not drawn at its own size.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use gpui::{RenderImage, Rgba};
use image::{Frame, ImageBuffer, ImageFormat, ImageReader, Limits, RgbaImage};

use super::{Cut, File, Scene, What};
use crate::org::model::Org;

/// The most memory one sheet may take, decoded.
const SHEET_MAX: u64 = 64 << 20;

/// A part of a sheet without the clear pixels around it.
#[derive(Clone)]
pub struct Picture {
    /// The texture, `step` device pixels to an art pixel.
    pub image: Arc<RenderImage>,
    /// Where it lies in the part it was cut from, and its size, in art pixels.
    pub at: Cut,
}

/// A scene, ready to paint.
pub struct Art {
    /// The file.
    pub scene: Scene,
    /// Device pixels to an art pixel.
    pub step: u32,
    /// The colour around the picture: that of its top left corner.
    pub ground: Rgba,
    pictures: HashMap<String, HashMap<Cut, Picture>>,
}

fn sheet(name: &str, files: &[File]) -> Result<RgbaImage, String> {
    let file = files.iter().find(|(n, _)| *n == name);
    let (_, bytes) = file.ok_or_else(|| format!("{name} is not in the folder"))?;
    let mut reader = ImageReader::with_format(Cursor::new(*bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_alloc = Some(SHEET_MAX);
    reader.limits(limits);
    let read = reader.decode().map_err(|e| format!("{name}: {e}"))?;
    Ok(read.into_rgba8())
}

/// The part `src` of `sheet` without the clear pixels around what is drawn; `None`: all of it is.
fn trim(sheet: &RgbaImage, src: Cut) -> Option<Cut> {
    let (mut left, mut top, mut right, mut bottom) = (src.w, src.h, 0, 0);
    for y in 0..src.h {
        for x in 0..src.w {
            if sheet.get_pixel((src.x + x) as u32, (src.y + y) as u32)[3] > 0 {
                (left, right) = (left.min(x), right.max(x + 1));
                (top, bottom) = (top.min(y), bottom.max(y + 1));
            }
        }
    }
    (left < right).then_some(Cut {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    })
}

/// Cuts `src` out of `sheet` and makes every pixel a square of `step`.
fn cut(sheet: &RgbaImage, src: Cut, step: u32) -> Option<Picture> {
    let at = trim(sheet, src)?;
    let (w, h) = (at.w as u32 * step, at.h as u32 * step);
    let (left, top) = ((src.x + at.x) as u32, (src.y + at.y) as u32);
    let mut out: Vec<u8> = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..at.h as u32 {
        let row = out.len();
        for x in 0..at.w as u32 {
            let [r, g, b, a] = sheet.get_pixel(left + x, top + y).0;
            for _ in 0..step {
                // The order the screen takes.
                out.extend([b, g, r, a]);
            }
        }
        for _ in 1..step {
            out.extend_from_within(row..row + (w * 4) as usize);
        }
    }
    let buffer = ImageBuffer::from_raw(w, h, out)?;
    let image = Arc::new(RenderImage::new(vec![Frame::new(buffer)]));
    Some(Picture { image, at })
}

/// Whether the scene in `files` can show `org`, judged from its file and the sizes of its pictures
/// only: no picture is decoded, so a scene that does not fit costs next to nothing.
pub fn fits(files: &[File], org: &Org) -> Result<(), String> {
    let json = files.iter().find(|(n, _)| *n == "scene.json");
    let (_, json) = json.ok_or("scene.json is not in the folder")?;
    let scene = Scene::read(json, |name| {
        let (_, bytes) = files
            .iter()
            .find(|(n, _)| *n == name)
            .ok_or_else(|| format!("{name} is not in the folder"))?;
        ImageReader::new(Cursor::new(*bytes))
            .with_guessed_format()
            .map_err(|e| format!("{name}: {e}"))?
            .into_dimensions()
            .map_err(|e| format!("{name}: {e}"))
    })?;
    scene.holds(org)
}

impl Art {
    /// Reads the scene in `files` and makes its pictures; or says why not. Slow: never on the
    /// window's thread.
    pub fn load(files: &[File], step: u32) -> Result<Art, String> {
        let json = files.iter().find(|(n, _)| *n == "scene.json");
        let (_, json) = json.ok_or("scene.json is not in the folder")?;
        let sheets: std::cell::RefCell<HashMap<String, RgbaImage>> = Default::default();
        let scene = Scene::read(json, |name| {
            let read = sheet(name, files)?;
            let size = read.dimensions();
            sheets.borrow_mut().insert(name.to_owned(), read);
            Ok(size)
        })?;
        let sheets = sheets.into_inner();
        let mut pictures: HashMap<String, HashMap<Cut, Picture>> = HashMap::new();
        let mut want: Vec<(&str, Cut)> = Vec::new();
        for d in &scene.draw {
            if let What::Piece { file, src, .. } = &d.what {
                want.push((file, src.unwrap_or_default()));
            }
        }
        want.extend(scene.poses().map(|f| (scene.atlas.as_str(), f.src)));
        let eggs = scene.eggs.iter().map(|e| &e.show);
        for l in scene.loops.iter().chain(eggs) {
            want.extend(l.frames.iter().map(|f| (l.file.as_str(), f.src)));
        }
        want.extend(scene.marks.values().map(|m| (m.file.as_str(), m.src)));
        for (file, src) in want {
            let of_file = pictures.entry(file.to_owned()).or_default();
            if of_file.contains_key(&src) {
                continue;
            }
            if let Some(picture) = cut(&sheets[file], src, step) {
                of_file.insert(src, picture);
            }
        }
        let first = scene.draw.iter().find_map(|d| match &d.what {
            What::Piece { file, src, .. } => {
                let src = src.unwrap_or_default();
                Some(sheets[file].get_pixel(src.x as u32, src.y as u32).0)
            }
            _ => None,
        });
        let [r, g, b, _] = first.ok_or("nothing is drawn")?.map(u32::from);
        Ok(Art {
            step,
            ground: crate::theme::rgb8(r << 16 | g << 8 | b),
            pictures,
            scene,
        })
    }

    /// The part `src` of `file`; `None` when there is nothing in it.
    pub fn picture(&self, file: &str, src: Cut) -> Option<&Picture> {
        self.pictures.get(file)?.get(&src)
    }

    /// Every texture, to give them back.
    pub fn into_images(self) -> impl Iterator<Item = Arc<RenderImage>> {
        let all = self.pictures.into_values().flat_map(HashMap::into_values);
        all.map(|p| p.image)
    }

    /// Every texture.
    #[cfg(test)]
    pub fn images(&self) -> impl Iterator<Item = &Arc<RenderImage>> {
        self.pictures
            .values()
            .flat_map(HashMap::values)
            .map(|p| &p.image)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bento_files, json};
    use super::*;

    /// A sheet of one byte pattern: pixel (x, y) is (x, y, 9), opaque from (1, 1) to (2, 3).
    fn small() -> RgbaImage {
        RgbaImage::from_fn(4, 5, |x, y| {
            let drawn = (1..3).contains(&x) && (1..4).contains(&y);
            image::Rgba([x as u8, y as u8, 9, if drawn { 255 } else { 0 }])
        })
    }

    #[test]
    fn a_picture_loses_its_clear_edge_and_every_pixel_becomes_a_square() {
        let all = Cut::from([0, 0, 4, 5]);
        let p = cut(&small(), all, 3).unwrap();
        assert_eq!(p.at, Cut::from([1, 1, 2, 3]));
        let size = p.image.size(0);
        assert_eq!((size.width.0, size.height.0), (6, 9));
        let bytes = p.image.as_bytes(0).unwrap();
        for (i, px) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i as u8 % 6 / 3 + 1, i as u8 / 6 / 3 + 1);
            assert_eq!(*px, [9, y, x, 255], "blue, green, red at {i}");
        }
        let clear = Cut::from([0, 0, 1, 5]);
        assert!(cut(&small(), clear, 3).is_none(), "nothing to draw");
    }

    #[test]
    fn the_bento_house_is_made_at_every_step() {
        for step in [2, 3] {
            let art = Art::load(&bento_files(), step).unwrap();
            let back = art
                .picture("back.png", Cut::from([0, 0, 640, 360]))
                .unwrap();
            assert_eq!(back.image.size(0).width.0 as u32, 640 * step);
            let frames = art.scene.poses().count();
            assert!(art.images().count() > frames, "everybody and the house");
            let n = art.images().count();
            assert_eq!(art.into_images().count(), n);
        }
    }

    #[test]
    fn a_folder_with_a_picture_missing_or_broken_says_which() {
        let without = |gone: &str| {
            let mut files = bento_files();
            files.retain(|(n, _)| *n != gone);
            files
        };
        let why = |files: &[File]| Art::load(files, 2).err().unwrap();
        assert!(why(&without("tables.png")).contains("tables.png"));
        assert!(why(&without("scene.json")).contains("scene.json"));
        let mut torn = without("cast.png");
        torn.push(("cast.png", b"not a picture"));
        assert!(why(&torn).contains("cast.png"));
        let mut empty = without("scene.json");
        empty.push(("scene.json", b"{}"));
        assert!(why(&empty).contains("scene.json"));
        assert!(!json().is_empty());
    }
}

#[cfg(test)]
mod fit_tests {
    use std::time::Instant;

    use super::fits;
    use crate::org::fixture::Fixture;
    use crate::org::scene::pick;

    #[test]
    fn a_scene_that_cannot_show_the_org_is_judged_from_its_file_alone() {
        let bento = pick::files("bento").expect("the bento house is in the build");
        let now = Instant::now();
        let busy = Fixture::new("busy", now).look(now);
        let newcomer = Fixture::new("newcomer", now).look(now);
        assert_eq!(fits(bento, &busy), Ok(()));
        assert!(fits(bento, &newcomer).is_err(), "somebody has no place");
        assert!(
            fits(&bento[..1], &busy).is_err(),
            "a folder that lacks its pictures"
        );
    }
}
