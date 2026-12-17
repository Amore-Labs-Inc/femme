//! One particle effect: a fountain of sparks in the middle of the ring.
//!
//! Done on the CPU with ordinary entities that share one mesh and one material, so Bevy
//! draws them in one batch. A game with thousands of particles would use a GPU particle
//! crate; this only has to show that something moving and glowing draws at full rate.

use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use std::f32::consts::TAU;

const SPARKS: u32 = 220;
const GRAVITY: f32 = 5.5;
const SOURCE: Vec3 = Vec3::new(0.0, 0.15, 0.0);

#[derive(Component)]
struct Spark {
    velocity: Vec3,
    age: f32,
    life: f32,
    /// Which spark this is and how many times it has been reborn: the seed of its path.
    seed: u32,
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn).add_systems(Update, fly);
}

/// A number in 0..1 that depends only on `seed`: enough randomness for sparks, with no
/// dependency and the same picture on every run.
fn chance(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

impl Spark {
    /// A spark leaving the source: mostly upwards, a little outwards.
    fn launched(seed: u32) -> Self {
        let around = TAU * chance(seed);
        let outwards = 0.5 + 1.1 * chance(seed ^ 0xA5A5);
        Self {
            velocity: Vec3::new(
                outwards * around.cos(),
                4.2 + 2.2 * chance(seed ^ 0x5A5A),
                outwards * around.sin(),
            ),
            age: 0.0,
            life: 1.3 + 0.9 * chance(seed ^ 0x1234),
            seed,
        }
    }
}

fn spawn(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(Cuboid::from_length(0.07));
    let glow = materials.add(StandardMaterial {
        base_color: Color::srgb(1.0, 0.75, 0.3),
        // Far brighter than white: what bloom picks up.
        emissive: LinearRgba::rgb(18.0, 8.0, 1.5),
        ..default()
    });
    for index in 0..SPARKS {
        let mut spark = Spark::launched(index);
        // Start them at different points of their lives, or they would all leave at once.
        spark.age = spark.life * chance(index ^ 0xBEEF);
        commands.spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(glow.clone()),
            Transform::from_translation(SOURCE + spark.velocity * spark.age),
            spark,
            NotShadowCaster,
            // Sparks fly between the camera and the boxes: a click goes through them.
            Pickable::IGNORE,
        ));
    }
}

fn fly(time: Res<Time>, mut sparks: Query<(&mut Transform, &mut Spark)>) {
    let dt = time.delta_secs();
    for (mut at, mut spark) in &mut sparks {
        spark.age += dt;
        if spark.age >= spark.life {
            *spark = Spark::launched(spark.seed.wrapping_add(SPARKS));
            at.translation = SOURCE;
        }
        spark.velocity.y -= GRAVITY * dt;
        at.translation += spark.velocity * dt;
        // They shrink to nothing as they burn out, and tumble a little.
        at.scale = Vec3::splat((1.0 - spark.age / spark.life).max(0.0));
        at.rotate_y(3.0 * dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chance_stays_in_range_and_spreads() {
        let values: Vec<f32> = (0..2000).map(chance).collect();
        assert!(values.iter().all(|v| (0.0..1.0).contains(v)));
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        assert!((0.45..0.55).contains(&mean), "mean {mean}");
    }

    #[test]
    fn a_spark_goes_up_and_lives_a_while() {
        for seed in 0..500 {
            let spark = Spark::launched(seed);
            assert!(spark.velocity.y > 4.0 && spark.life > 1.0 && spark.age == 0.0);
        }
    }
}
