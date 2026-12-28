//! Pictures made here, never read from a disk: small copies, moving pictures, and that a window
//! gives every texture back.

use gpui::{size, Render, TestAppContext, VisualTestContext};
use image::codecs::gif::GifEncoder;
use image::codecs::webp::WebPEncoder;
use image::{Delay, ExtendedColorType, Rgba};

use super::*;

pub(crate) const RED: [u8; 4] = [255, 0, 0, 255];
pub(crate) const GREEN: [u8; 4] = [0, 255, 0, 255];
pub(crate) const BLUE: [u8; 4] = [0, 0, 255, 255];

/// The limit on pictures made small at once, one for each test: tests run side by side, and one
/// that waited for the pictures of another would wait on a thread its own clock knows nothing of.
pub(super) fn shrinking() -> Arc<Semaphore> {
    thread_local! {
        static SHRINKING: Arc<Semaphore> = Arc::new(Semaphore::new(2));
    }
    SHRINKING.with(Arc::clone)
}

fn plain(w: u32, h: u32, colour: [u8; 4]) -> RgbaImage {
    RgbaImage::from_pixel(w, h, Rgba(colour))
}

fn encoded(picture: &RgbaImage, format: image::ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    let all = DynamicImage::ImageRgba8(picture.clone());
    let all = match format {
        image::ImageFormat::Jpeg => DynamicImage::ImageRgb8(all.into_rgb8()),
        _ => all,
    };
    all.write_to(&mut Cursor::new(&mut bytes), format).unwrap();
    bytes
}

pub(crate) fn png_of(picture: &RgbaImage) -> Arc<Image> {
    let bytes = encoded(picture, image::ImageFormat::Png);
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
}

/// A picture of one colour.
pub(crate) fn png(w: u32, h: u32, colour: [u8; 4]) -> Arc<Image> {
    png_of(&plain(w, h, colour))
}

/// A photo of `w` by `h` pixels that its EXIF tag turns a quarter.
fn turned_photo(w: u32, h: u32) -> Arc<Image> {
    let jpeg = encoded(&plain(w, h, RED), image::ImageFormat::Jpeg);
    let exif: &[u8] = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
    let mut out = jpeg[..2].to_vec();
    out.extend([0xFF, 0xE1]);
    out.extend(((exif.len() + 2) as u16).to_be_bytes());
    out.extend(exif);
    out.extend(&jpeg[2..]);
    Arc::new(Image::from_bytes(ImageFormat::Jpeg, out))
}

/// A GIF of one frame per colour, each staying `ms`.
pub(crate) fn gif(colours: &[[u8; 4]], ms: u32) -> Arc<Image> {
    gif_of((40, 30), colours, ms)
}

fn gif_of((w, h): (u32, u32), colours: &[[u8; 4]], ms: u32) -> Arc<Image> {
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        encoder
            .encode_frames(colours.iter().map(|c| {
                let delay = Delay::from_numer_denom_ms(ms, 1);
                Frame::from_parts(plain(w, h, *c), 0, 0, delay)
            }))
            .unwrap();
    }
    Arc::new(Image::from_bytes(ImageFormat::Gif, bytes))
}

/// An animated WebP of one frame per colour. The encoder writes stills only: their pictures are put
/// into the container by hand.
fn webp(colours: &[[u8; 4]], ms: u32) -> Arc<Image> {
    fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = name.to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }
    let three = |v: u32| v.to_le_bytes()[..3].to_vec();
    let (w, h) = (40, 30);
    let mut body = b"WEBP".to_vec();
    // Moves, with alpha.
    let head = [vec![0x12, 0, 0, 0], three(w - 1), three(h - 1)].concat();
    body.extend(chunk(b"VP8X", &head));
    body.extend(chunk(b"ANIM", &[0; 6]));
    for c in colours {
        let mut one = Vec::new();
        WebPEncoder::new_lossless(&mut one)
            .encode(&plain(w, h, *c), w, h, ExtendedColorType::Rgba8)
            .unwrap();
        let frame = [
            vec![0; 6],
            three(w - 1),
            three(h - 1),
            three(ms),
            vec![0],
            one[12..].to_vec(),
        ]
        .concat();
        body.extend(chunk(b"ANMF", &frame));
    }
    Arc::new(Image::from_bytes(ImageFormat::Webp, chunk(b"RIFF", &body)))
}

/// The colour in the middle of an image gpui draws, as RGBA; one a shade off a full channel counts
/// as full (a WebP frame is blended on its way).
pub(crate) fn colour(image: &RenderImage) -> [u8; 4] {
    let (w, h) = dimensions(image);
    let at = ((h / 2 * w + w / 2) * 4) as usize;
    let px = &image.as_bytes(0).unwrap()[at..at + 4];
    [px[2], px[1], px[0], px[3]].map(|c| if c > 252 { 255 } else { c })
}

fn shrunk(image: &Image, sf: f32, fit: Fit, cx: &mut TestAppContext) -> Small {
    let svg = cx.update(|cx| cx.svg_renderer());
    let copies = copies(image, &svg, sf, vec![fit]).unwrap();
    copies.in_box(fit).unwrap()
}

#[gpui::test]
fn a_small_copy_has_the_pixels_of_its_box_on_this_screen(cx: &mut TestAppContext) {
    let picture = png(800, 450, RED);
    for sf in [1., 1.25, 1.5, 2.] {
        let small = shrunk(&picture, sf, Fit::Whole(357.6, 237.6), cx);
        let (w, h) = dimensions(&small.image);
        assert_eq!(
            w,
            (357.6 * sf).round() as u32,
            "as wide as the box, at {sf}"
        );
        assert!(
            (w as f32 * 450. / 800. - h as f32).abs() <= 1.,
            "its proportions stay: {w}x{h} at {sf}"
        );
        assert_eq!(
            small.drawn,
            (w as f32 / sf, h as f32 / sf),
            "drawn at one of its pixels per device pixel"
        );
        assert_eq!(colour(&small.image), RED);
    }
}

#[gpui::test]
fn a_picture_smaller_than_its_box_is_not_blown_up_in_memory(cx: &mut TestAppContext) {
    let small = shrunk(&png(16, 16, BLUE), 2., Fit::Whole(88., 88.), cx);
    assert_eq!(dimensions(&small.image), (16, 16));
    assert_eq!(small.drawn, (88., 88.), "but it is drawn as large as ever");
}

#[gpui::test]
fn a_tile_that_is_filled_shows_the_middle(cx: &mut TestAppContext) {
    let mut wide = plain(300, 100, RED);
    for (x, _, px) in wide.enumerate_pixels_mut() {
        if (100..200).contains(&x) {
            *px = Rgba(BLUE);
        }
    }
    let small = shrunk(&png_of(&wide), 1., Fit::Cover(20., 20.), cx);
    assert_eq!(dimensions(&small.image), (20, 20));
    let bytes = small.image.as_bytes(0).unwrap();
    assert!(
        bytes.as_chunks::<4>().0.iter().all(|px| px[0] > 200),
        "no red from the sides"
    );
}

#[test]
fn a_cut_out_picture_gets_no_dark_rim() {
    // White on nothing; the nothing is black, as most programs write it.
    let mut cut = plain(400, 400, [0; 4]);
    for (x, y, px) in cut.enumerate_pixels_mut() {
        if (x + y) % 7 < 4 {
            *px = Rgba([255; 4]);
        }
    }
    for to in [(50, 50), (300, 300)] {
        let small = shrink(&cut, to);
        assert_eq!(small.dimensions(), to);
        let seen = small.pixels().filter(|px| px[3] > 24);
        assert!(seen.clone().count() > 0);
        assert!(seen.clone().all(|px| px[0] > 235), "a grey pixel at {to:?}");
    }
}

#[gpui::test]
fn a_photo_stands_the_way_its_tag_says_small_and_whole(cx: &mut TestAppContext) {
    let photo = turned_photo(300, 200);
    let small = shrunk(&photo, 1., Fit::Whole(100., 100.), cx);
    assert_eq!(dimensions(&small.image), (67, 100));
    let svg = cx.update(|cx| cx.svg_renderer());
    let full = full(&photo, &svg).unwrap();
    assert_eq!(full.source, (200, 300));
    assert_eq!(dimensions(&full.image), (200, 300));
}

#[gpui::test]
fn bytes_that_are_no_picture_say_so(cx: &mut TestAppContext) {
    let svg = cx.update(|cx| cx.svg_renderer());
    let broken = Image::from_bytes(ImageFormat::Png, b"nothing".to_vec());
    assert!(copies(&broken, &svg, 1., vec![Fit::Whole(9., 9.)]).is_err());
    assert!(full(&Arc::new(broken), &svg).is_err());
}

#[test]
fn a_giant_is_scaled_down_and_keeps_its_proportions() {
    assert_eq!(kept(3840, 2160), (3840, 2160));
    assert_eq!(
        kept(8064, 6048),
        (8064, 6048),
        "a 48 megapixel photo is whole"
    );
    assert_eq!(kept(16384, 1000), (8192, 500));
    let (w, h) = kept(12000, 12000);
    assert!(w == h && u64::from(w) * u64::from(h) <= MAX_PIXELS && w > 7000);
}

#[test]
fn a_picture_too_large_to_read_says_so_at_once() {
    // A PNG that claims 30000 by 30000 pixels in its header; nothing of it is read.
    let mut bytes = png(1, 1, RED).bytes().to_vec();
    bytes[16..20].copy_from_slice(&30_000u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&30_000u32.to_be_bytes());
    let crc = crc32(&bytes[12..29]).to_be_bytes();
    bytes[29..33].copy_from_slice(&crc);
    let why = still(&bytes, None).err().unwrap();
    assert_eq!(why, "too large to show (30000×30000)");
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
        })
    })
}

#[gpui::test]
fn the_small_copy_knows_that_its_picture_moves(cx: &mut TestAppContext) {
    let svg = cx.update(|cx| cx.svg_renderer());
    let moves = |file: Arc<Image>| copies(&file, &svg, 1., Vec::new()).unwrap().moves;
    assert!(moves(gif(&[RED, GREEN], 50)));
    assert!(moves(webp(&[RED, GREEN], 50)));
    assert!(!moves(gif(&[RED], 50)));
    assert!(!moves(png(9, 9, RED)));
}

/// The next frame, however long its thread takes.
fn next(moving: &mut Moving) -> [u8; 4] {
    loop {
        match moving.advance(Instant::now()) {
            Ok(image) => return colour(&image),
            Err(TryRecvError::Empty) => std::thread::yield_now(),
            Err(TryRecvError::Disconnected) => panic!("it stopped"),
        }
    }
}

#[test]
fn a_moving_picture_gives_its_frames_over_and_over() {
    for picture in [gif(&[RED, GREEN, BLUE], 50), webp(&[RED, GREEN, BLUE], 50)] {
        let (first, mut moving) = Moving::start(&picture).expect("it moves");
        assert_eq!(colour(&first), RED, "{:?}", picture.format);
        assert_eq!(moving.stays, Duration::from_millis(50));
        let seen: Vec<_> = (0..5).map(|_| next(&mut moving)).collect();
        assert_eq!(seen, [GREEN, BLUE, RED, GREEN, BLUE]);
    }
}

#[test]
fn a_still_of_a_kind_that_can_move_stands_still() {
    assert!(Moving::start(&gif(&[RED], 50)).is_none());
    let still = encoded(&plain(4, 4, RED), image::ImageFormat::WebP);
    let still = Arc::new(Image::from_bytes(ImageFormat::Webp, still));
    assert!(Moving::start(&still).is_none());
    assert!(Moving::start(&png(4, 4, RED)).is_none());
}

/// A frame of 9.06 megapixels, just over the limit: three of them would take 109 MB.
#[gpui::test]
fn a_moving_picture_too_large_to_play_stands_still_and_says_so(cx: &mut TestAppContext) {
    let word = |file: &Arc<Image>, cx: &mut TestAppContext| {
        assert!(Moving::start(file).is_none());
        let picture = cx.update(|cx| Picture::open(file.clone(), None, cx));
        cx.run_until_parked();
        picture.read_with(cx, |p, _| {
            assert_eq!(colour(p.full().expect("its first frame shows")), RED);
            p.word()
        })
    };
    let large = (3020, 3000);
    let said = word(&gif_of(large, &[RED, GREEN], 50), cx);
    assert_eq!(said.as_deref(), Some("too large to play"));
    assert_eq!(word(&gif_of(large, &[RED], 50), cx), None, "a still GIF");
}

#[test]
fn a_frame_that_names_no_time_stays_a_tenth_of_a_second() {
    let (_, moving) = Moving::start(&gif(&[RED, GREEN], 0)).unwrap();
    assert_eq!(moving.stays, UNSAID);
}

/// Draws one picture, as the lightbox does.
struct Shows(Option<Entity<Picture>>);

impl Render for Shows {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.0.as_ref().and_then(|p| {
            p.update(cx, |p, cx| p.keep_moving(window, cx));
            let p = p.read(cx);
            p.now().cloned().zip(p.source())
        });
        div()
            .relative()
            .size_full()
            .children(now.map(|(image, source)| fitted(image, source)))
    }
}

fn window(cx: &mut TestAppContext) -> (Entity<Shows>, &mut VisualTestContext) {
    let (shows, cx) = cx.add_window_view(|_, _| Shows(None));
    cx.simulate_resize(size(px(600.), px(400.)));
    cx.update(|window, _| window.activate_window());
    (shows, cx)
}

/// Opens `file` in place of what was shown.
fn show(shows: &Entity<Shows>, file: Option<Arc<Image>>, cx: &mut VisualTestContext) {
    shows.update(cx, |s, cx| {
        s.0 = file.map(|file| {
            let picture = Picture::open(file, None, cx);
            cx.observe(&picture, |_, _, cx| cx.notify()).detach();
            picture
        });
        cx.notify();
    });
    cx.run_until_parked();
}

fn drawn(shows: &Entity<Shows>, cx: &mut VisualTestContext) -> Arc<RenderImage> {
    shows.read_with(cx, |s, cx| {
        s.0.as_ref().unwrap().read(cx).now().unwrap().clone()
    })
}

/// Something to ask for the texture of `image` with, without holding the image: a test that held it
/// would keep it from being freed.
pub(crate) fn trace(image: &RenderImage) -> RenderImage {
    let mut trace = RenderImage::new(vec![Frame::new(RgbaImage::new(1, 1))]);
    trace.id = image.id;
    trace
}

/// How many of the images traced have a texture in the window.
pub(crate) fn textures(traces: &[RenderImage], cx: &mut VisualTestContext) -> usize {
    cx.update(|window, _| {
        let there = traces.iter().filter(|i| window.has_image_atlas_entry(i));
        there.count()
    })
}

/// Lets `ms` pass.
pub(crate) fn pass(ms: u64, cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

#[gpui::test]
fn ten_pictures_one_after_another_leave_no_texture(cx: &mut TestAppContext) {
    let (shows, cx) = window(cx);
    let mut seen = Vec::new();
    for i in 0..10u8 {
        show(&shows, Some(png(64 + u32::from(i), 48, [i, 0, 0, 255])), cx);
        seen.push(trace(&drawn(&shows, cx)));
        assert_eq!(textures(&seen[seen.len() - 1..], cx), 1, "{i} is drawn");
        pass(200, cx);
        assert_eq!(textures(&seen, cx), 1, "only picture {i} is there");
    }
    show(&shows, None, cx);
    pass(200, cx);
    assert_eq!(textures(&seen, cx), 0);
}

#[gpui::test]
fn an_image_given_up_keeps_its_texture_while_somebody_holds_it(cx: &mut TestAppContext) {
    let (shows, cx) = window(cx);
    show(&shows, Some(png(64, 48, RED)), cx);
    // `held` stands for a card that still shows it.
    let held = drawn(&shows, cx);
    let trace = [trace(&held)];
    show(&shows, None, cx);
    pass(500, cx);
    assert_eq!(textures(&trace, cx), 1, "still held");
    drop(held);
    pass(2000, cx);
    assert_eq!(textures(&trace, cx), 0);
    cx.update(|_, cx| {
        assert!(cx.default_global::<Retired>().sweep.is_none(), "it rests");
    });
}

#[gpui::test]
fn an_image_given_up_twice_is_freed_all_the_same(cx: &mut TestAppContext) {
    let (shows, cx) = window(cx);
    show(&shows, Some(png(64, 48, RED)), cx);
    let image = drawn(&shows, cx);
    let trace = [trace(&image)];
    cx.update(|_, cx| {
        retire([image.clone(), image.clone()], cx);
        retire([image], cx);
    });
    show(&shows, None, cx);
    pass(2000, cx);
    assert_eq!(textures(&trace, cx), 0);
    cx.update(|_, cx| assert!(cx.default_global::<Retired>().sweep.is_none()));
}

#[gpui::test]
fn only_a_new_image_makes_the_looks_quick_again(cx: &mut TestAppContext) {
    let (shows, cx) = window(cx);
    let held = png(64, 48, RED);
    show(&shows, Some(held), cx);
    let image = drawn(&shows, cx);
    let wait = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.global::<Retired>().wait);
    cx.update(|_, cx| retire([image.clone()], cx));
    pass(2000, cx);
    assert_eq!(wait(cx), SWEEP_MAX, "still on screen");
    cx.update(|_, cx| {
        retire([], cx);
        retire([image], cx);
    });
    assert_eq!(wait(cx), SWEEP_MAX);
    let other = from_bgra((1, 1), vec![0; 4]);
    cx.update(|_, cx| retire(other, cx));
    assert_eq!(wait(cx), SWEEP);
}

#[gpui::test]
fn a_picture_that_cannot_be_read_lets_the_chats_copy_go(cx: &mut TestAppContext) {
    let (_, cx) = window(cx);
    let svg = cx.update(|_, cx| cx.svg_renderer());
    let made = copies(&png(90, 60, RED), &svg, 1., vec![Fit::Whole(9., 9.)]).unwrap();
    let broken = Arc::new(Image::from_bytes(ImageFormat::Png, b"nothing".to_vec()));
    let picture = cx.update(|_, cx| Picture::open(broken, Some(&made), cx));
    cx.run_until_parked();
    picture.read_with(cx, |p, _| {
        assert!(p.failed().is_some());
        assert!(p.now().is_none());
    });
}

#[gpui::test]
fn the_small_copy_stands_in_until_the_picture_is_read(cx: &mut TestAppContext) {
    let (_, cx) = window(cx);
    let file = png(300, 200, RED);
    let svg = cx.update(|_, cx| cx.svg_renderer());
    let made = copies(&file, &svg, 1., vec![Fit::Whole(30., 30.)]).unwrap();
    let small = made.largest().unwrap().image.clone();
    let picture = cx.update(|_, cx| {
        let picture = Picture::open(file, Some(&made), cx);
        let p = picture.read(cx);
        assert!(Arc::ptr_eq(p.now().unwrap(), &small), "at once");
        assert_eq!(p.source(), Some((300, 200)), "in the place of the whole");
        assert!(p.full().is_none());
        picture
    });
    cx.run_until_parked();
    picture.read_with(cx, |p, _| {
        assert_eq!(dimensions(p.now().unwrap()), (300, 200));
        assert!(p.stand_in.is_none(), "the small one is let go");
    });
}

#[gpui::test]
fn a_moving_picture_moves_in_a_window_and_keeps_few_textures(cx: &mut TestAppContext) {
    let (shows, cx) = window(cx);
    show(&shows, Some(gif(&[RED, GREEN, BLUE], 40)), cx);
    assert_eq!(colour(&drawn(&shows, cx)), RED);
    let mut frames = vec![trace(&drawn(&shows, cx))];
    let mut colours = vec![RED];
    for _ in 0..400 {
        std::thread::sleep(Duration::from_millis(1));
        pass(10, cx);
        let now = drawn(&shows, cx);
        if frames.last().unwrap().id != now.id {
            colours.push(colour(&now));
            frames.push(trace(&now));
        }
    }
    assert!(colours.len() > 6, "it moved {} times", colours.len());
    for (i, c) in colours.iter().enumerate() {
        assert_eq!(*c, [RED, GREEN, BLUE][i % 3], "frame {i}");
    }
    let held = textures(&frames, cx);
    assert!(held <= 8, "{held} of {} frames are held", frames.len());
    show(&shows, None, cx);
    pass(2000, cx);
    assert_eq!(textures(&frames, cx), 0);
}

#[gpui::test]
fn what_a_chip_was_drawn_with_goes_with_it(cx: &mut TestAppContext) {
    let (_, cx) = window(cx);
    let fit = Fit::Cover(20., 20.);
    let made = cx.update(|_, cx| Shrunk::of(png(90, 60, RED), 1., vec![fit], cx));
    cx.run_until_parked();
    let small = made.read_with(cx, |m, _| m.in_box(fit).unwrap());
    let image = Arc::downgrade(&small.image);
    drop((made, small));
    cx.update(|_, _| {});
    pass(200, cx);
    assert_eq!(image.strong_count(), 0);
}
