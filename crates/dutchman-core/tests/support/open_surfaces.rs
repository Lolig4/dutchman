//! Synthetic 10 mm box and separate 20 x 20 mm sheets, generated from round coordinates.
#![allow(dead_code, clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::BTreeMap;
use std::path::Path;

use dutchman_core::{read_bytes, Format, Model, Report};

#[derive(Default)]
struct Step {
    rows: String,
    next: usize,
}

impl Step {
    fn add(&mut self, value: String) -> usize {
        self.next += 1;
        self.rows.push_str(&format!("#{}={value};\n", self.next));
        self.next
    }

    fn point(&mut self, p: [f64; 3]) -> usize {
        self.add(format!("CARTESIAN_POINT('',({},{},{}))", p[0], p[1], p[2]))
    }

    fn direction(&mut self, p: [f64; 3]) -> usize {
        self.add(format!("DIRECTION('',({},{},{}))", p[0], p[1], p[2]))
    }

    fn body(
        &mut self,
        name: &str,
        points: &[[f64; 3]],
        polygons: &[&[usize]],
        solid: bool,
    ) -> usize {
        let vertices: Vec<_> = points
            .iter()
            .map(|p| {
                let point = self.point(*p);
                self.add(format!("VERTEX_POINT('',#{point})"))
            })
            .collect();
        let mut edges = BTreeMap::new();
        let mut faces = Vec::new();
        for polygon in polygons {
            let mut oriented = Vec::new();
            for (k, &a) in polygon.iter().enumerate() {
                let b = polygon[(k + 1) % polygon.len()];
                let key = (a.min(b), a.max(b));
                let (edge, start) = *edges.entry(key).or_insert_with(|| {
                    let origin = self.point(points[a]);
                    let delta: [f64; 3] = std::array::from_fn(|i| points[b][i] - points[a][i]);
                    let length = delta.iter().map(|x| x * x).sum::<f64>().sqrt();
                    let direction = self.direction(delta.map(|x| x / length));
                    let vector = self.add(format!("VECTOR('',#{direction},1.)"));
                    let line = self.add(format!("LINE('',#{origin},#{vector})"));
                    let edge = self.add(format!(
                        "EDGE_CURVE('',#{},#{},#{line},.T.)",
                        vertices[a], vertices[b]
                    ));
                    (edge, a)
                });
                let sense = if start == a { ".T." } else { ".F." };
                let edge = self.add(format!("ORIENTED_EDGE('',*,*,#{edge},{sense})"));
                oriented.push(format!("#{edge}"));
            }
            let edge_loop = self.add(format!("EDGE_LOOP('',({}))", oriented.join(",")));
            let bound = self.add(format!("FACE_OUTER_BOUND('',#{edge_loop},.T.)"));
            let a = points[polygon[0]];
            let b = points[polygon[1]];
            let c = points[polygon[2]];
            let u: [f64; 3] = std::array::from_fn(|i| b[i] - a[i]);
            let v: [f64; 3] = std::array::from_fn(|i| c[i] - b[i]);
            let normal = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let origin = self.point(a);
            let normal = self.direction(normal);
            let x = self.direction(u);
            let placement = self.add(format!("AXIS2_PLACEMENT_3D('',#{origin},#{normal},#{x})"));
            let plane = self.add(format!("PLANE('',#{placement})"));
            let face = self.add(format!("ADVANCED_FACE('',(#{bound}),#{plane},.T.)"));
            faces.push(format!("#{face}"));
        }
        let shell_kind = if solid { "CLOSED_SHELL" } else { "OPEN_SHELL" };
        let shell = self.add(format!("{shell_kind}('',({}))", faces.join(",")));
        if solid {
            self.add(format!("MANIFOLD_SOLID_BREP('{name}',#{shell})"))
        } else {
            self.add(format!("SHELL_BASED_SURFACE_MODEL('{name}',(#{shell}))"))
        }
    }
}

pub fn step(with_box: bool, sheets: usize) -> String {
    let mut step = Step::default();
    let mut bodies = Vec::new();
    if with_box {
        let corners = [
            [0., 0., 0.],
            [10., 0., 0.],
            [10., 10., 0.],
            [0., 10., 0.],
            [0., 0., 10.],
            [10., 0., 10.],
            [10., 10., 10.],
            [0., 10., 10.],
        ];
        let faces: &[&[usize]] = &[
            &[0, 3, 2, 1],
            &[4, 5, 6, 7],
            &[0, 1, 5, 4],
            &[1, 2, 6, 5],
            &[2, 3, 7, 6],
            &[3, 0, 4, 7],
        ];
        bodies.push(step.body("Box", &corners, faces, true));
    }
    for index in 0..sheets {
        let x = 30. + 30. * index as f64;
        let corners = [
            [x, 0., 0.],
            [x + 20., 0., 0.],
            [x + 20., 20., 0.],
            [x, 20., 0.],
        ];
        bodies.push(step.body(
            &format!("Sheet {}", index + 1),
            &corners,
            &[&[0, 1, 2, 3]],
            false,
        ));
    }
    let unit = step.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))".into());
    let angle = step.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))".into());
    let steradian = step.add("(NAMED_UNIT(*)SOLID_ANGLE_UNIT()SI_UNIT($,.STERADIAN.))".into());
    let context = step.add(format!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#{unit},#{angle},#{steradian}))REPRESENTATION_CONTEXT('',''))"
    ));
    let items = bodies
        .iter()
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>()
        .join(",");
    let representation = step.add(format!(
        "SHAPE_REPRESENTATION('Box and sheets',({items}),#{context})"
    ));
    let application = step.add("APPLICATION_CONTEXT('mechanical design')".into());
    let product_context = step.add(format!("PRODUCT_CONTEXT('',#{application},'mechanical')"));
    let product = step.add(format!(
        "PRODUCT('Box and sheets','Box and sheets','',(#{product_context}))"
    ));
    let formation = step.add(format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
    let definition_context = step.add(format!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',#{application},'design')"
    ));
    let definition = step.add(format!(
        "PRODUCT_DEFINITION('','',#{formation},#{definition_context})"
    ));
    let shape = step.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
    step.add(format!(
        "SHAPE_DEFINITION_REPRESENTATION(#{shape},#{representation})"
    ));
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('Synthetic surfaces'),'2;1');\nFILE_NAME('surfaces.step','',(''),(''),'','','');\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n{}ENDSEC;\nEND-ISO-10303-21;\n",
        step.rows
    )
}

pub fn part(with_box: bool, sheets: usize) -> Model {
    let mut model = read_bytes(
        Format::Step,
        Path::new("surfaces.step"),
        step(with_box, sheets).as_bytes(),
        &mut Report::default(),
    )
    .unwrap();
    model.name = "Box and sheets".into();
    model
}
