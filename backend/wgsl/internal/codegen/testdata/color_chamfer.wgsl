fn builtin_intersectChamfer(a: f32, b: f32, offset: f32) -> f32 {
  let face = max(a, b);
  let edge = (a + b + offset) / 1.4142135;
  return max(face, edge);
}

fn builtin_unionChamfer(a: f32, b: f32, offset: f32) -> f32 {
  return -builtin_intersectChamfer(-a, -b, offset);
}

fn gsl_remap(p: vec3<f32>) -> vec3<f32> {
  return vec3<f32>(1.0, 0.0, 0.0);
}

fn gsl_remap_2(p: vec3<f32>) -> vec3<f32> {
  return vec3<f32>(0.0, 0.0, 1.0);
}

fn gsl_remap_3(p: vec3<f32>) -> f32 {
  let box = length(p - vec3<f32>(1.4, 0.0, 0.0)) - 1.0;
  return box;
}

fn gsl_remap_4(p: vec3<f32>) -> f32 {
  let ball = length(p) - 1.0;
  return ball;
}

fn sdShape(p: vec3<f32>, time: f32) -> gsl_shape {
  let ball = length(p) - 1.0;
  let box = length(p - vec3<f32>(1.4, 0.0, 0.0)) - 1.0;
  let gsl_s1 = gsl_shape(builtin_unionChamfer(ball, box, 0.5), 1u);
  return gsl_s1;
}

fn gsl_colorField(p: vec3<f32>, time: f32, gsl_colorIdx: u32) -> vec4<f32> {
  if (gsl_colorIdx == 1u) {
    let ball = length(p) - 1.0;
    let box = length(p - vec3<f32>(1.4, 0.0, 0.0)) - 1.0;
    let gsl_tmp_1 = -select((-1.4142135 - (-ball + -box + 0.5) * 0.0) / 2.0, select(-0.0, -1.0, -ball > -box), max(-ball, -box) > (-ball + -box + 0.5) / 1.4142135);
    let gsl_tmp_2 = -select((-1.4142135 - (-ball + -box + 0.5) * 0.0) / 2.0, select(-1.0, -0.0, -ball > -box), max(-ball, -box) > (-ball + -box + 0.5) / 1.4142135);
    return vec4<f32>(clamp((gsl_remap(p) * gsl_tmp_1 + gsl_remap_2(p) * gsl_tmp_2 + select(gsl_remap(p), gsl_remap_2(p), gsl_remap_3(p) < gsl_remap_4(p)) * max(1.0 - (gsl_tmp_1 + gsl_tmp_2), 0.0)) / max(gsl_tmp_1 + gsl_tmp_2, 1.0), vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)), 1.0);
  }
  return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}
