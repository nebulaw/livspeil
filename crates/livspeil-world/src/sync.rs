// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeping engine entities in step with a [`Scene`].
//!
//! Each item has its entity, matched by its place in the list and its kind:
//! an unchanged item is not touched, a changed one is updated where it is,
//! so a moving sun changes one transform. Equal items share their meshes and
//! materials. This needs only the engine's world and asset stores, no GPU.

use std::collections::HashMap;
use std::hash::Hash;

use bevy::asset::{Asset, Assets, Handle};
use bevy::color::{Alpha, Color, LinearRgba};
use bevy::ecs::entity::Entity;
use bevy::ecs::world::World;
use bevy::light::{DirectionalLight, GlobalAmbientLight, NotShadowCaster, PointLight};
use bevy::math::{Quat, Vec2, Vec3};
use bevy::mesh::{Mesh, Mesh3d};
use bevy::pbr::{MeshMaterial3d, StandardMaterial};
use bevy::prelude::AlphaMode;
use bevy::shape::{Cuboid, Cylinder, Plane3d, Sphere};
use bevy::transform::components::Transform;
use livspeil_node_api::Scene;
use livspeil_node_api::scene::{Environment, Material, SceneItem, SceneObject, Shape};

/// How many suns and lamps cast shadows, the first of each: shadow maps are
/// the dear part of a light.
const SUN_SHADOWS: usize = 1;
const LAMP_SHADOWS: usize = 4;

/// The surroundings of a room that does not say.
pub(crate) const NO_ENVIRONMENT: Environment = Environment {
    background: [0.18, 0.0, 0.0, 1.0],
    ambient: [0.9, 0.0, 0.0, 1.0],
    ambient_strength: 80.0,
};

#[allow(clippy::cast_possible_truncation)]
fn single(x: f64) -> f32 {
    x as f32
}

pub(crate) fn vec3([x, y, z]: [f64; 3]) -> Vec3 {
    Vec3::new(single(x), single(y), single(z))
}

pub(crate) fn color([l, c, h, a]: [f64; 4]) -> Color {
    Color::oklcha(single(l), single(c), single(h), single(a))
}

/// Scaled, then rotated about the fixed x, y and z axes, then moved.
fn transform(o: &SceneObject) -> Transform {
    let [x, y, z] = o.transform.rotation.map(|d| single(d.to_radians()));
    Transform {
        translation: vec3(o.transform.position),
        rotation: Quat::from_rotation_z(z) * Quat::from_rotation_y(y) * Quat::from_rotation_x(x),
        scale: vec3(o.transform.scale),
    }
}

fn mesh(shape: Shape) -> Mesh {
    match shape {
        Shape::Box { size } => Cuboid::from_size(vec3(size)).into(),
        Shape::Sphere { radius } => Sphere::new(single(radius)).into(),
        Shape::Plane { size: [x, z] } => {
            Plane3d::new(Vec3::Y, Vec2::new(single(x), single(z)) / 2.0).into()
        }
        Shape::Cylinder { radius, height } => Cylinder::new(single(radius), single(height)).into(),
        // A shape added to the kernel and not yet here.
        _ => Cuboid::from_length(0.0).into(),
    }
}

fn material(m: Material) -> StandardMaterial {
    let glow = LinearRgba::from(color(m.emissive)) * single(m.emissive_strength);
    let base = color(m.color);
    StandardMaterial {
        base_color: base,
        perceptual_roughness: single(m.roughness),
        metallic: single(m.metallic),
        emissive: glow.with_alpha(1.0),
        alpha_mode: if m.color[3] < 1.0 {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        },
        ..StandardMaterial::default()
    }
}

/// What glows is a light of its own: it casts no shadow, so that a bulb
/// does not shut in the lamp inside it.
fn glow_casts_no_shadow(world: &mut World, entity: Entity, m: Material) {
    let mut entity = world.entity_mut(entity);
    if m.emissive_strength > 0.0 {
        entity.insert(NotShadowCaster);
    } else {
        entity.remove::<NotShadowCaster>();
    }
}

/// A shape or material by the bits of its numbers.
type Key = [u64; 13];

fn shape_key(shape: Shape) -> Key {
    let (kind, sizes): (u64, [f64; 3]) = match shape {
        Shape::Box { size } => (1, size),
        Shape::Sphere { radius } => (2, [radius, 0.0, 0.0]),
        Shape::Plane { size: [x, z] } => (3, [x, z, 0.0]),
        Shape::Cylinder { radius, height } => (4, [radius, height, 0.0]),
        _ => (0, [0.0; 3]),
    };
    let mut key = [0; 13];
    key[0] = kind;
    for (to, from) in key[1..].iter_mut().zip(sizes) {
        *to = from.to_bits();
    }
    key
}

fn material_key(m: Material) -> Key {
    let numbers = m
        .color
        .into_iter()
        .chain([m.roughness, m.metallic])
        .chain(m.emissive)
        .chain([m.emissive_strength]);
    let mut key = [0; 13];
    for (to, from) in key.iter_mut().zip(numbers) {
        *to = from.to_bits();
    }
    key
}

/// Assets shared by what is equal, held while something uses them.
#[derive(Debug)]
struct Shared<K, A: Asset> {
    held: HashMap<K, (Handle<A>, usize)>,
}

impl<K: Copy + Eq + Hash, A: Asset> Shared<K, A> {
    fn new() -> Self {
        Shared {
            held: HashMap::new(),
        }
    }

    fn take(&mut self, key: K, assets: &mut Assets<A>, make: impl FnOnce() -> A) -> Handle<A> {
        let (handle, users) = self
            .held
            .entry(key)
            .or_insert_with(|| (assets.add(make()), 0));
        *users += 1;
        handle.clone()
    }

    fn give_back(&mut self, key: K) {
        if let Some((_, users)) = self.held.get_mut(&key) {
            *users -= 1;
            if *users == 0 {
                // The last strong handle: the engine frees the asset.
                self.held.remove(&key);
            }
        }
    }

    /// One user of `old` now wants `new`. Its asset is rewritten when no
    /// one else uses it, so an animated color does not make one a frame.
    fn change(
        &mut self,
        old: K,
        new: K,
        assets: &mut Assets<A>,
        make: impl FnOnce() -> A,
    ) -> Handle<A> {
        if old == new
            && let Some((handle, _)) = self.held.get(&old)
        {
            return handle.clone();
        }
        if !self.held.contains_key(&new)
            && let Some((handle, 1)) = self.held.get(&old)
        {
            let handle = handle.clone();
            if let Some(mut asset) = assets.get_mut(&handle) {
                *asset = make();
                self.held.remove(&old);
                self.held.insert(new, (handle.clone(), 1));
                return handle;
            }
        }
        self.give_back(old);
        self.take(new, assets, make)
    }
}

/// One item as the engine has it.
#[derive(Debug)]
struct Placed {
    item: SceneItem,
    /// Whether it casts shadows (lights only).
    shadows: bool,
    /// What shows it; the surroundings and viewpoints have none.
    entity: Option<Entity>,
}

/// The entities of the scene last applied.
#[derive(Debug)]
pub(crate) struct Synced {
    placed: Vec<Placed>,
    meshes: Shared<Key, Mesh>,
    materials: Shared<Key, StandardMaterial>,
    environment: Environment,
}

impl Synced {
    pub(crate) fn new() -> Self {
        Synced {
            placed: Vec::new(),
            meshes: Shared::new(),
            materials: Shared::new(),
            environment: NO_ENVIRONMENT,
        }
    }

    /// The background of the scene last applied.
    pub(crate) fn background(&self) -> Color {
        color(self.environment.background)
    }

    /// Make the world show `scene`. The world has [`Assets`] of meshes and
    /// materials.
    pub(crate) fn apply(&mut self, world: &mut World, scene: &Scene) {
        let (mut suns, mut lamps) = (0, 0);
        let mut environment = NO_ENVIRONMENT;
        for (index, item) in scene.items().iter().enumerate() {
            let shadows = match item {
                SceneItem::Sun(_) => {
                    suns += 1;
                    suns <= SUN_SHADOWS
                }
                SceneItem::PointLight(_) => {
                    lamps += 1;
                    lamps <= LAMP_SHADOWS
                }
                SceneItem::Environment(e) => {
                    environment = *e;
                    false
                }
                _ => false,
            };
            match self.placed.get(index) {
                Some(was) if was.item == *item && was.shadows == shadows => {}
                Some(was) if was.item.kind() == item.kind() => {
                    let (before, entity) = (was.item, was.entity);
                    let entity = match entity {
                        Some(entity) => {
                            self.update(world, entity, &before, item, shadows);
                            Some(entity)
                        }
                        None => None,
                    };
                    self.placed[index] = Placed {
                        item: *item,
                        shadows,
                        entity,
                    };
                }
                Some(_) => {
                    self.remove(world, index);
                    self.placed[index] = self.spawn(world, item, shadows);
                }
                None => {
                    let placed = self.spawn(world, item, shadows);
                    self.placed.push(placed);
                }
            }
        }
        while self.placed.len() > scene.len() {
            self.remove(world, self.placed.len() - 1);
            self.placed.pop();
        }
        self.environment = environment;
        world.insert_resource(GlobalAmbientLight {
            color: color(environment.ambient),
            brightness: single(environment.ambient_strength),
            ..GlobalAmbientLight::default()
        });
    }

    fn spawn(&mut self, world: &mut World, item: &SceneItem, shadows: bool) -> Placed {
        let entity = match item {
            SceneItem::Object(o) => {
                let shape = self.meshes.take(
                    shape_key(o.shape),
                    &mut world.resource_mut::<Assets<Mesh>>(),
                    || mesh(o.shape),
                );
                let surface = self.materials.take(
                    material_key(o.material),
                    &mut world.resource_mut::<Assets<StandardMaterial>>(),
                    || material(o.material),
                );
                let entity = world
                    .spawn((Mesh3d(shape), MeshMaterial3d(surface), transform(o)))
                    .id();
                glow_casts_no_shadow(world, entity, o.material);
                Some(entity)
            }
            SceneItem::Sun(_) | SceneItem::PointLight(_) => {
                let entity = world.spawn_empty().id();
                light(world, entity, item, shadows);
                Some(entity)
            }
            _ => None,
        };
        Placed {
            item: *item,
            shadows,
            entity,
        }
    }

    fn update(
        &mut self,
        world: &mut World,
        entity: Entity,
        before: &SceneItem,
        item: &SceneItem,
        shadows: bool,
    ) {
        match (before, item) {
            (SceneItem::Object(was), SceneItem::Object(o)) => {
                if was.shape != o.shape {
                    let shape = self.meshes.change(
                        shape_key(was.shape),
                        shape_key(o.shape),
                        &mut world.resource_mut::<Assets<Mesh>>(),
                        || mesh(o.shape),
                    );
                    world.entity_mut(entity).insert(Mesh3d(shape));
                }
                if was.material != o.material {
                    let surface = self.materials.change(
                        material_key(was.material),
                        material_key(o.material),
                        &mut world.resource_mut::<Assets<StandardMaterial>>(),
                        || material(o.material),
                    );
                    world.entity_mut(entity).insert(MeshMaterial3d(surface));
                    glow_casts_no_shadow(world, entity, o.material);
                }
                if was.transform != o.transform {
                    world.entity_mut(entity).insert(transform(o));
                }
            }
            _ => light(world, entity, item, shadows),
        }
    }

    fn remove(&mut self, world: &mut World, index: usize) {
        let Some(was) = self.placed.get(index) else {
            return;
        };
        if let SceneItem::Object(o) = was.item {
            self.meshes.give_back(shape_key(o.shape));
            self.materials.give_back(material_key(o.material));
        }
        if let Some(entity) = was.entity {
            world.despawn(entity);
        }
    }
}

/// Put the light `item` is on `entity`.
fn light(world: &mut World, entity: Entity, item: &SceneItem, shadows: bool) {
    match item {
        SceneItem::Sun(sun) => {
            // A light shines along its -z.
            let towards = vec3(sun.direction).normalize_or(Vec3::Y);
            world.entity_mut(entity).insert((
                DirectionalLight {
                    color: color(sun.color),
                    illuminance: single(sun.illuminance),
                    shadow_maps_enabled: shadows,
                    ..DirectionalLight::default()
                },
                Transform::from_rotation(Quat::from_rotation_arc(Vec3::NEG_Z, -towards)),
            ));
        }
        SceneItem::PointLight(lamp) => {
            world.entity_mut(entity).insert((
                PointLight {
                    color: color(lamp.color),
                    intensity: single(lamp.power),
                    range: single(lamp.range),
                    shadow_maps_enabled: shadows,
                    ..PointLight::default()
                },
                Transform::from_translation(vec3(lamp.position)),
            ));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::change_detection::DetectChanges;
    use livspeil_node_api::scene::{PointLight as Lamp, Sun, Transform as Placement};

    use super::*;

    fn world() -> World {
        let mut world = World::new();
        world.insert_resource(Assets::<Mesh>::default());
        world.insert_resource(Assets::<StandardMaterial>::default());
        world
    }

    fn solid(x: f64, lightness: f64) -> SceneItem {
        SceneItem::Object(SceneObject {
            shape: Shape::Box { size: [1.0; 3] },
            transform: Placement {
                position: [x, 0.0, 0.0],
                ..Placement::default()
            },
            material: Material {
                color: [lightness, 0.0, 0.0, 1.0],
                roughness: 0.5,
                metallic: 0.0,
                emissive: [0.0; 4],
                emissive_strength: 0.0,
            },
        })
    }

    fn sun(direction: [f64; 3]) -> SceneItem {
        SceneItem::Sun(Sun {
            direction,
            color: [1.0, 0.0, 0.0, 1.0],
            illuminance: 100.0,
        })
    }

    fn lamp(x: f64) -> SceneItem {
        SceneItem::PointLight(Lamp {
            position: [x, 1.0, 0.0],
            color: [0.8, 0.1, 60.0, 1.0],
            power: 800.0,
            range: 10.0,
        })
    }

    fn scene(items: &[SceneItem]) -> Scene {
        Scene::new(items.to_vec()).unwrap()
    }

    fn entities(synced: &Synced) -> Vec<Entity> {
        synced.placed.iter().filter_map(|p| p.entity).collect()
    }

    fn changed<C: bevy::ecs::component::Component>(world: &World, entity: Entity) -> bool {
        world.entity(entity).get_ref::<C>().unwrap().is_changed()
    }

    #[test]
    fn an_unchanged_item_is_not_touched_and_a_changed_one_stays_its_entity() {
        let (mut world, mut synced) = (world(), Synced::new());
        synced.apply(&mut world, &scene(&[solid(0.0, 0.5), sun([0.0, 1.0, 0.0])]));
        let before = entities(&synced);
        assert_eq!(before.len(), 2);
        world.clear_trackers();

        synced.apply(&mut world, &scene(&[solid(0.0, 0.5), sun([1.0, 0.0, 0.0])]));
        assert_eq!(entities(&synced), before);
        assert!(!changed::<Transform>(&world, before[0]));
        assert!(!changed::<Mesh3d>(&world, before[0]));
        assert!(changed::<Transform>(&world, before[1]));

        // The light shines away from where the sun is.
        let turned = world.entity(before[1]).get::<Transform>().unwrap();
        assert!(turned.forward().distance(Vec3::NEG_X) < 1e-5);
    }

    #[test]
    fn equal_items_share_assets_and_the_last_user_frees_them() {
        let (mut world, mut synced) = (world(), Synced::new());
        synced.apply(&mut world, &scene(&[solid(0.0, 0.5), solid(2.0, 0.5)]));
        assert_eq!(synced.meshes.held.len(), 1);
        assert_eq!(synced.materials.held.len(), 1);

        // One changes color: it gets its own material.
        synced.apply(&mut world, &scene(&[solid(0.0, 0.5), solid(2.0, 0.6)]));
        assert_eq!(synced.materials.held.len(), 2);
        // Changing again rewrites that one rather than making another.
        let handle = |synced: &Synced, l: f64| {
            let SceneItem::Object(o) = solid(0.0, l) else {
                unreachable!()
            };
            synced.materials.held[&material_key(o.material)].0.clone()
        };
        let own = handle(&synced, 0.6);
        synced.apply(&mut world, &scene(&[solid(0.0, 0.5), solid(2.0, 0.7)]));
        assert_eq!(handle(&synced, 0.7), own);
        assert_eq!(synced.materials.held.len(), 2);

        synced.apply(&mut world, &scene(&[]));
        assert!(synced.meshes.held.is_empty() && synced.materials.held.is_empty());
        assert!(entities(&synced).is_empty());
    }

    #[test]
    fn what_glows_casts_no_shadow() {
        let (mut world, mut synced) = (world(), Synced::new());
        let glowing = |strength| {
            let SceneItem::Object(mut o) = solid(0.0, 0.5) else {
                unreachable!()
            };
            o.material.emissive_strength = strength;
            SceneItem::Object(o)
        };
        let casts_none = |world: &World, synced: &Synced| {
            let entity = world.entity(entities(synced)[0]);
            entity.contains::<NotShadowCaster>()
        };
        synced.apply(&mut world, &scene(&[glowing(2.0)]));
        assert!(casts_none(&world, &synced));
        synced.apply(&mut world, &scene(&[glowing(0.0)]));
        assert!(!casts_none(&world, &synced));
        synced.apply(&mut world, &scene(&[glowing(1.0)]));
        assert!(casts_none(&world, &synced));
    }

    #[test]
    fn another_kind_in_the_same_place_replaces_the_entity() {
        let (mut world, mut synced) = (world(), Synced::new());
        synced.apply(&mut world, &scene(&[solid(0.0, 0.5)]));
        let before = entities(&synced)[0];
        synced.apply(&mut world, &scene(&[lamp(0.0)]));
        assert!(world.get_entity(before).is_err());
        assert!(synced.meshes.held.is_empty());
        let now = entities(&synced)[0];
        assert!(world.entity(now).get::<PointLight>().is_some());
    }

    #[test]
    fn only_the_first_lights_cast_shadows_also_after_one_goes() {
        let (mut world, mut synced) = (world(), Synced::new());
        let lamps: Vec<_> = (0..=LAMP_SHADOWS).map(|i| lamp(i as f64)).collect();
        synced.apply(&mut world, &scene(&lamps));
        let casts = |world: &World, e: Entity| {
            world
                .entity(e)
                .get::<PointLight>()
                .unwrap()
                .shadow_maps_enabled
        };
        let last = *entities(&synced).last().unwrap();
        assert!(!casts(&world, last));
        // The first becomes an object: the last now gets its shadow.
        let mut items = lamps.clone();
        items[0] = solid(0.0, 0.5);
        synced.apply(&mut world, &scene(&items));
        assert!(casts(&world, last));
    }

    #[test]
    fn rotation_is_about_fixed_x_then_y_then_z() {
        let SceneItem::Object(mut o) = solid(0.0, 0.5) else {
            unreachable!()
        };
        o.transform.rotation = [90.0, 90.0, 0.0];
        // y goes to z about x, and z then to x about y.
        let turned = transform(&o).rotation * Vec3::Y;
        assert!(turned.distance(Vec3::X) < 1e-5, "{turned}");
    }

    #[test]
    fn the_last_environment_is_the_surroundings() {
        let (mut world, mut synced) = (world(), Synced::new());
        let around = |strength| {
            SceneItem::Environment(Environment {
                ambient_strength: strength,
                ..NO_ENVIRONMENT
            })
        };
        synced.apply(&mut world, &scene(&[around(10.0), around(20.0)]));
        assert_eq!(world.resource::<GlobalAmbientLight>().brightness, 20.0);
        synced.apply(&mut world, &scene(&[]));
        assert_eq!(world.resource::<GlobalAmbientLight>().brightness, 80.0);
    }
}
