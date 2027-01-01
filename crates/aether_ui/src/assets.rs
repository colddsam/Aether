//! Built-in assets: click to add or apply, or drag into the viewport.

use aether_core::glam::{Quat, Vec3};
use aether_core::mesh::{primitive_bounds, primitive_mesh};
use aether_core::{Camera, EngineCommand, EntityDesc, Light, Material, Primitive, Transform};
use egui::{
    Align2, Color32, FontId, Mesh, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, TextEdit, Ui,
    pos2, vec2,
};

use crate::state::{EditorState, UiAction, UiContext};
use crate::theme;

struct Preset {
    name: &'static str,
    material: Material,
}

const fn preset(name: &'static str, rgb: [f32; 3], metallic: f32, roughness: f32) -> Preset {
    Preset {
        name,
        material: Material {
            base_color: Vec3::from_array(rgb),
            metallic,
            roughness,
            emissive: Vec3::ZERO,
            emissive_strength: 1.0,
        },
    }
}

const PRESETS: [Preset; 10] = [
    preset("Clay", [0.62, 0.55, 0.49], 0.0, 0.85),
    preset("White plastic", [0.85, 0.85, 0.85], 0.0, 0.35),
    preset("Red paint", [0.72, 0.04, 0.03], 0.0, 0.25),
    preset("Blue rubber", [0.03, 0.12, 0.42], 0.0, 0.75),
    preset("Moss", [0.1, 0.2, 0.05], 0.0, 0.95),
    preset("Charcoal", [0.03, 0.03, 0.035], 0.0, 0.6),
    preset("Gold", [1.0, 0.77, 0.34], 1.0, 0.25),
    preset("Copper", [0.95, 0.64, 0.54], 1.0, 0.3),
    preset("Steel", [0.56, 0.57, 0.58], 1.0, 0.4),
    Preset {
        name: "Glow",
        material: Material {
            base_color: Vec3::new(0.1, 0.05, 0.02),
            metallic: 0.0,
            roughness: 0.6,
            emissive: Vec3::new(1.0, 0.45, 0.12),
            emissive_strength: 6.0,
        },
    },
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AssetItem {
    Mesh(Primitive),
    PointLight,
    SpotLight,
    AreaLight,
    Sun,
    Camera,
    Empty,
    /// Index into the material presets.
    Material(usize),
}

impl AssetItem {
    /// Everything that is no mesh or material.
    pub const OTHERS: [Self; 6] =
        [Self::PointLight, Self::SpotLight, Self::AreaLight, Self::Sun, Self::Camera, Self::Empty];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mesh(p) => p.name(),
            Self::PointLight => "Point light",
            Self::SpotLight => "Spot light",
            Self::AreaLight => "Area light",
            Self::Sun => "Sun",
            Self::Camera => "Camera",
            Self::Empty => "Empty",
            Self::Material(i) => PRESETS[i].name,
        }
    }

    pub fn material(self) -> Option<Material> {
        match self {
            Self::Material(i) => Some(PRESETS[i].material),
            _ => None,
        }
    }

    /// Command that adds this asset standing on `point`; `None` for materials.
    pub fn spawn_at(self, point: Vec3) -> Option<EngineCommand> {
        let raised = |height: f32| Transform::from_translation(point + Vec3::Y * height);
        let entity = match self {
            Self::Mesh(p) => {
                EntityDesc::mesh(p, Material::default()).at(raised(-primitive_bounds(p).min.y))
            }
            Self::PointLight => EntityDesc::light("Point light", Light::POINT).at(raised(2.0)),
            // These shine down.
            Self::SpotLight | Self::AreaLight => {
                let (name, light) = match self {
                    Self::SpotLight => ("Spot light", Light::SPOT),
                    _ => ("Area light", Light::AREA),
                };
                let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
                EntityDesc::light(name, light).at(raised(3.0).with_rotation(down))
            }
            Self::Sun => {
                let direction = Quat::from_euler(aether_core::glam::EulerRot::YXZ, 0.6, -0.9, 0.0);
                EntityDesc::light("Sun", Light::SUN).at(raised(4.0).with_rotation(direction))
            }
            Self::Camera => EntityDesc {
                camera: Some(Camera::default()),
                ..EntityDesc::empty("Camera").at(raised(1.6))
            },
            Self::Empty => EntityDesc::empty("Empty").at(raised(0.0)),
            Self::Material(_) => return None,
        };
        Some(EngineCommand::spawn(entity))
    }
}

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    ui.horizontal(|ui| {
        ui.add(
            TextEdit::singleline(&mut state.asset_filter)
                .hint_text("Search assets")
                .desired_width(200.0),
        );
        ui.weak("Click to add or apply, or drag into the viewport.");
    });
    let filter = state.asset_filter.trim().to_lowercase();
    let matches = |item: &AssetItem| item.name().to_lowercase().contains(&filter);
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let mut found = false;
        let groups: [(&str, Vec<AssetItem>); 3] = [
            ("Meshes", Primitive::ALL.map(AssetItem::Mesh).to_vec()),
            ("Materials", (0..PRESETS.len()).map(AssetItem::Material).collect()),
            ("Lights and cameras", AssetItem::OTHERS.to_vec()),
        ];
        for (title, items) in groups {
            if !items.iter().any(&matches) {
                continue;
            }
            found = true;
            ui.add_space(4.0);
            ui.label(egui::RichText::new(title).color(theme::TEXT_WEAK).size(12.0));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for item in items.into_iter().filter(&matches) {
                    if tile(ui, item).clicked() {
                        activate(state, cx, item);
                    }
                }
            });
        }
        if !found {
            ui.weak("No asset matches your search.");
        }
    });
}

fn activate(state: &mut EditorState, cx: &UiContext<'_>, item: AssetItem) {
    if let Some(command) = item.spawn_at(state.camera.focus.with_y(0.0)) {
        state.command(command);
        return;
    }
    match state.selection.filter(|&id| cx.bus.scene().has_mesh(id)) {
        Some(id) => state.command(EngineCommand::SetMaterial { id, material: item.material() }),
        None => state.actions.push(UiAction::Note {
            message: format!("Select a mesh to apply {}", item.name()),
            is_error: true,
        }),
    }
}

fn tile(ui: &mut Ui, item: AssetItem) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(78.0, 82.0), Sense::click_and_drag());
    response.dnd_set_drag_payload(item);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, item.name()));
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() { theme::HOVERED } else { theme::RAISED };
        ui.painter().rect_filled(rect, 6.0, fill);
        let picture = Rect::from_center_size(rect.center() - vec2(0.0, 9.0), vec2(48.0, 48.0));
        thumbnail(ui.painter(), picture, item);
        ui.painter_at(rect.shrink(2.0)).text(
            pos2(rect.center().x, rect.bottom() - 11.0),
            Align2::CENTER_CENTER,
            item.name(),
            FontId::proportional(11.0),
            theme::TEXT,
        );
        if response.dragged()
            && let Some(pointer) = ui.input(|i| i.pointer.latest_pos())
        {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::unique("dragged asset"),
            ));
            thumbnail(&painter, Rect::from_center_size(pointer, vec2(48.0, 48.0)), item);
        }
    }
    response
}

fn thumbnail(painter: &egui::Painter, rect: Rect, item: AssetItem) {
    let clay = Material { base_color: Vec3::splat(0.6), ..Material::default() };
    let c = rect.center();
    match item {
        AssetItem::Mesh(p) => {
            painter.add(shaded(p, &clay, rect));
        }
        AssetItem::Material(i) => {
            painter.add(shaded(Primitive::Sphere, &PRESETS[i].material, rect));
        }
        AssetItem::PointLight | AssetItem::Sun => {
            let color = Color32::from_rgb(245, 208, 96);
            painter.circle_filled(c, 9.0, color);
            for i in 0..8 {
                let d = egui::Vec2::angled(i as f32 * std::f32::consts::TAU / 8.0);
                let end = if item == AssetItem::Sun { 21.0 } else { 16.0 };
                painter.line_segment([c + d * 12.5, c + d * end], Stroke::new(2.0, color));
            }
        }
        AssetItem::SpotLight | AssetItem::AreaLight => {
            let color = Color32::from_rgb(245, 208, 96);
            // From the side: where the light leaves, and how far it spreads.
            let (from, to) = if item == AssetItem::SpotLight { (2.5, 17.0) } else { (13.0, 18.0) };
            let (top, bottom) = (-13.0, 17.0);
            let cone = [vec2(-from, top), vec2(from, top), vec2(to, bottom), vec2(-to, bottom)];
            let cone = cone.map(|d| c + d).to_vec();
            painter.add(Shape::convex_polygon(cone, color.gamma_multiply(0.35), Stroke::NONE));
            let body = Rect::from_center_size(c + vec2(0.0, top), vec2(from * 2.0 + 4.0, 5.0));
            painter.rect_filled(body, 2.0, color);
        }
        AssetItem::Camera => {
            let color = Color32::from_rgb(120, 180, 240);
            let body = Rect::from_center_size(c - vec2(4.0, 0.0), vec2(26.0, 19.0));
            painter.rect_filled(body, 3.0, color);
            let lens = vec![c + vec2(11.0, 0.0), c + vec2(20.0, -8.0), c + vec2(20.0, 8.0)];
            painter.add(Shape::convex_polygon(lens, color, Stroke::NONE));
        }
        AssetItem::Empty => {
            for (i, d) in [vec2(15.0, 6.0), vec2(0.0, -17.0), vec2(-13.0, 9.0)].iter().enumerate() {
                painter.line_segment([c, c + *d], Stroke::new(2.5, theme::AXES[i]));
            }
        }
    }
}

/// The real mesh, lit and projected on the CPU, as an egui triangle mesh.
fn shaded(primitive: Primitive, material: &Material, rect: Rect) -> Shape {
    let mesh = primitive_mesh(primitive);
    let view = aether_core::glam::Mat3::from_rotation_x(0.45)
        * aether_core::glam::Mat3::from_rotation_y(-0.6);
    let light = Vec3::new(-0.45, 0.7, 0.55).normalize();
    let half_vector = (light + Vec3::Z).normalize();
    let scale = rect.width() * 0.64;
    let project = |p: Vec3| -> Pos2 { rect.center() + vec2(p.x, -p.y) * scale };

    let mut triangles: Vec<_> = mesh
        .triangle_indices()
        .filter_map(|t| {
            let p = t.map(|i| view * mesh.positions[i]);
            let facing = (p[1] - p[0]).cross(p[2] - p[0]).z;
            (facing > 0.0).then(|| (p[0].z + p[1].z + p[2].z, t, p))
        })
        .collect();
    // Painter's algorithm: far to near.
    triangles.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut out = Mesh::default();
    for (_, indices, points) in triangles {
        let first = out.vertices.len() as u32;
        for (index, point) in indices.into_iter().zip(points) {
            let n = view * mesh.normals[index];
            let diffuse = n.dot(light).max(0.0) * 0.9 + 0.22 + 0.12 * n.y.max(0.0);
            let shine = 2f32.powf(9.0 - 8.0 * material.roughness);
            let highlight = n.dot(half_vector).max(0.0).powf(shine) * (1.0 - material.roughness);
            let specular = Vec3::splat(0.35).lerp(material.base_color, material.metallic);
            let color = material.base_color * diffuse
                + specular * highlight * (1.0 + material.metallic)
                + material.emissive * material.emissive_strength.min(1.0);
            let c = color.clamp(Vec3::ZERO, Vec3::ONE).map(|v| v.powf(1.0 / 2.2)) * 255.0;
            out.colored_vertex(project(point), Color32::from_rgb(c.x as u8, c.y as u8, c.z as u8));
        }
        out.add_triangle(first, first + 1, first + 2);
    }
    Shape::mesh(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::{CommandBus, CommandSource};

    #[test]
    fn every_asset_is_valid_and_meshes_stand_on_the_ground() {
        let mut bus = CommandBus::default();
        for primitive in Primitive::ALL {
            let command = AssetItem::Mesh(primitive).spawn_at(Vec3::ZERO).unwrap();
            let id = bus.dispatch(CommandSource::Editor, command).unwrap().created[0];
            assert!(bus.scene().mesh_bounds(id).unwrap().min.y.abs() < 1e-5);
            for i in 0..PRESETS.len() {
                let material = AssetItem::Material(i).material();
                bus.dispatch(CommandSource::Editor, EngineCommand::SetMaterial { id, material })
                    .unwrap();
            }
        }
        for item in AssetItem::OTHERS {
            bus.dispatch(CommandSource::Editor, item.spawn_at(Vec3::ZERO).unwrap()).unwrap();
        }
    }
}
