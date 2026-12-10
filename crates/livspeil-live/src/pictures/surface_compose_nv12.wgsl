// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

struct Params {
    rect: vec4<f32>,
    uv: vec4<f32>,
    opaque: vec4<f32>,
}

@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var sampler_: sampler;
@group(0) @binding(3) var<uniform> params: Params;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) tex_coord: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    let vertices = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let uv = vertices[index];
    let position = params.rect.xy + uv * params.rect.zw;
    var output: VertexOutput;
    output.position = vec4<f32>(position.x * 2.0 - 1.0, 1.0 - position.y * 2.0, 0.0, 1.0);
    output.tex_coord = params.uv.xy + uv * params.uv.zw;
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let y = (textureSample(luma, sampler_, input.tex_coord).r * 255.0 - 16.0) / 219.0;
    let uv = textureSample(chroma, sampler_, input.tex_coord).rg - vec2<f32>(0.5, 0.5);
    let rgb = clamp(
        vec3<f32>(
            y + 1.4020 * uv.y,
            y - 0.3441 * uv.x - 0.7141 * uv.y,
            y + 1.7720 * uv.x,
        ),
        vec3<f32>(0.0, 0.0, 0.0),
        vec3<f32>(1.0, 1.0, 1.0),
    );
    return vec4<f32>(rgb, 1.0);
}
