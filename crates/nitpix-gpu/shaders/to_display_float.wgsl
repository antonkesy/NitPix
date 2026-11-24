// Float RGBA planes (Rgba16F, Rgba32F) -> display RGBA8, clamped to [0, 1].
// CPU reference: src/display/reference.rs.

@group(0) @binding(0) var plane0: texture_2d<f32>;
@group(0) @binding(1) var out_tex: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_tex);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let xy = vec2<i32>(id.xy);
    textureStore(out_tex, xy, clamp(textureLoad(plane0, xy, 0), vec4<f32>(0.0), vec4<f32>(1.0)));
}
