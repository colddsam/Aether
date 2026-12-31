//! STEP and IGES: solids of our own files, and exact surfaces as CAD programs write them.

mod common;

use std::f32::consts::PI;
use std::fmt::Write;

use aether_core::glam::Vec3;
use aether_core::*;
use aether_interchange::{Error, Format, Model, Source, export, import, no_files, read};
use common::*;

fn open(format: Format, data: &[u8]) -> Result<Model, Error> {
    read(format, &Source { name: "part.x", data, files: &no_files })
}

/// Surface and volume of everything together, and the corners that are furthest apart.
fn total(model: &Model) -> (f32, f32, Vec3, Vec3) {
    let places = model.places();
    let mut out = (0.0, 0.0, Vec3::INFINITY, Vec3::NEG_INFINITY);
    for (node, place) in model.nodes.iter().zip(&places) {
        let Some(mesh) = &node.mesh else { continue };
        let (area, volume) = measure(mesh, *place);
        out.0 += area;
        out.1 += volume;
        for p in mesh.points.iter().map(|p| place.transform_point3(*p)) {
            (out.2, out.3) = (out.2.min(p), out.3.max(p));
        }
    }
    out
}

/// Every edge has two faces, so nothing gapes.
fn assert_closed(model: &Model) {
    for node in &model.nodes {
        let Some(mesh) = &node.mesh else { continue };
        let mut edges = std::collections::HashMap::new();
        for range in mesh.faces() {
            let c = &mesh.corners[range];
            for i in 0..c.len() {
                *edges.entry((c[i], c[(i + 1) % c.len()])).or_insert(0) += 1;
            }
        }
        for (&(a, b), n) in &edges {
            assert!(*n == 1 && edges.get(&(b, a)) == Some(&1), "{} gapes at {a} {b}", node.name);
        }
    }
}

fn near(a: f32, b: f32, by: f32) {
    assert!((a - b).abs() <= by * b.abs(), "{a} is not {b}");
}

#[test]
fn solids_survive() {
    let bus = table();
    let before = model(&bus);
    for format in [Format::Step, Format::Iges] {
        let out = export(bus.scene(), None, format, "test").unwrap();
        let after = open(format, &out.files[0].1).unwrap();
        assert!(after.warnings.is_empty(), "{format:?} {:?}", after.warnings);
        assert_closed(&after);
        for name in ["Lid", "Foot"] {
            assert_same_shape(&before, &after, name);
        }
        let (_, lid) = node(&after, "Lid");
        assert_eq!(lid.mesh.as_ref().unwrap().sizes, [4; 6], "{format:?} keeps polygons");
        let color = after.materials[lid.materials[0].unwrap()].values.base_color;
        assert!(color.abs_diff_eq(Vec3::new(0.2, 0.4, 0.6), 1e-3), "{format:?} {color}");
        // As a scene, it is one step like every import.
        let scene = model(&through(&bus, format));
        assert_same_shape(&before, &scene, "Lid");
    }
}

/// Entities of a STEP file, whose numbers are counted here.
#[derive(Default)]
struct Step(String, usize);

impl Step {
    fn add(&mut self, text: impl AsRef<str>) -> String {
        self.1 += 1;
        writeln!(self.0, "#{}={};", self.1, text.as_ref()).unwrap();
        format!("#{}", self.1)
    }
    fn point(&mut self, p: [f64; 3]) -> String {
        self.add(format!("CARTESIAN_POINT('',({:?},{:?},{:?}))", p[0], p[1], p[2]))
    }
    fn way(&mut self, p: [f64; 3]) -> String {
        self.add(format!("DIRECTION('',({:?},{:?},{:?}))", p[0], p[1], p[2]))
    }
    fn place(&mut self, at: [f64; 3], z: [f64; 3]) -> String {
        let (at, z) = (self.point(at), self.way(z));
        self.add(format!("AXIS2_PLACEMENT_3D('',{at},{z},$)"))
    }
    fn vertex(&mut self, p: [f64; 3]) -> String {
        let p = self.point(p);
        self.add(format!("VERTEX_POINT('',{p})"))
    }
    /// A whole circle around Z, which begins and ends at +X.
    fn circle(&mut self, z: f64, r: f64) -> String {
        let (p, x) = (self.point([0.0, 0.0, z]), self.way([1.0, 0.0, 0.0]));
        let up = self.way([0.0, 0.0, 1.0]);
        let place = self.add(format!("AXIS2_PLACEMENT_3D('',{p},{up},{x})"));
        let v = self.vertex([r, 0.0, z]);
        let c = self.add(format!("CIRCLE('',{place},{r:?})"));
        self.add(format!("EDGE_CURVE('',{v},{v},{c},.T.)"))
    }
    fn bound(&mut self, edges: &[(&str, bool)]) -> String {
        let mut all = Vec::new();
        for (edge, way) in edges {
            let way = if *way { "T" } else { "F" };
            all.push(self.add(format!("ORIENTED_EDGE('',*,*,{edge},.{way}.)")));
        }
        let l = self.add(format!("EDGE_LOOP('',({}))", all.join(",")));
        self.add(format!("FACE_BOUND('',{l},.T.)"))
    }
    fn face(&mut self, bounds: &[String], surface: &str, way: bool) -> String {
        let way = if way { "T" } else { "F" };
        self.add(format!("ADVANCED_FACE('',({}),{surface},.{way}.)", bounds.join(",")))
    }
    fn solid(&mut self, name: &str, faces: &[String]) -> String {
        let shell = self.add(format!("CLOSED_SHELL('',({}))", faces.join(",")));
        self.add(format!("MANIFOLD_SOLID_BREP('{name}',{shell})"))
    }
    fn context(&mut self, unit: &str) -> String {
        let unit = self.add(unit);
        self.add(format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT(({unit}))\
             REPRESENTATION_CONTEXT('',''))"
        ))
    }
    /// A product with a shape. Gives its definition and its representation.
    fn product(&mut self, name: &str, items: &[String], context: &str) -> (String, String) {
        let p = self.add(format!("PRODUCT('{name}','{name}','',())"));
        let f = self.add(format!("PRODUCT_DEFINITION_FORMATION('','',{p})"));
        let d = self.add(format!("PRODUCT_DEFINITION('','',{f},$)"));
        let s = self.add(format!("PRODUCT_DEFINITION_SHAPE('','',{d})"));
        let r = self.add(format!("SHAPE_REPRESENTATION('',({}),{context})", items.join(",")));
        self.add(format!("SHAPE_DEFINITION_REPRESENTATION({s},{r})"));
        (d, r)
    }
    fn file(&self) -> Vec<u8> {
        format!("ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n{}ENDSEC;\nEND-ISO-10303-21;\n", self.0)
            .into_bytes()
    }
}

const MM: &str = "(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))";

/// Opens a file with one solid of faces, in metres with Z up as they are written.
fn single(step: &mut Step, faces: &[String]) -> Model {
    let solid = step.solid("Solid", faces);
    let context = step.context("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.))");
    step.product("Part", &[solid], &context);
    open(Format::Step, &step.file()).unwrap()
}

/// A cylinder with or without the line at which its side begins.
fn cylinder(step: &mut Step, r: f64, h: f64, with_seam: bool) -> Vec<String> {
    let (low, high) = (step.circle(0.0, r), step.circle(h, r));
    let place = step.place([0.0; 3], [0.0, 0.0, 1.0]);
    let side = step.add(format!("CYLINDRICAL_SURFACE('',{place},{r:?})"));
    let bounds = if with_seam {
        let (a, b) = (step.vertex([r, 0.0, 0.0]), step.vertex([r, 0.0, h]));
        let (p, up) = (step.point([r, 0.0, 0.0]), step.way([0.0, 0.0, 1.0]));
        let up = step.add(format!("VECTOR('',{up},1.0)"));
        let line = step.add(format!("LINE('',{p},{up})"));
        let seam = step.add(format!("EDGE_CURVE('',{a},{b},{line},.T.)"));
        vec![step.bound(&[(&low, true), (&seam, true), (&high, false), (&seam, false)])]
    } else {
        vec![step.bound(&[(&low, true)]), step.bound(&[(&high, false)])]
    };
    let side = step.face(&bounds, &side, true);
    let bottom = step.add(format!("PLANE('',{place})"));
    let bound = step.bound(&[(&low, false)]);
    let bottom = step.face(&[bound], &bottom, false);
    let place = step.place([0.0, 0.0, h], [0.0, 0.0, 1.0]);
    let top = step.add(format!("PLANE('',{place})"));
    let bound = step.bound(&[(&high, true)]);
    let top = step.face(&[bound], &top, true);
    vec![side, bottom, top]
}

#[test]
fn cylinders_with_and_without_seams() {
    for with_seam in [true, false] {
        let mut step = Step::default();
        let faces = cylinder(&mut step, 0.5, 2.0, with_seam);
        let model = single(&mut step, &faces);
        assert!(model.warnings.is_empty(), "{:?}", model.warnings);
        assert_closed(&model);
        let (area, volume, low, high) = total(&model);
        near(volume, PI * 0.25 * 2.0, 0.01);
        near(area, 2.0 * PI * 0.5 * 2.0 + 2.0 * PI * 0.25, 0.01);
        // Z of the file is up.
        near(high.y - low.y, 2.0, 1e-5);
        near(high.x - low.x, 1.0, 1e-5);
        let mesh = node(&model, "Solid").1.mesh.clone().unwrap();
        assert!(mesh.sizes.len() < 200, "{} faces are too many", mesh.sizes.len());
    }
}

#[test]
fn balls_and_rings_without_edges() {
    let mut step = Step::default();
    let place = step.place([0.0; 3], [0.0, 0.0, 1.0]);
    let ball = step.add(format!("SPHERICAL_SURFACE('',{place},2.0)"));
    let vertex = step.vertex([0.0, 0.0, 2.0]);
    let l = step.add(format!("VERTEX_LOOP('',{vertex})"));
    let bound = step.add(format!("FACE_BOUND('',{l},.T.)"));
    let face = step.face(&[bound], &ball, true);
    let model = single(&mut step, &[face]);
    let (area, volume, ..) = total(&model);
    assert_closed(&model);
    near(area, 4.0 * PI * 4.0, 0.02);
    near(volume, 4.0 / 3.0 * PI * 8.0, 0.03);
    let mut step = Step::default();
    let place = step.place([0.0; 3], [0.0, 1.0, 0.0]);
    let ring = step.add(format!("TOROIDAL_SURFACE('',{place},3.0,1.0)"));
    let face = step.face(&[], &ring, true);
    let model = single(&mut step, &[face]);
    assert_closed(&model);
    near(total(&model).1, 2.0 * PI * PI * 3.0, 0.03);
}

#[test]
fn cones_and_half_balls_end_at_a_point() {
    for is_ball in [true, false] {
        let mut step = Step::default();
        let edge = step.circle(0.0, 1.0);
        let place = step.place([0.0; 3], [0.0, 0.0, 1.0]);
        let round = if is_ball {
            step.add(format!("SPHERICAL_SURFACE('',{place},1.0)"))
        } else {
            // It gets narrower towards the top, so the axis points down.
            let place = step.place([0.0; 3], [0.0, 0.0, -1.0]);
            step.add(format!("CONICAL_SURFACE('',{place},1.0,{:?})", 0.5f64.atan()))
        };
        let bound = step.bound(&[(&edge, true)]);
        let round = step.face(&[bound], &round, true);
        let bound = step.bound(&[(&edge, false)]);
        let flat = step.add(format!("PLANE('',{place})"));
        let flat = step.face(&[bound], &flat, false);
        let model = single(&mut step, &[round, flat]);
        assert!(model.warnings.is_empty(), "{:?}", model.warnings);
        assert_closed(&model);
        // Both have a third or two of the cylinder around them; the cone is 2 high.
        near(total(&model).1, 2.0 / 3.0 * PI, 0.03);
    }
}

#[test]
fn splines_and_holes() {
    // A plate of 4 by 4 by 1 with a round hole of radius 1, whose top is a flat spline.
    let mut step = Step::default();
    let corners = [[-2.0, -2.0], [2.0, -2.0], [2.0, 2.0], [-2.0, 2.0]];
    let mut faces = Vec::new();
    let mut edges: Vec<Vec<String>> = Vec::new();
    let vertices: Vec<Vec<String>> =
        [0.0, 1.0].map(|z| corners.iter().map(|c| step.vertex([c[0], c[1], z])).collect()).to_vec();
    let line = |step: &mut Step, a: [f64; 3], b: [f64; 3], va: &str, vb: &str| {
        let p = step.point(a);
        let d = step.way([b[0] - a[0], b[1] - a[1], b[2] - a[2]]);
        let d = step.add(format!("VECTOR('',{d},1.0)"));
        let l = step.add(format!("LINE('',{p},{d})"));
        step.add(format!("EDGE_CURVE('',{va},{vb},{l},.T.)"))
    };
    for (level, z) in [0.0, 1.0].into_iter().enumerate() {
        let around = (0..4).map(|i| {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let v = &vertices[level];
            line(&mut step, [a[0], a[1], z], [b[0], b[1], z], &v[i], &v[(i + 1) % 4])
        });
        edges.push(around.collect());
    }
    let up: Vec<String> = (0..4)
        .map(|i| {
            let c = corners[i];
            line(&mut step, [c[0], c[1], 0.0], [c[0], c[1], 1.0], &vertices[0][i], &vertices[1][i])
        })
        .collect();
    for i in 0..4 {
        let normal = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]][i];
        let place = step.place([corners[i][0], corners[i][1], 0.0], normal);
        let plane = step.add(format!("PLANE('',{place})"));
        let next = (i + 1) % 4;
        let bound = step.bound(&[
            (&edges[0][i], true),
            (&up[next], true),
            (&edges[1][i], false),
            (&up[i], false),
        ]);
        faces.push(step.face(&[bound], &plane, true));
    }
    let (low, high) = (step.circle(0.0, 1.0), step.circle(1.0, 1.0));
    let place = step.place([0.0; 3], [0.0, 0.0, 1.0]);
    let wall = step.add(format!("CYLINDRICAL_SURFACE('',{place},1.0)"));
    let bounds = [step.bound(&[(&low, false)]), step.bound(&[(&high, true)])];
    faces.push(step.face(&bounds, &wall, false));
    let bottom = step.add(format!("PLANE('',{place})"));
    let around: Vec<(&str, bool)> = edges[0].iter().rev().map(|e| (e.as_str(), false)).collect();
    let bounds = [step.bound(&around), step.bound(&[(&low, true)])];
    faces.push(step.face(&bounds, &bottom, false));
    let mut rows = Vec::new();
    for x in [-3.0, 0.0, 3.0] {
        let row: Vec<String> = [-3.0, 0.0, 3.0].iter().map(|y| step.point([x, *y, 1.0])).collect();
        rows.push(format!("({})", row.join(",")));
    }
    let top = step.add(format!(
        "B_SPLINE_SURFACE_WITH_KNOTS('',2,2,({}),.UNSPECIFIED.,.F.,.F.,.F.,(3,3),(3,3),(0.,1.),\
         (0.,1.),.UNSPECIFIED.)",
        rows.join(",")
    ));
    let around: Vec<(&str, bool)> = edges[1].iter().map(|e| (e.as_str(), true)).collect();
    let bounds = [step.bound(&around), step.bound(&[(&high, false)])];
    faces.push(step.face(&bounds, &top, true));
    let model = single(&mut step, &faces);
    assert!(model.warnings.is_empty(), "{:?}", model.warnings);
    assert_closed(&model);
    near(total(&model).1, 16.0 - PI, 0.01);
}

#[test]
fn assemblies_units_and_colors() {
    let mut step = Step::default();
    let mm = step.context(MM);
    let faces = cylinder(&mut step, 10.0, 20.0, true);
    let solid = step.solid("NONE", &faces);
    let origin = step.place([0.0; 3], [0.0, 0.0, 1.0]);
    let (pin, pin_shape) =
        step.product("Pin \\X2\\00E4\\X0\\", &[origin.clone(), solid.clone()], &mm);
    // The whole is in inches.
    let base = step.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
    let measure = step.add(format!("LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),{base})"));
    let inch = step
        .context(&format!("(CONVERSION_BASED_UNIT('INCH',{measure})LENGTH_UNIT()NAMED_UNIT(*))"));
    let places =
        [step.place([0.0; 3], [0.0, 0.0, 1.0]), step.place([10.0, 0.0, 0.0], [1.0, 0.0, 0.0])];
    let (whole, whole_shape) = step.product("Whole", &places, &inch);
    for (i, place) in places.iter().enumerate() {
        let usage =
            step.add(format!("NEXT_ASSEMBLY_USAGE_OCCURRENCE('{i}','','',{whole},{pin},$)"));
        let shape = step.add(format!("PRODUCT_DEFINITION_SHAPE('','',{usage})"));
        let way = step.add(format!("ITEM_DEFINED_TRANSFORMATION('','',{origin},{place})"));
        let relation = step.add(format!(
            "(REPRESENTATION_RELATIONSHIP('','',{pin_shape},{whole_shape})\
             REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION({way})SHAPE_REPRESENTATION_RELATIONSHIP())"
        ));
        step.add(format!("CONTEXT_DEPENDENT_SHAPE_REPRESENTATION({relation},{shape})"));
    }
    let color = step.add("COLOUR_RGB('',1.0,0.0,0.0)");
    let color = step.add(format!("FILL_AREA_STYLE_COLOUR('',{color})"));
    let color = step.add(format!("FILL_AREA_STYLE('',({color}))"));
    let color = step.add(format!("SURFACE_STYLE_FILL_AREA({color})"));
    let color = step.add(format!("SURFACE_SIDE_STYLE('',({color}))"));
    let color = step.add(format!("SURFACE_STYLE_USAGE(.BOTH.,{color})"));
    let color = step.add(format!("PRESENTATION_STYLE_ASSIGNMENT(({color}))"));
    step.add(format!("STYLED_ITEM('',({color}),{solid})"));

    let model = open(Format::Step, &step.file()).unwrap();
    assert!(model.warnings.is_empty(), "{:?}", model.warnings);
    let pins: Vec<usize> =
        (0..model.nodes.len()).filter(|&i| model.nodes[i].mesh.is_some()).collect();
    assert_eq!(pins.len(), 2);
    let places = model.places();
    let bounds = |i: usize| {
        let points = &model.nodes[pins[i]].mesh.as_ref().unwrap().points;
        let points = points.iter().map(|p| places[pins[i]].transform_point3(*p));
        points.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(p), b.max(p)))
    };
    let (low, high) = bounds(0);
    assert!(low.abs_diff_eq(Vec3::new(-0.01, 0.0, -0.01), 1e-4), "{low}");
    assert!(high.abs_diff_eq(Vec3::new(0.01, 0.02, 0.01), 1e-4), "{high}");
    // The second lies along X, 10 inches away.
    let (low, high) = bounds(1);
    near(low.x, 0.254, 1e-4);
    near(high.x, 0.274, 1e-4);
    assert_eq!(model.materials[0].values.base_color, Vec3::X);
    assert!(model.nodes.iter().any(|n| n.name == "Pin ä"));
    // Both show one mesh.
    let mesh = |i: usize| model.nodes[pins[i]].mesh.clone().unwrap();
    assert!(std::sync::Arc::ptr_eq(&mesh(0), &mesh(1)));
}

/// Lines of an IGES file with entities given as kind, form, whether it is only a part, and values.
fn iges(unit: &str, entities: &[(u32, u32, bool, &str)]) -> Vec<u8> {
    let global =
        format!("1H,,1H;,1Ha,1Ha,1Hx,1Hx,32,38,6,308,15,1Ha,1.,{unit},,1,.01,1Hd,.001,10.;");
    let mut out = format!("{:<72}S      1\n", "");
    for (i, part) in global.as_bytes().chunks(72).enumerate() {
        writeln!(out, "{:<72}G{:>7}", std::str::from_utf8(part).unwrap(), i + 1).unwrap();
    }
    let (mut directory, mut parameters, mut lines) = (String::new(), String::new(), 0);
    for (i, (kind, form, is_part, values)) in entities.iter().enumerate() {
        let id = i * 2 + 1;
        let text = format!("{kind},{values};");
        let parts: Vec<&[u8]> = text.as_bytes().chunks(64).collect();
        let status = if *is_part { "00010000" } else { "00000000" };
        let empty = " ".repeat(48);
        writeln!(directory, "{kind:>8}{:>8}{empty}{status}D{id:>7}", lines + 1).unwrap();
        let end = " ".repeat(32);
        writeln!(directory, "{kind:>8}{:>16}{:>8}{form:>8}{end}D{:>7}", 0, parts.len(), id + 1)
            .unwrap();
        for part in parts {
            lines += 1;
            let part = std::str::from_utf8(part).unwrap();
            writeln!(parameters, "{part:<64}{id:>8}P{lines:>7}").unwrap();
        }
    }
    out += &directory;
    out += &parameters;
    out.into_bytes()
}

#[test]
fn trimmed_iges_surfaces() {
    // A flat spline from -3 to 3, cut out by a circle of radius 2 with a hole of radius 1.
    let file = iges(
        "1,2HIN",
        &[
            (
                128,
                0,
                true,
                "1,1,1,1,0,0,1,0,0,0.,0.,1.,1.,0.,0.,1.,1.,1.,1.,1.,1.,-3.,-3.,0.,3.,-3.,0.,-3.,\
                        3.,0.,3.,3.,0.,0.,1.,0.,1.",
            ),
            (100, 0, true, "0.,0.,0.,2.,0.,2.,0."),
            (100, 0, true, "0.,0.,0.,1.,0.,1.,0."),
            (142, 0, true, "0,1,0,3,2"),
            (142, 0, true, "0,1,0,5,2"),
            (144, 0, false, "1,1,1,7,9"),
        ],
    );
    let model = open(Format::Iges, &file).unwrap();
    assert!(model.warnings.is_empty(), "{:?}", model.warnings);
    let inch = 0.0254f32;
    let (area, _, low, high) = total(&model);
    near(area, PI * 3.0 * inch * inch, 0.01);
    near(high.x - low.x, 4.0 * inch, 1e-3);
}

#[test]
fn turned_and_moved_iges_surfaces() {
    // A line at x = 1 from z = 0 to 2 turned around Z, moved by 5 along X, with its outline in
    // parameters: a quarter of the way around.
    let quarter = std::f64::consts::FRAC_PI_2;
    let outline = format!("1,5,0.,0.,0.,1.,0.,1.,{quarter},0.,{quarter},0.,0.");
    let file = iges(
        "6,1HM",
        &[
            (110, 0, true, "0.,0.,0.,0.,0.,1."),
            (110, 0, true, "1.,0.,0.,1.,0.,2."),
            (120, 0, true, "1,3,0.,6.283185307179586"),
            (106, 63, true, &outline),
            (142, 0, true, "0,5,7,0,1"),
            (124, 0, true, "1.,0.,0.,5.,0.,1.,0.,0.,0.,0.,1.,0."),
            (144, 0, false, "5,1,0,9"),
        ],
    );
    let text = String::from_utf8(file).unwrap();
    // The seventh number of the directory is the matrix.
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line =
        lines.iter().position(|l| l.starts_with("     144") && l.contains("D     13")).unwrap();
    lines[line].replace_range(48..56, "      11");
    let model = open(Format::Iges, lines.join("\n").as_bytes()).unwrap();
    assert!(model.warnings.is_empty(), "{:?}", model.warnings);
    let (area, _, low, high) = total(&model);
    near(area, PI / 2.0 * 2.0, 0.01);
    assert!(low.abs_diff_eq(Vec3::new(5.0, 0.0, -1.0), 1e-3), "{low}");
    assert!(high.abs_diff_eq(Vec3::new(6.0, 2.0, 0.0), 1e-3), "{high}");
}

#[test]
fn damaged_cad_files_are_refused_without_a_panic() {
    let bus = table();
    let mut round = Step::default();
    let faces = cylinder(&mut round, 1.0, 1.0, true);
    let solid = round.solid("A", &faces);
    let context = round.context(MM);
    round.product("A", &[solid], &context);
    let written = |format| export(bus.scene(), None, format, "test").unwrap().files.remove(0).1;
    for (format, data) in [
        (Format::Step, round.file()),
        (Format::Step, written(Format::Step)),
        (Format::Iges, written(Format::Iges)),
    ] {
        let scene = CommandBus::default();
        let step = (data.len() / 150).max(1);
        for at in (0..data.len()).step_by(step) {
            let mut digit = data.clone();
            digit[at] = b'9';
            let mut gone = data.clone();
            gone.remove(at);
            for data in [&data[..at], &digit, &gone] {
                let source = Source { name: "a", data, files: &no_files };
                let _ = import(scene.scene(), format, &source);
            }
        }
    }
    let loops = "ISO-10303-21;\nDATA;\n#1=MANIFOLD_SOLID_BREP('',#2);\n#2=CLOSED_SHELL('',(#3));\n\
                 #3=ADVANCED_FACE('',(),#4,.T.);\n#4=RECTANGULAR_TRIMMED_SURFACE('',#4,0.,1.,0.,1.,.T.,\
                 .T.);\nENDSEC;";
    assert!(open(Format::Step, loops.as_bytes()).is_err());
}

/// Solids that OpenCASCADE 8.0 wrote, with the volume and surface that it measures, in mm.
#[test]
fn files_of_opencascade_have_their_size() {
    let files: [(&str, &[u8], f64, f64); 4] = [
        ("tip.step", include_bytes!("data/tip.step"), 1570.8, 880.5),
        ("bite.step", include_bytes!("data/bite.step"), 3665.2, 1335.2),
        // Loose surfaces, which do not say where outside is.
        ("bite.igs", include_bytes!("data/bite.faces.igs"), 3665.2, 1335.2),
        ("torus.igs", include_bytes!("data/torus.brep.igs"), 9869.6, 3947.8),
    ];
    for (name, data, volume, area) in files {
        let model = open(Format::of_path(name).unwrap(), data).unwrap();
        assert!(model.warnings.is_empty(), "{name} {:?}", model.warnings);
        assert_closed(&model);
        let (a, v, ..) = total(&model);
        near(v, (volume * 1e-9) as f32, 0.025);
        near(a, (area * 1e-6) as f32, 0.015);
        // Solids stay solids when they are written again.
        let mut bus = CommandBus::default();
        let source = Source { name, data, files: &no_files };
        let new = import(bus.scene(), Format::of_path(name).unwrap(), &source).unwrap();
        run(&mut bus, new.command);
        let out = export(bus.scene(), None, Format::Step, "again").unwrap();
        let text = String::from_utf8(out.files[0].1.clone()).unwrap();
        assert!(text.contains("MANIFOLD_SOLID_BREP"), "{name}");
    }
}

/// Small files that would keep the computer busy for ever are refused soon.
#[test]
fn files_that_grow_without_end_are_refused() {
    let start = std::time::Instant::now();
    // Each curve is twice the one before, and so is each part.
    let mut curves = Step::default();
    let (a, b) = (curves.point([0.0; 3]), curves.point([1.0, 0.0, 0.0]));
    let mut last = curves.add(format!("POLYLINE('',({a},{b}))"));
    for _ in 0..60 {
        let half = curves.add(format!("COMPOSITE_CURVE_SEGMENT(.CONTINUOUS.,.T.,{last})"));
        last = curves.add(format!("COMPOSITE_CURVE('',({half},{half}),.F.)"));
    }
    let vertex = curves.vertex([0.0; 3]);
    let edge = curves.add(format!("EDGE_CURVE('',{vertex},{vertex},{last},.T.)"));
    let place = curves.place([0.0; 3], [0.0, 0.0, 1.0]);
    let plane = curves.add(format!("PLANE('',{place})"));
    let bound = curves.bound(&[(&edge, true)]);
    let face = curves.face(&[bound], &plane, true);
    let own = format!("#{}", curves.1 + 1);
    let itself = curves.add(format!("ORIENTED_FACE('',*,{own},.T.)"));
    curves.solid("A", &[face, itself]);
    assert!(open(Format::Step, &curves.file()).is_err());

    let mut parts = Step::default();
    let context = parts.context(MM);
    let (mut last, _) = parts.product("P", &[], &context);
    for _ in 0..60 {
        let (whole, _) = parts.product("W", &[], &context);
        for _ in 0..2 {
            parts.add(format!("NEXT_ASSEMBLY_USAGE_OCCURRENCE('','','',{whole},{last},$)"));
        }
        last = whole;
    }
    assert!(open(Format::Step, &parts.file()).is_err());

    // One round face with so many holes that filling it would take hours.
    let mut holes = Step::default();
    let place = holes.place([0.0; 3], [0.0, 0.0, 1.0]);
    let plane = holes.add(format!("PLANE('',{place})"));
    let corners: Vec<String> = (0..1000)
        .map(|i| (f64::from(i) * std::f64::consts::TAU / 1000.0).sin_cos())
        .map(|(y, x)| holes.point([x, y, 0.0]))
        .collect();
    let ring = holes.add(format!("POLY_LOOP('',({}))", corners.join(",")));
    let bound = holes.add(format!("FACE_BOUND('',{ring},.T.)"));
    let face = holes.face(&vec![bound; 10_000], &plane, true);
    holes.solid("A", &[face]);
    let error = open(Format::Step, &holes.file()).unwrap_err().to_string();
    assert!(error.contains("too many holes"), "{error}");

    let mut groups: Vec<(u32, u32, bool, String)> = Vec::new();
    for i in 0..31 {
        let next = i * 4 + 5;
        groups.push((408, 0, i > 0, format!("{},0.,0.,0.,1.", i * 4 + 3)));
        groups.push((308, 0, true, format!("0,1HA,2,{next},{next}")));
    }
    let groups: Vec<_> = groups.iter().map(|(a, b, c, d)| (*a, *b, *c, d.as_str())).collect();
    assert!(open(Format::Iges, &iges("2,2HMM", &groups)).is_err());
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}
