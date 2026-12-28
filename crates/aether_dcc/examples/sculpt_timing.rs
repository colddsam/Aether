//! Measures sculpting on a sphere of 250 000 vertices:
//! `cargo run --release -p aether_dcc --example sculpt_timing`

use std::time::Instant;

use aether_dcc::glam::Vec3;
use aether_dcc::sculpt::*;
use aether_dcc::*;

fn timed<T>(what: &str, run: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = run();
    println!("{what:<34} {:8.2} ms", start.elapsed().as_secs_f64() * 1e3);
    result
}

fn main() -> Result<(), DccError> {
    let mut mesh = timed("build the sphere", || {
        Shape::UvSphere { radius: 1.0, segments: 712, rings: 356 }.build()
    })?;
    DccOp::SetShading { smooth: true, sharp_angle_degrees: None }.run(&mut mesh)?;
    println!("{} vertices, {} faces", mesh.vert_count(), mesh.face_count());
    let mut triangles = timed("tessellate", || RenderMesh::new(&mesh));
    let mut surface = timed("start sculpting", || SculptSurface::new(&mesh, &triangles));

    println!("\nmilliseconds per frame, with 5 dabs in each: median / slowest");
    for radius in [0.05, 0.1, 0.2, 0.4, 0.8] {
        print!("radius {radius:<5}");
        for kind in BrushKind::ALL {
            let mut frames = Vec::new();
            surface.begin(Brush { kind, radius, ..Brush::default() }, Vec3::Y)?;
            for i in 1..=40 {
                let angle = i as f32 * radius;
                let point = Vec3::new(angle.sin(), angle.cos(), 0.0);
                let start = Instant::now();
                surface.raycast(point * 3.0, -point);
                surface.extend(point);
                frames.push(start.elapsed().as_secs_f64() * 1e3);
            }
            surface.cancel();
            frames.sort_by(f64::total_cmp);
            print!("  {} {:.1}/{:.1}", kind.name(), frames[20], frames[39]);
        }
        println!();
    }

    println!();
    surface.begin(Brush { radius: 0.4, ..Brush::default() }, Vec3::Y)?;
    surface.extend(Vec3::X);
    let stroke = timed("finish a stroke", || surface.finish()).ok_or("no stroke")?;
    println!("{} vertices moved", stroke.vertices.len());
    let op = DccOp::SculptStroke(stroke);
    timed("apply it to the mesh", || op.run_in_place(&mut mesh))?;
    timed("tessellate again", || triangles.rebuild(&mesh));
    timed("voxel remesh at 0.01", || DccOp::VoxelRemesh { voxel_size: 0.01 }.run(&mut mesh))?;
    println!("{} vertices", mesh.vert_count());
    Ok(())
}
