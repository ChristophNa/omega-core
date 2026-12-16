fn builtin_sphere(p: vec3<f32>, radius: f32) -> f32 {
  return length(p) - radius;
}

fn builtin_intersectSharp(fields: vec2<f32>) -> f32 {
  return max(fields.x, fields.y);
}

fn builtin_intersectExponential(fields: vec2<f32>, width: f32) -> f32 {
  let peak = builtin_intersectSharp(fields);
  let scale = width / 2.0;
  let total = 0.0 + exp((fields.x - peak) / scale) + exp((fields.y - peak) / scale);
  return peak + scale * log(total);
}

fn builtin_unionExponential(fields: vec2<f32>, width: f32) -> f32 {
  let negated = vec2<f32>(-fields.x, -fields.y);
  return -builtin_intersectExponential(negated, width);
}

fn gsl_remap(p: vec3<f32>, material_chrome: mat4x4<f32>) -> vec4<f32> {
  return material_chrome[0];
}

fn gsl_remap_2(p: vec3<f32>, material_chrome: mat4x4<f32>, material_plastic: mat4x4<f32>) -> vec4<f32> {
  return vec4<f32>(0.2, 0.0, 1.46, 0.0);
}

fn gsl_remap_3(p: vec3<f32>, material_chrome: mat4x4<f32>, material_plastic: mat4x4<f32>) -> f32 {
  let box = builtin_sphere(p - vec3<f32>(1.5, 0.0, 0.0), 1.0);
  return box;
}

fn gsl_remap_4(p: vec3<f32>, material_chrome: mat4x4<f32>, material_plastic: mat4x4<f32>) -> f32 {
  let ball = length(p) - 1.0;
  return ball;
}

fn gsl_remap_5(p: vec3<f32>, material_chrome: mat4x4<f32>, material_plastic: mat4x4<f32>) -> vec4<f32> {
  return material_chrome[0];
}

fn gsl_remap_6(p: vec3<f32>, material_chrome: mat4x4<f32>, material_plastic: mat4x4<f32>) -> vec4<f32> {
  return material_chrome[1];
}

fn gsl_remap_7(p: vec3<f32>, material_chrome: mat4x4<f32>, material_plastic: mat4x4<f32>) -> vec4<f32> {
  return material_plastic[1];
}

fn gsl_remap_8(p: vec3<f32>, material_chrome: mat4x4<f32>, material_plastic: mat4x4<f32>) -> vec4<f32> {
  return material_chrome[2];
}

fn gsl_remap_9(p: vec3<f32>, material_chrome: mat4x4<f32>, material_plastic: mat4x4<f32>) -> vec4<f32> {
  return material_plastic[2];
}

fn sdShape(p: vec3<f32>, time: f32) -> gsl_shape {
  let ball = length(p) - 1.0;
  let box = builtin_sphere(p - vec3<f32>(1.5, 0.0, 0.0), 1.0);
  let gsl_s1 = gsl_shape(builtin_unionExponential(vec2<f32>(ball, box), 0.5), 1u);
  return gsl_s1;
}

fn gsl_materialField(p: vec3<f32>, time: f32, gsl_materialIdx: u32) -> gsl_material {
  if (gsl_materialIdx == 1u) {
    let material_chrome = mat4x4<f32>(vec4<f32>(0.04, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0));
    let ball = length(p) - 1.0;
    let box = builtin_sphere(p - vec3<f32>(1.5, 0.0, 0.0), 1.0);
    let gsl_tmp_1 = select(-0.0, -1.0, -ball > -box);
    let gsl_tmp_2 = exp((-ball - max(-ball, -box)) / 0.25);
    let gsl_tmp_3 = exp((-box - max(-ball, -box)) / 0.25);
    let gsl_tmp_4 = -(gsl_tmp_1 + 0.25 * (gsl_tmp_2 * (-1.0 - gsl_tmp_1) * 0.25 / 0.0625 + gsl_tmp_3 * (-0.0 - gsl_tmp_1) * 0.25 / 0.0625) / (0.0 + gsl_tmp_2 + gsl_tmp_3));
    let material_plastic = mat4x4<f32>(vec4<f32>(0.35, 0.0, 1.46, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0));
    let gsl_tmp_5 = select(-1.0, -0.0, -ball > -box);
    let gsl_tmp_6 = exp((-ball - max(-ball, -box)) / 0.25);
    let gsl_tmp_7 = exp((-box - max(-ball, -box)) / 0.25);
    let gsl_tmp_8 = -(gsl_tmp_5 + 0.25 * (gsl_tmp_6 * (-0.0 - gsl_tmp_5) * 0.25 / 0.0625 + gsl_tmp_7 * (-1.0 - gsl_tmp_5) * 0.25 / 0.0625) / (0.0 + gsl_tmp_6 + gsl_tmp_7));
    let gsl_m = mat4x4<f32>(clamp((gsl_remap(p, material_chrome) * gsl_tmp_4 + gsl_remap_2(p, material_chrome, material_plastic) * gsl_tmp_8 + select(gsl_remap_5(p, material_chrome, material_plastic), gsl_remap_2(p, material_chrome, material_plastic), gsl_remap_3(p, material_chrome, material_plastic) < gsl_remap_4(p, material_chrome, material_plastic)) * max(1.0 - (gsl_tmp_4 + gsl_tmp_8), 0.0)) / max(gsl_tmp_4 + gsl_tmp_8, 1.0), vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(1.0, 1.0, 10000.0, 10000.0)), clamp((gsl_remap_6(p, material_chrome, material_plastic) * gsl_tmp_4 + gsl_remap_7(p, material_chrome, material_plastic) * gsl_tmp_8 + select(gsl_remap_6(p, material_chrome, material_plastic), gsl_remap_7(p, material_chrome, material_plastic), gsl_remap_3(p, material_chrome, material_plastic) < gsl_remap_4(p, material_chrome, material_plastic)) * max(1.0 - (gsl_tmp_4 + gsl_tmp_8), 0.0)) / max(gsl_tmp_4 + gsl_tmp_8, 1.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(1.0, 1.0, 1.0, 10000.0)), clamp((gsl_remap_8(p, material_chrome, material_plastic) * gsl_tmp_4 + gsl_remap_9(p, material_chrome, material_plastic) * gsl_tmp_8 + select(gsl_remap_8(p, material_chrome, material_plastic), gsl_remap_9(p, material_chrome, material_plastic), gsl_remap_3(p, material_chrome, material_plastic) < gsl_remap_4(p, material_chrome, material_plastic)) * max(1.0 - (gsl_tmp_4 + gsl_tmp_8), 0.0)) / max(gsl_tmp_4 + gsl_tmp_8, 1.0), vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0)), vec4<f32>(0.0, 0.0, 0.0, 0.0)); return gsl_material(gsl_m[0], gsl_m[1], gsl_m[2], gsl_m[3], 1.0);
  }
  return gsl_material(vec4<f32>(0.5, 0.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), 0.0);
}
