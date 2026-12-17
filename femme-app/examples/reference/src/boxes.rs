//! The feed, drawn: one box per app, with its name and state on a label above it.
//!
//! A state is always shown twice, as a colour and as a word. Colour alone would not reach a
//! colour-blind reader, and two of these colours are close on a dim screen.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use femme_app::prelude::*;
use std::f32::consts::TAU;

/// More apps than this would crowd the ring; the reference shows the first ones.
const MOST_BOXES: usize = 16;
const RING: f32 = 4.5;

/// A box that stands for the app with this id.
#[derive(Component)]
struct AppBox {
    id: String,
}

/// The label that follows a box on screen.
#[derive(Component)]
struct BoxLabel {
    of: Entity,
}

/// The line at the top: how many apps, and how fresh the feed is.
#[derive(Component)]
struct Header;

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, header)
        .add_systems(Update, (rebuild, place_labels).chain());
}

fn header(mut commands: Commands) {
    commands.spawn((
        Text::new("waiting for the feed"),
        TextFont::from_font_size(15.0),
        Node {
            position_type: PositionType::Absolute,
            top: px(10),
            left: px(12),
            ..default()
        },
        Header,
        Pickable::IGNORE,
    ));
}

fn colour(status: Status) -> Color {
    match status {
        Status::Up => Color::srgb(0.25, 0.72, 0.38),
        Status::Down => Color::srgb(0.86, 0.22, 0.2),
        Status::Error => Color::srgb(0.95, 0.5, 0.1),
        Status::Deploying => Color::srgb(0.2, 0.52, 0.95),
        Status::Scheduled => Color::srgb(0.6, 0.45, 0.9),
        Status::Stopped => Color::srgb(0.42, 0.45, 0.5),
        Status::Unreachable => Color::srgb(0.78, 0.7, 0.25),
        // FEMME's own pink: not a colour that says up or down.
        Status::FemmeApp => Color::srgb(0.93, 0.45, 0.72),
        Status::Unknown => Color::srgb(0.85, 0.85, 0.85),
    }
}

/// Draws the feed again whenever it changed (and once at the start: the first feed counts
/// as a change). The scene is small, so it is rebuilt whole rather than patched.
// A Bevy system: each argument is one thing it reads or writes, and a query's type says which.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn rebuild(
    mut changed: MessageReader<FeedChanged>,
    feed: Res<Feed>,
    mut commands: Commands,
    old: Query<Entity, Or<(With<AppBox>, With<BoxLabel>)>>,
    mut header: Single<&mut Text, With<Header>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cube: Local<Option<Handle<Mesh>>>,
    mut paints: Local<HashMap<Status, Handle<StandardMaterial>>>,
) {
    let Some(change) = changed.read().last() else {
        return;
    };
    info!(
        "feed rev {}: {} apps, {} new events",
        change.rev,
        feed.apps.len(),
        change.events.len()
    );
    // Plain ASCII: the font Bevy ships with has little else.
    header.0 = format!(
        "{} apps | feed rev {} | as of {}",
        feed.apps.len(),
        feed.rev,
        feed.now
    );

    for entity in &old {
        commands.entity(entity).despawn();
    }
    let cube = cube.get_or_insert_with(|| meshes.add(Cuboid::new(1.0, 1.0, 1.0)));
    let shown = feed.apps.len().min(MOST_BOXES);
    for (place, app) in feed.apps.iter().take(shown).enumerate() {
        let status = app.status();
        let paint = paints.entry(status).or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: colour(status),
                perceptual_roughness: 0.55,
                ..default()
            })
        });
        let around = TAU * place as f32 / shown as f32;
        let at = Vec3::new(RING * around.cos(), 0.5, RING * around.sin());
        let the_box = commands
            .spawn((
                Mesh3d(cube.clone()),
                MeshMaterial3d(paint.clone()),
                // Each box faces outwards from the middle of the ring.
                Transform::from_translation(at).with_rotation(Quat::from_rotation_y(-around)),
                AppBox { id: app.id.clone() },
            ))
            .observe(open_on_click)
            .id();
        commands.spawn((
            Text::new(format!("{}\n{}", app.name(), status.label())),
            TextFont::from_font_size(13.0),
            TextLayout::justify(Justify::Center),
            Node {
                position_type: PositionType::Absolute,
                ..default()
            },
            BoxLabel { of: the_box },
            // The label sits over its box: a click on the words is a click on the box.
            Pickable::IGNORE,
        ));
    }
}

/// The one thing a version 1 app may ask of FEMME: "show this app's card".
fn open_on_click(click: On<PointerClick>, boxes: Query<&AppBox>, intents: Res<Intents>) {
    if click.button != PointerButton::Primary {
        return;
    }
    if let Ok(app) = boxes.get(click.entity) {
        info!("clicked {}: asking FEMME to open it", app.id);
        intents.open_app(&app.id);
    }
}

/// Keeps each label centred above its box as the camera moves.
fn place_labels(
    camera: Single<(&Camera, &GlobalTransform)>,
    boxes: Query<&GlobalTransform, With<AppBox>>,
    mut labels: Query<(&mut Node, &mut Visibility, &ComputedNode, &BoxLabel)>,
) {
    let (camera, camera_at) = *camera;
    for (mut node, mut visibility, drawn, label) in &mut labels {
        let above = boxes.get(label.of).ok().and_then(|at| {
            camera
                .world_to_viewport(camera_at, at.translation() + Vec3::Y * 0.75)
                .ok()
        });
        let Some(above) = above else {
            // Behind the camera: nowhere on screen to put it.
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        };
        // The label's own size is in physical pixels; positions are in logical ones.
        let size = drawn.size() * drawn.inverse_scale_factor();
        node.left = px(above.x - size.x / 2.0);
        node.top = px(above.y - size.y);
        visibility.set_if_neq(Visibility::Inherited);
    }
}
