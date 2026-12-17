//! A camera that circles the scene. The wheel (or a pinch) moves it in and out, the arrow
//! keys turn it by hand, Space stops and starts the turning.
//!
//! All of it reads Bevy's ordinary input: the bed has already turned FEMME's events into it.

use bevy::input::gestures::PinchGesture;
use bevy::input::keyboard::KeyboardInput;
use bevy::input::mouse::{AccumulatedMouseScroll, MouseScrollUnit};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;

const NEAREST: f32 = 5.0;
const FARTHEST: f32 = 22.0;
/// Radians a second: a full turn in about 50 seconds, slow enough to read the labels.
const TURN: f32 = 0.125;
/// A touchpad scrolls in pixels; this many count as one notch of a wheel.
const PIXELS_PER_NOTCH: f32 = 40.0;

#[derive(Resource)]
struct Orbit {
    angle: f32,
    distance: f32,
    turning: bool,
}

pub fn plugin(app: &mut App) {
    app.insert_resource(Orbit {
        angle: 0.6,
        distance: 12.0,
        turning: true,
    })
    .add_systems(Startup, spawn)
    .add_systems(Update, (zoom, keys, circle).chain());
}

fn spawn(mut commands: Commands) {
    // Bloom makes the sparks glow; it also shows that post-processing works on FEMME's surface.
    commands.spawn((Camera3d::default(), Bloom::NATURAL, Transform::default()));
}

fn zoom(
    wheel: Res<AccumulatedMouseScroll>,
    mut pinches: MessageReader<PinchGesture>,
    mut orbit: ResMut<Orbit>,
) {
    let mut notches = match wheel.unit {
        MouseScrollUnit::Line => wheel.delta.y,
        MouseScrollUnit::Pixel => wheel.delta.y / PIXELS_PER_NOTCH,
    };
    // A pinch reports the change in scale; ten percent is about one notch.
    notches += pinches.read().map(|pinch| pinch.0 * 10.0).sum::<f32>();
    if notches == 0.0 {
        return;
    }
    // Each notch moves a tenth of the way: even steps near and far.
    orbit.distance = (orbit.distance * 0.9_f32.powf(notches)).clamp(NEAREST, FARTHEST);
    info!(
        "zoom by {notches:+.2}: camera now {:.1} away",
        orbit.distance
    );
}

fn keys(
    held: Res<ButtonInput<KeyCode>>,
    mut pressed: MessageReader<KeyboardInput>,
    time: Res<Time>,
    mut orbit: ResMut<Orbit>,
) {
    for key in pressed
        .read()
        .filter(|key| key.state.is_pressed() && !key.repeat)
    {
        info!("key down: {:?}, typed {:?}", key.key_code, key.text);
    }
    if held.just_pressed(KeyCode::Space) {
        orbit.turning = !orbit.turning;
    }
    let by_hand =
        i8::from(held.pressed(KeyCode::ArrowRight)) - i8::from(held.pressed(KeyCode::ArrowLeft));
    orbit.angle += f32::from(by_hand) * time.delta_secs();
}

fn circle(
    time: Res<Time>,
    mut orbit: ResMut<Orbit>,
    mut camera: Single<&mut Transform, With<Camera3d>>,
) {
    if orbit.turning {
        orbit.angle += TURN * time.delta_secs();
    }
    let eye = Vec3::new(
        orbit.distance * orbit.angle.cos(),
        orbit.distance * 0.5,
        orbit.distance * orbit.angle.sin(),
    );
    **camera = Transform::from_translation(eye).looking_at(Vec3::new(0.0, 0.6, 0.0), Vec3::Y);
}
