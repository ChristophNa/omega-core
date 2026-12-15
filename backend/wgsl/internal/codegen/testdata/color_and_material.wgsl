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

fn gsl_remap(p: vec3<f32>, color_red: vec3<f32>) -> vec3<f32> {
  return color_red;
}

fn gsl_remap_2(p: vec3<f32>, color_red: vec3<f32>) -> vec3<f32> {
  return vec3<f32>(0.9593, 0.8952, 0.6822);
}

fn gsl_remap_3(p: vec3<f32>, color_red: vec3<f32>) -> f32 {
  let box = builtin_sphere(p - vec3<f32>(1.5, 0.0, 0.0), 1.0);
  return box;
}

fn gsl_remap_4(p: vec3<f32>, color_red: vec3<f32>) -> f32 {
  let ball = length(p) - 1.0;
  return ball;
}

fn gsl_remap_5(p: vec3<f32>, color_red: vec3<f32>) -> vec4<f32> {
  return vec4<f32>(0.5, 0.0, 1.5, 0.0);
}

fn gsl_remap_6(p: vec3<f32>, color_red: vec3<f32>) -> vec4<f32> {
  return vec4<f32>(0.3, 1.0, 1.5, 0.0);
}

fn gsl_remap_7(p: vec3<f32>, color_red: vec3<f32>) -> vec4<f32> {
  return vec4<f32>(1.0, 0.0, 0.0, 2.0);
}

fn gsl_remap_8(p: vec3<f32>, color_red: vec3<f32>) -> vec4<f32> {
  return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}

fn sdShape(p: vec3<f32>, time: f32) -> gsl_shape {
  let ball = length(p) - 1.0;
  let box = builtin_sphere(p - vec3<f32>(1.5, 0.0, 0.0), 1.0);
  let gsl_s1 = gsl_shape(builtin_unionExponential(vec2<f32>(ball, box), 0.5), 1u);
  return gsl_s1;
}

fn gsl_colorField(p: vec3<f32>, time: f32, gsl_colorIdx: u32) -> vec4<f32> {
  if (gsl_colorIdx == 1u) {
    let color_red = vec3<f32>(1.0, 0.0, 0.0);
    let ball = length(p) - 1.0;
    let box = builtin_sphere(p - vec3<f32>(1.5, 0.0, 0.0), 1.0);
    let gsl_tmp_1 = select(-0.0, -1.0, -ball > -box);
    let gsl_tmp_2 = exp((-ball - max(-ball, -box)) / 0.25);
    let gsl_tmp_3 = exp((-box - max(-ball, -box)) / 0.25);
    let gsl_tmp_4 = -(gsl_tmp_1 + 0.25 * (gsl_tmp_2 * (-1.0 - gsl_tmp_1) * 0.25 / 0.0625 + gsl_tmp_3 * (-0.0 - gsl_tmp_1) * 0.25 / 0.0625) / (0.0 + gsl_tmp_2 + gsl_tmp_3));
    let gsl_tmp_5 = select(-1.0, -0.0, -ball > -box);
    let gsl_tmp_6 = exp((-ball - max(-ball, -box)) / 0.25);
    let gsl_tmp_7 = exp((-box - max(-ball, -box)) / 0.25);
    let gsl_tmp_8 = -(gsl_tmp_5 + 0.25 * (gsl_tmp_6 * (-0.0 - gsl_tmp_5) * 0.25 / 0.0625 + gsl_tmp_7 * (-1.0 - gsl_tmp_5) * 0.25 / 0.0625) / (0.0 + gsl_tmp_6 + gsl_tmp_7));
    return vec4<f32>(clamp((gsl_remap(p, color_red) * gsl_tmp_4 + gsl_remap_2(p, color_red) * gsl_tmp_8 + select(gsl_remap(p, color_red), gsl_remap_2(p, color_red), gsl_remap_3(p, color_red) < gsl_remap_4(p, color_red)) * max(1.0 - (gsl_tmp_4 + gsl_tmp_8), 0.0)) / max(gsl_tmp_4 + gsl_tmp_8, 1.0), vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)), 1.0);
  }
  return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}
fn gsl_materialField(p: vec3<f32>, time: f32, gsl_materialIdx: u32) -> gsl_material {
  if (gsl_materialIdx == 1u) {
    let color_red = vec3<f32>(1.0, 0.0, 0.0);
    let ball = length(p) - 1.0;
    let box = builtin_sphere(p - vec3<f32>(1.5, 0.0, 0.0), 1.0);
    let gsl_tmp_9 = select(-0.0, -1.0, -ball > -box);
    let gsl_tmp_10 = exp((-ball - max(-ball, -box)) / 0.25);
    let gsl_tmp_11 = exp((-box - max(-ball, -box)) / 0.25);
    let gsl_tmp_12 = -(gsl_tmp_9 + 0.25 * (gsl_tmp_10 * (-1.0 - gsl_tmp_9) * 0.25 / 0.0625 + gsl_tmp_11 * (-0.0 - gsl_tmp_9) * 0.25 / 0.0625) / (0.0 + gsl_tmp_10 + gsl_tmp_11));
    let gsl_tmp_13 = select(-1.0, -0.0, -ball > -box);
    let gsl_tmp_14 = exp((-ball - max(-ball, -box)) / 0.25);
    let gsl_tmp_15 = exp((-box - max(-ball, -box)) / 0.25);
    let gsl_tmp_16 = -(gsl_tmp_13 + 0.25 * (gsl_tmp_14 * (-0.0 - gsl_tmp_13) * 0.25 / 0.0625 + gsl_tmp_15 * (-1.0 - gsl_tmp_13) * 0.25 / 0.0625) / (0.0 + gsl_tmp_14 + gsl_tmp_15));
    let gsl_m = mat4x4<f32>(clamp((gsl_remap_5(p, color_red) * gsl_tmp_12 + gsl_remap_6(p, color_red) * gsl_tmp_16 + select(gsl_remap_5(p, color_red), gsl_remap_6(p, color_red), gsl_remap_3(p, color_red) < gsl_remap_4(p, color_red)) * max(1.0 - (gsl_tmp_12 + gsl_tmp_16), 0.0)) / max(gsl_tmp_12 + gsl_tmp_16, 1.0), vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(1.0, 1.0, 10000.0, 10000.0)), clamp((gsl_remap_7(p, color_red) * gsl_tmp_12 + gsl_remap_8(p, color_red) * gsl_tmp_16 + select(gsl_remap_7(p, color_red), gsl_remap_8(p, color_red), gsl_remap_3(p, color_red) < gsl_remap_4(p, color_red)) * max(1.0 - (gsl_tmp_12 + gsl_tmp_16), 0.0)) / max(gsl_tmp_12 + gsl_tmp_16, 1.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(1.0, 1.0, 1.0, 10000.0)), clamp((gsl_remap_8(p, color_red) * gsl_tmp_12 + gsl_remap_8(p, color_red) * gsl_tmp_16 + select(gsl_remap_8(p, color_red), gsl_remap_8(p, color_red), gsl_remap_3(p, color_red) < gsl_remap_4(p, color_red)) * max(1.0 - (gsl_tmp_12 + gsl_tmp_16), 0.0)) / max(gsl_tmp_12 + gsl_tmp_16, 1.0), vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0)), vec4<f32>(0.0, 0.0, 0.0, 0.0)); return gsl_material(gsl_m[0], gsl_m[1], gsl_m[2], gsl_m[3], 1.0);
  }
  return gsl_material(vec4<f32>(0.5, 0.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), 0.0);
}
