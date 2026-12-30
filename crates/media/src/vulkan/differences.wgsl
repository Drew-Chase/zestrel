// Finds the tiles of a picture that differ from the picture before, for systems that don't tell what changed.

@group(0) @binding(0) var before: texture_2d<f32>;
@group(0) @binding(1) var now: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> tiles: array<atomic<u32>>;

// Must be the same as in differences.rs.
const TILE = 32u;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(now);
    if any(id.xy >= size) {
        return;
    }
    if any(textureLoad(before, id.xy, 0).rgb != textureLoad(now, id.xy, 0).rgb) {
        let across = (size.x + TILE - 1u) / TILE;
        atomicStore(&tiles[id.y / TILE * across + id.x / TILE], 1u);
    }
}
