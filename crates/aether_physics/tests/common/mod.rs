#![allow(dead_code)]

use aether_core::glam::Vec3;
use aether_core::*;
use aether_physics::*;

pub struct Sim {
    pub bus: CommandBus,
    pub physics: Physics,
}

pub fn ground() -> EntityDesc {
    let size = Transform::IDENTITY.with_scale(Vec3::new(100.0, 1.0, 100.0));
    EntityDesc::mesh(Primitive::Plane, Material::default())
        .at(size)
        .named("Ground")
        .with_body(Body::fixed())
}

pub fn shape(primitive: Primitive, at: Vec3) -> EntityDesc {
    EntityDesc::mesh(primitive, Material::default())
        .at(Transform::from_translation(at))
        .with_body(Body::default())
}

impl Sim {
    /// Starts playing a scene with these entities, whose IDs count from 1.
    pub fn new(entities: Vec<EntityDesc>) -> Self {
        Self::with_settings(PhysicsSettings::default(), entities)
    }

    pub fn with_settings(physics: PhysicsSettings, entities: Vec<EntityDesc>) -> Self {
        let mut bus = CommandBus::default();
        let environment = Environment { physics, ..Environment::default() };
        bus.dispatch(CommandSource::System, EngineCommand::SetEnvironment { environment }).unwrap();
        for entity in entities {
            let command = EngineCommand::spawn(entity);
            bus.dispatch(CommandSource::System, command).unwrap();
        }
        bus.begin_play();
        let mut physics = Physics::default();
        physics.start(&mut bus);
        Self { bus, physics }
    }

    pub fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds * TICK_RATE).round() as u32 {
            self.physics.sync(&self.bus);
            self.physics.world.tick();
        }
    }

    pub fn at(&self, id: u64) -> Vec3 {
        self.physics.pose(EntityId(id)).unwrap().0
    }

    pub fn index(&self, id: u64) -> usize {
        self.physics.body_of(EntityId(id)).unwrap()
    }

    pub fn speed(&self, id: u64) -> f32 {
        self.physics.velocity(EntityId(id)).unwrap().length()
    }
}
