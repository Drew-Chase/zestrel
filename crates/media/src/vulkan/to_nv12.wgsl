// Turns a picture into NV12: brightness for every pixel, then color for every block of four. BT.709, from 16 to 235.
// Also scales, when the sizes differ.

struct Size {
    width: u32,
    height: u32,
    // How many quarters the monitor is turned, clockwise.
    turns: u32,
    // The part that is shown. The rest only fills up the encoder's blocks and repeats the edge.
    shown_width: u32,
    shown_height: u32,
    // How bright ordinary white is in a picture from an HDR monitor, which counts light. 0 for all others.
    white: f32,
}

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var smooth_sampler: sampler;
@group(0) @binding(2) var<storage, read_write> planes: array<u32>;
@group(0) @binding(3) var<uniform> size: Size;

fn color_at(x: f32, y: f32) -> vec3<f32> {
    var place = min(vec2(x / f32(size.shown_width), y / f32(size.shown_height)), vec2(1.0));
    switch size.turns {
        case 1u: { place = vec2(place.y, 1.0 - place.x); }
        case 2u: { place = vec2(1.0) - place; }
        case 3u: { place = vec2(1.0 - place.y, place.x); }
        default: {}
    }
    let color = textureSampleLevel(picture, smooth_sampler, place, 0.0).rgb;
    if size.white == 0.0 {
        return color;
    }
    // What is brighter than white becomes white.
    let light = clamp(color / size.white, vec3(0.0), vec3(1.0));
    let bright = 1.055 * pow(light, vec3(1.0 / 2.4)) - 0.055;
    return select(bright, light * 12.92, light <= vec3(0.0031308));
}

fn brightness(color: vec3<f32>) -> u32 {
    return u32(16.5 + 219.0 * dot(color, vec3(0.2126, 0.7152, 0.0722)));
}

// Each run writes a block of 4 by 2 pixels: two words of brightness and one of color.
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = id.x * 4u;
    let y = id.y * 2u;
    if x >= size.width || y >= size.height {
        return;
    }
    let row = size.width / 4u;
    for (var line = 0u; line < 2u; line++) {
        var word = 0u;
        for (var column = 0u; column < 4u; column++) {
            let color = color_at(f32(x + column) + 0.5, f32(y + line) + 0.5);
            word |= brightness(color) << (8u * column);
        }
        planes[(y + line) * row + id.x] = word;
    }
    var word = 0u;
    for (var pair = 0u; pair < 2u; pair++) {
        // Between the four pixels, so the sampler averages them.
        let color = color_at(f32(x + pair * 2u) + 1.0, f32(y) + 1.0);
        let blue = u32(128.5 + 224.0 * dot(color, vec3(-0.114572, -0.385428, 0.5)));
        let red = u32(128.5 + 224.0 * dot(color, vec3(0.5, -0.454153, -0.045847)));
        word |= (blue | (red << 8u)) << (16u * pair);
    }
    planes[size.height * row + id.y * row + id.x] = word;
}
