//! Compiles the shaders, so building needs no extra tools.

use std::path::Path;
use std::{env, fs};

use naga::back::spv;
use naga::valid::{Capabilities, ValidationFlags, Validator};

fn main() {
    for name in ["to_nv12", "to_rgb", "differences"] {
        compile(name);
    }
}

fn compile(name: &str) {
    let source = format!("src/vulkan/{name}.wgsl");
    println!("cargo::rerun-if-changed={source}");
    let text = fs::read_to_string(&source).expect("the shader is there");
    let module = naga::front::wgsl::parse_str(&text).unwrap_or_else(|error| panic!("{}", error.emit_to_string(&text)));
    let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    let options = spv::Options {
        lang_version: (1, 3),
        ..Default::default()
    };
    let words = spv::write_vec(&module, &info, &options, None).expect("valid shaders can be written");
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let folder = env::var("OUT_DIR").expect("cargo sets this");
    fs::write(Path::new(&folder).join(format!("{name}.spv")), bytes).expect("the folder is writable");
}
