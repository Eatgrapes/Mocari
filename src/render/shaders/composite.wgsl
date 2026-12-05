struct CompositeParams {
    multiply_opacity: vec4<f32>,
    screen_color_mode: vec4<f32>,
    mask_rect: vec4<f32>,
    mask_alpha: vec4<f32>,
    mask_from_clip: mat4x4<f32>,
};

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(1) @binding(0) var destination_texture: texture_2d<f32>;
@group(2) @binding(0) var mask_texture: texture_2d<f32>;
@group(2) @binding(1) var mask_sampler: sampler;
@group(3) @binding(0) var<uniform> params: CompositeParams;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn luma(rgb: vec3<f32>) -> f32 { return dot(rgb, vec3<f32>(0.3, 0.59, 0.11)); }

fn set_luma(rgb: vec3<f32>, value: f32) -> vec3<f32> {
    var color = rgb + vec3<f32>(value - luma(rgb));
    let low = min(color.r, min(color.g, color.b));
    let high = max(color.r, max(color.g, color.b));
    if low < 0.0 { color = vec3<f32>(value) + (color - vec3<f32>(value)) * value / (value - low); }
    if high > 1.0 { color = vec3<f32>(value) + (color - vec3<f32>(value)) * (1.0 - value) / (high - value); }
    return color;
}

fn channel_blend(source: f32, destination: f32, mode: u32) -> f32 {
    switch mode {
        case 7u: {
            if destination >= 1.0 { return 1.0; }
            if source <= 0.0 { return 0.0; }
            return 1.0 - min(1.0, (1.0 - destination) / source);
        }
        case 11u: {
            if destination <= 0.0 { return 0.0; }
            if source >= 1.0 { return 1.0; }
            return min(1.0, destination / (1.0 - source));
        }
        case 12u: {
            return select(1.0 - 2.0 * (1.0 - source) * (1.0 - destination), 2.0 * source * destination, destination < 0.5);
        }
        case 13u: {
            if source <= 0.5 { return destination - (1.0 - 2.0 * source) * destination * (1.0 - destination); }
            let curve = select(sqrt(max(destination, 0.0)), ((16.0 * destination - 12.0) * destination + 4.0) * destination, destination <= 0.25);
            return destination + (2.0 * source - 1.0) * (curve - destination);
        }
        case 14u: {
            return select(1.0 - 2.0 * (1.0 - source) * (1.0 - destination), 2.0 * source * destination, source < 0.5);
        }
        default: { return source; }
    }
}

fn color_blend(source: vec3<f32>, destination: vec3<f32>, mode: u32) -> vec3<f32> {
    switch mode {
        case 3u: { return min(source + destination, vec3<f32>(1.0)); }
        case 1u, 4u: { return source + destination; }
        case 5u: { return min(source, destination); }
        case 2u, 6u: { return source * destination; }
        case 8u: { return max(source + destination - vec3<f32>(1.0), vec3<f32>(0.0)); }
        case 9u: { return max(source, destination); }
        case 10u: { return source + destination - source * destination; }
        case 15u: { return clamp(2.0 * source + destination - vec3<f32>(1.0), vec3<f32>(0.0), vec3<f32>(1.0)); }
        case 16u: {
            let low = min(source.r, min(source.g, source.b));
            let range = max(source.r, max(source.g, source.b)) - low;
            let saturation = max(destination.r, max(destination.g, destination.b)) - min(destination.r, min(destination.g, destination.b));
            let color = (source - vec3<f32>(low)) * saturation / max(range, 0.000001);
            return set_luma(color, luma(destination));
        }
        case 17u: { return set_luma(source, luma(destination)); }
        default: {
            return vec3<f32>(channel_blend(source.r, destination.r, mode), channel_blend(source.g, destination.g, mode), channel_blend(source.b, destination.b, mode));
        }
    }
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let sampled = textureLoad(source_texture, pixel, 0);
    let destination = textureLoad(destination_texture, pixel, 0);
    var source_rgb = sampled.rgb / max(sampled.a, 0.000001);
    source_rgb *= params.multiply_opacity.rgb;
    source_rgb += params.screen_color_mode.rgb - source_rgb * params.screen_color_mode.rgb;
    var source_alpha = sampled.a * params.multiply_opacity.a;
    if params.mask_alpha.z > 0.5 {
        let uv = position.xy / vec2<f32>(textureDimensions(source_texture));
        let projected = params.mask_from_clip * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
        let mask = textureSampleLevel(mask_texture, mask_sampler, projected.xy / projected.w, 0.0);
        let coverage = mask[u32(params.mask_alpha.x)];
        source_alpha *= select(coverage, 1.0 - coverage, params.mask_alpha.y > 0.5);
    }
    let color_mode = u32(params.screen_color_mode.a);
    let alpha_mode = u32(params.mask_alpha.w);
    if color_mode == 1u && alpha_mode == 0u { return vec4<f32>(source_rgb * source_alpha + destination.rgb, destination.a); }
    if color_mode == 2u && alpha_mode == 0u { return vec4<f32>(destination.rgb * (source_rgb * source_alpha + vec3<f32>(1.0 - source_alpha)), destination.a); }
    let destination_rgb = destination.rgb / max(destination.a, 0.000001);
    var overlap = source_alpha * destination.a;
    var source_only = source_alpha * (1.0 - destination.a);
    var destination_only = destination.a * (1.0 - source_alpha);
    switch alpha_mode {
        case 1u: { source_only = 0.0; }
        case 2u: { overlap = 0.0; source_only = 0.0; }
        case 3u: {
            overlap = min(source_alpha, destination.a);
            source_only = max(source_alpha - destination.a, 0.0);
            destination_only = max(destination.a - source_alpha, 0.0);
        }
        case 4u: {
            overlap = max(source_alpha + destination.a - 1.0, 0.0);
            source_only = min(source_alpha, 1.0 - destination.a);
            destination_only = min(destination.a, 1.0 - source_alpha);
        }
        default: {}
    }
    let rgb = color_blend(source_rgb, destination_rgb, color_mode) * overlap + source_rgb * source_only + destination_rgb * destination_only;
    return vec4<f32>(rgb, overlap + source_only + destination_only);
}

@fragment
fn fs_present(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(source_texture, vec2<i32>(position.xy), 0);
}
