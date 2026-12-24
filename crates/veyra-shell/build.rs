// Compile just the bundled, reviewed icon geometry. No runtime XML parser, no
// network/file references, no externally supplied SVGs. Each named primitive
// occupies one line; paths restrict themselves to explicit absolute segments.
use std::{env, fs, path::PathBuf};

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    tag.split_once(&format!(" {name}=\""))?
        .1
        .split_once('"')
        .map(|p| p.0)
}

fn number(text: &str) -> String {
    let value: f32 = text.parse().expect("finite SVG number");
    assert!(
        value.is_finite() && value.abs() <= 1000.,
        "icon coordinates must be finite and bounded"
    );
    format!("{value:?}_f32")
}

fn draw_path(d: &str) -> String {
    let mut tokens = d
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty());
    let mut calls = String::new();
    while let Some(op) = tokens.next() {
        let (method, n) = match op {
            "M" => ("move_to", 2),
            "L" => ("line_to", 2),
            "Q" => ("quad_to", 4),
            "C" => ("cubic_to", 6),
            "Z" => ("close", 0),
            _ => panic!("use explicit absolute M/L/Q/C/Z in icon SVG, got {op}"),
        };
        let args = (0..n)
            .map(|_| number(tokens.next().expect("path command argument")))
            .collect::<Vec<_>>()
            .join(",");
        calls.push_str(&format!("p.{method}({args});"));
    }
    format!("super::path(|p|{{{calls}}})")
}

const SOURCES: &[(&str, &[&str])] = &[
    ("brand", &["mark"]),
    (
        "battery",
        &["body", "terminal", "charge-bolt", "topbar-charge-bolt"],
    ),
    ("wifi", &["bands", "point", "topbar-point"]),
    ("search", &["lens", "handle"]),
    (
        "control",
        &[
            "upper",
            "upper-knob",
            "lower",
            "lower-hole",
            "topbar-upper",
            "topbar-upper-knob",
            "topbar-lower",
            "topbar-lower-hole",
        ],
    ),
];

fn main() {
    let mut output = String::from("// Generated from the SVG masters. Do not edit.\n");
    for (file, ids) in SOURCES {
        let path = format!("assets/menubar/{file}.svg");
        println!("cargo:rerun-if-changed={path}");
        let svg = fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path}: {err}"));
        let headline = svg.lines().next().expect("SVG root");
        assert!(
            headline.starts_with("<svg ")
                && headline.contains("xmlns=\"http://www.w3.org/2000/svg\"")
        );
        let vb: Vec<String> = attr(headline, "viewBox")
            .expect("viewBox")
            .split_whitespace()
            .map(number)
            .collect();
        assert_eq!(&vb[..2], ["0.0_f32", "0.0_f32"]);
        assert_eq!(vb.len(), 4);
        output.push_str(&format!(
            "pub const {}_VIEW: (f32,f32) = ({},{});\n",
            file.to_uppercase(),
            vb[2],
            vb[3]
        ));
        for &id in *ids {
            let mut named = svg
                .lines()
                .map(str::trim)
                .filter(|line| attr(line, "id") == Some(id));
            let tag = named
                .next()
                .unwrap_or_else(|| panic!("{path}: missing geometry id {id}"));
            assert!(named.next().is_none(), "{path}: duplicate geometry id {id}");
            assert!(
                attr(tag, "transform").is_none(),
                "{path}: bake transforms into geometry before editing"
            );
            let field = |key| {
                number(attr(tag, key).unwrap_or_else(|| panic!("{path}: missing {key} on {id}")))
            };
            let expr = if tag.starts_with("<path ") {
                draw_path(attr(tag, "d").expect("path data"))
            } else if tag.starts_with("<rect ") {
                format!(
                    "super::svg_rect({},{},{},{},{})",
                    field("x"),
                    field("y"),
                    field("width"),
                    field("height"),
                    field("rx")
                )
            } else if tag.starts_with("<circle ") {
                let (x, y, r) = (field("cx"), field("cy"), field("r"));
                format!(
                    "tiny_skia::Rect::from_xywh({x}-{r},{y}-{r},2.0*{r},2.0*{r}).and_then(tiny_skia::PathBuilder::from_oval)"
                )
            } else {
                panic!("{path}: unsupported geometry id {id}");
            };
            let name = format!("{file}_{}", id.replace('-', "_"));
            output.push_str(&format!(
                "pub fn {name}() -> Option<tiny_skia::Path> {{ {expr} }}\n"
            ));
            if let Some(sw) = attr(tag, "stroke-width") {
                output.push_str(&format!(
                    "pub const {}_STROKE: f32 = {};\n",
                    name.to_uppercase(),
                    number(sw)
                ));
            }
            if file == &"battery" && id == "body" {
                output.push_str(&format!(
                    "pub const BATTERY_FILL: (f32,f32,f32,f32) = ({},{},{},{});\n",
                    field("x"),
                    field("y"),
                    field("width"),
                    field("height")
                ));
            }
        }
    }
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build output"));
    fs::write(out_dir.join("menubar_svg.rs"), output).expect("write generated SVG geometry");
}
