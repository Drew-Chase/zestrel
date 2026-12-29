// Draws a decoded video: BT.709, from 16 to 235.

@group(0) @binding(0) var brightness: texture_2d<f32>;
@group(0) @binding(1) var colors: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;
// The visible size. The rest of the picture only fills up the encoder's blocks.
@group(0) @binding(3) var<uniform> shown: vec4<f32>;

struct Corner {
    @builtin(position) position: vec4<f32>,
    @location(0) place: vec2<f32>,
}

// One triangle that is larger than the target.
@vertex
fn corner(@builtin(vertex_index) index: u32) -> Corner {
    let place = vec2(f32((index << 1u) & 2u), f32(index & 2u));
    return Corner(vec4(place.x * 2.0 - 1.0, 1.0 - place.y * 2.0, 0.0, 1.0), place);
}

@fragment
fn pixel(corner: Corner) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(brightness));
    let place = corner.place * shown.xy;
    // Without the pixels beyond the edge.
    let light_place = clamp(place, vec2(0.5), shown.xy - 0.5) / size;
    let color_place = clamp(place, vec2(1.0), shown.xy - 1.0) / size;
    let light = (textureSampleLevel(brightness, smooth_sampler, light_place, 0.0).r * 255.0 - 16.0) / 219.0;
    let color = (textureSampleLevel(colors, smooth_sampler, color_place, 0.0).rg * 255.0 - 128.0) / 224.0;
    return vec4(
        light + 1.5748 * color.g,
        light - 0.187324 * color.r - 0.468124 * color.g,
        light + 1.8556 * color.r,
        1.0,
    );
}
