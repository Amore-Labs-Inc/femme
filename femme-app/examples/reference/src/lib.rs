//! The reference app: the smallest thing that uses every part of the bed.
//!
//! A lit ground, one box per app of the feed (named, and coloured and labelled by its state),
//! a fountain of sparks in the middle, a camera that orbits and zooms with the wheel. A click
//! on a box asks FEMME to open that app. It exists to prove the bed and to be copied from;
//! it is not the game.
//!
//! Run it with the standalone runner, from `femme-app/`:
//!
//! ```text
//! cargo build -p femme-app-reference
//! cargo run -p femme-app-run -- target/debug/libfemme_app_reference.so
//! ```

use bevy::prelude::*;
use std::f32::consts::FRAC_PI_2;

mod boxes;
mod camera;
mod sparks;

/// Everything below is ordinary Bevy. The bed has already added `DefaultPlugins`, put Bevy's
/// window on FEMME's surface and filled `Res<Feed>` by the time this runs.
fn build(app: &mut App) {
    app.insert_resource(ClearColor(Color::srgb(0.04, 0.05, 0.08)))
        .insert_resource(GlobalAmbientLight {
            brightness: 220.0,
            ..default()
        })
        // Bevy's picking for 3D meshes: what turns a click into "this box was clicked".
        .add_plugins(MeshPickingPlugin)
        .add_plugins((boxes::plugin, camera::plugin, sparks::plugin))
        .add_systems(Startup, ground_and_sun)
        .add_systems(Update, fuse);
}

femme_app::export!(build);

/// `FEMME_APP_REFERENCE_PANIC_AT=<seconds>`: panic that long after the start. For checking
/// what the bed promises: a crash in an app's own code closes its screen and nothing else.
fn fuse(time: Res<Time>, mut at: Local<Option<Option<f32>>>) {
    let at = at.get_or_insert_with(|| {
        let seconds = std::env::var("FEMME_APP_REFERENCE_PANIC_AT").ok()?;
        seconds.parse().ok()
    });
    if at.is_some_and(|at| time.elapsed_secs() >= at) {
        panic!("the reference app was asked to crash, and did");
    }
}

const GROUND_RADIUS: f32 = 9.0;

fn ground_and_sun(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Mesh3d(meshes.add(Circle::new(GROUND_RADIUS))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.17, 0.2, 0.26),
            perceptual_roughness: 0.92,
            ..default()
        })),
        // A circle lies in the XY plane; the ground lies flat.
        Transform::from_rotation(Quat::from_rotation_x(-FRAC_PI_2)),
        // A click on the ground is a click on nothing.
        Pickable::IGNORE,
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 8_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(5.0, 10.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}
