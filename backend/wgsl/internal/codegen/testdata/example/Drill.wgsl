fn gsl_floored(a: f32, n: f32) -> f32 {
  return a - n * floor(a / n);
}

fn builtin_cone__lift1(p: vec3<f32>, vertex: vec3<f32>, gsl_lift1: vec3<f32>, gsl_lift2: f32, gsl_lift3: f32) -> f32 {
  let offset = p - vertex;
  let along = dot(offset, gsl_lift1);
  let perp = length(offset - gsl_lift1 * along);
  return perp * gsl_lift2 - along * gsl_lift3;
}

fn builtin_cylinder__lift1(p: vec3<f32>, origin: vec3<f32>, radius: f32, gsl_lift1: vec3<f32>) -> f32 {
  return builtin_axis__lift1(p, origin, gsl_lift1) - radius;
}

fn builtin_cylinderZ__lift1(p: vec3<f32>, origin: vec3<f32>, radius: f32, gsl_lift1: vec3<f32>) -> f32 {
  return builtin_cylinder__lift1(p, origin, radius, gsl_lift1);
}

fn builtin_intersectSharp(fields: vec3<f32>) -> f32 {
  return max(max(fields.x, fields.y), fields.z);
}

fn builtin_intersectRound(fields: vec3<f32>, radius: f32) -> f32 {
  let sharp = builtin_intersectSharp(fields);
  let sumOfSquares = 0.0 + max(fields.x + radius, 0.0) * max(fields.x + radius, 0.0) + max(fields.y + radius, 0.0) * max(fields.y + radius, 0.0) + max(fields.z + radius, 0.0) * max(fields.z + radius, 0.0);
  return min(sharp, 0.000000000000000000000000000001 - radius) + sqrt(max(sumOfSquares, 0.000000000000000000000000000001));
}

fn builtin_gcl_closure_intersectRound(fields: vec3<f32>) -> f32 {
  return builtin_intersectRound(fields, 0.0);
}

fn builtin_gcl_closure_boxCentered__lift1(p: vec3<f32>, center: vec3<f32>, gsl_lift1: vec3<f32>) -> f32 {
  let d = abs(p - center) - gsl_lift1;
  let solid = builtin_gcl_closure_intersectRound(vec3<f32>(d.x, d.y, d.z));
  return solid;
}

fn builtin_boxCentered__lift1(p: vec3<f32>, center: vec3<f32>, gsl_lift1: vec3<f32>) -> f32 {
  return builtin_gcl_closure_boxCentered__lift1(p, center, gsl_lift1);
}

fn gsl_remap(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let gsl_featureSize = 12.148094;
  let gsl_featureW = gsl_featureWeight(gsl_featureSize);
  var gsl_feature = 100000.0;
  if (gsl_featureW > 0.0) {
    let holeDia = gsl_param_17_29;
    let gsl_tmp_41 = min(min(min(min(min(100000.0, max(builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, -8.6), vec3<f32>(0.0, 0.0, 1.0), 0.70710677, 0.70710677), builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 8.6)), max(builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 8.0, -5.0 - p.z)), max(max(builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 8.7, -5.0 - p.z), p.z - -4.0)), max(max(builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, -5.0 - (holeDia + 1.0) / 2.0 / 1.0), vec3<f32>(0.0, 0.0, 1.0), 0.70710677, 0.70710677), builtin_cylinderZ__lift1(p, vector_zero, (holeDia + 1.0) / 2.0, vec3<f32>(0.0, 0.0, 1.0))), p.z - -5.0)), drill_gcl_closure_thru__lift1(p, vector_zero, holeDia, vec3<f32>(0.0, 0.0, 1.0)));
    gsl_feature = gsl_tmp_41 + (1.0 - gsl_featureW) * 0.5 * gsl_featureSize;
  }
  return max(builtin_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, -7.0), vec3<f32>(12.0, 12.0, 7.0)), -gsl_feature);
}

fn gsl_remap_2(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let gsl_featureSize = 12.006673;
  let gsl_featureW = gsl_featureWeight(gsl_featureSize);
  var gsl_feature = 100000.0;
  if (gsl_featureW > 0.0) {
    let holeDia = gsl_param_17_29;
    let gsl_tmp_42 = min(min(100000.0, max(builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, -8.5), vec3<f32>(0.0, 0.0, 1.0), 0.70710677, 0.70710677), builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 8.5)), drill_gcl_closure_thru__lift1(p, vector_zero, holeDia, vec3<f32>(0.0, 0.0, 1.0)));
    gsl_feature = gsl_tmp_42 + (1.0 - gsl_featureW) * 0.5 * gsl_featureSize;
  }
  return max(builtin_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, -7.0), vec3<f32>(12.0, 12.0, 7.0)), -gsl_feature);
}

fn gsl_remap_3(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let gsl_featureSize = 7.3397684;
  let gsl_featureW = gsl_featureWeight(gsl_featureSize);
  var gsl_feature = 100000.0;
  if (gsl_featureW > 0.0) {
    let gsl_tmp_47 = min(min(min(100000.0, max(builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, -5.2), vec3<f32>(0.0, 0.0, 1.0), 0.70710677, 0.70710677), builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 5.2)), max(builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 3.3234177, -10.0 - p.z)), max(builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 3.4, builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, -14.042926), vec3<f32>(0.0, 0.0, 1.0), 0.5150381, 0.8571673)));
    gsl_feature = gsl_tmp_47 + (1.0 - gsl_featureW) * 0.5 * gsl_featureSize;
  }
  let tappedTile = max(builtin_gcl_closure_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, -7.0), vec3<f32>(12.0, 12.0, 7.0)), -gsl_feature);
  return tappedTile;
}

fn gsl_remap_4(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let gsl_featureSize = 11.98;
  let gsl_featureW = gsl_featureWeight(gsl_featureSize);
  var gsl_feature = 100000.0;
  if (gsl_featureW > 0.0) {
    let holeDia = gsl_param_17_29;
    let gsl_tmp_52 = min(min(min(100000.0, max(builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, -7.5), vec3<f32>(0.0, 0.0, 1.0), 0.70710677, 0.70710677), builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 7.5)), drill_prismVoid(p, 0.0, max(max(abs(p.x) - 6.0, abs(0.5 * p.x + 0.8660254 * p.y) - 6.0), abs(0.5 * p.x - 0.8660254 * p.y) - 6.0), 6.0)), drill_gcl_closure_thru__lift1(p, vector_zero, holeDia, vec3<f32>(0.0, 0.0, 1.0)));
    gsl_feature = gsl_tmp_52 + (1.0 - gsl_featureW) * 0.5 * gsl_featureSize;
  }
  return max(builtin_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, -7.0), vec3<f32>(12.0, 12.0, 7.0)), -gsl_feature);
}

fn gsl_remap_5(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let gsl_featureSize = 10.59246;
  let gsl_featureW = gsl_featureWeight(gsl_featureSize);
  var gsl_feature = 100000.0;
  if (gsl_featureW > 0.0) {
    let gsl_tmp_53 = min(min(100000.0, max(builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, -7.5), vec3<f32>(0.0, 0.0, 1.0), 0.70710677, 0.70710677), builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 7.5)), max(builtin_axis__lift1(p, vector_zero, vec3<f32>(0.0, 0.0, 1.0)) - 6.0, p.x - 3.6));
    gsl_feature = gsl_tmp_53 + (1.0 - gsl_featureW) * 0.5 * gsl_featureSize;
  }
  return max(builtin_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, -7.0), vec3<f32>(12.0, 12.0, 7.0)), -gsl_feature);
}

fn gsl_remap_6(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let holeDia = gsl_param_17_29;
  return max(abs(p.y) - 1.3, length(p.xy) - (holeDia + 3.6) / 2.0);
}

fn gsl_remap_7(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let gsl_featureSize = 9.178246;
  let gsl_featureW = gsl_featureWeight(gsl_featureSize);
  var gsl_feature = 100000.0;
  if (gsl_featureW > 0.0) {
    let holeDia = gsl_param_17_29;
    let gsl_tmp_68 = length(p.xy);
    let gsl_tmp_69 = gsl_floored((atan2(p.y, p.x) + 0.5235988), 1.0471976) - 0.5235988;
    let gsl_tmp_54 = min(min(min(100000.0, max(builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, 0.0 - (holeDia + 3.0 + 1.0) / 2.0 / 1.0), vec3<f32>(0.0, 0.0, 1.0), 0.70710677, 0.70710677), builtin_cylinderZ__lift1(p, vector_zero, (holeDia + 3.0 + 1.0) / 2.0, vec3<f32>(0.0, 0.0, 1.0)))), drill_gcl_closure_thru__lift1(p, vector_zero, holeDia, vec3<f32>(0.0, 0.0, 1.0))), gsl_remap_6(vec3<f32>(gsl_tmp_68 * cos(gsl_tmp_69), gsl_tmp_68 * sin(gsl_tmp_69), p.z), gsl_param_17_29, vector_zero));
    gsl_feature = gsl_tmp_54 + (1.0 - gsl_featureW) * 0.5 * gsl_featureSize;
  }
  return max(builtin_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, -7.0), vec3<f32>(12.0, 12.0, 7.0)), -gsl_feature);
}

fn gsl_remap_8(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let gsl_featureSize = 9.178246;
  let gsl_featureW = gsl_featureWeight(gsl_featureSize);
  var gsl_feature = 100000.0;
  if (gsl_featureW > 0.0) {
    let holeDia = gsl_param_17_29;
    let gsl_tmp_55 = min(min(min(100000.0, max(builtin_cone__lift1(p, vec3<f32>(0.0, 0.0, 0.0 - (holeDia + 3.0 + 1.0) / 2.0 / 1.0), vec3<f32>(0.0, 0.0, 1.0), 0.70710677, 0.70710677), builtin_cylinderZ__lift1(p, vector_zero, (holeDia + 3.0 + 1.0) / 2.0, vec3<f32>(0.0, 0.0, 1.0)))), drill_gcl_closure_thru__lift1(p, vector_zero, holeDia, vec3<f32>(0.0, 0.0, 1.0))), max(max(abs(p.y) - 1.8, length(p.xy) - (holeDia / 2.0 + 1.8)), -p.x));
    gsl_feature = gsl_tmp_55 + (1.0 - gsl_featureW) * 0.5 * gsl_featureSize;
  }
  return max(builtin_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, -7.0), vec3<f32>(12.0, 12.0, 7.0)), -gsl_feature);
}

fn gsl_remap_9(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> f32 {
  let gsl_featureSize = 9.0;
  let gsl_featureW = gsl_featureWeight(gsl_featureSize);
  var gsl_feature = 100000.0;
  if (gsl_featureW > 0.0) {
    let holeDia = gsl_param_17_29;
    gsl_feature = min(min(100000.0, drill_chamferSection(p, 0.0, length(vec2<f32>(max(abs(p.x * 1.0 + p.y * 0.0) - 5.0, 0.0), -p.x * 0.0 + p.y * 1.0)) - holeDia / 2.0, 0.4)), length(vec2<f32>(max(abs(p.x * 1.0 + p.y * 0.0) - 5.0, 0.0), -p.x * 0.0 + p.y * 1.0)) - holeDia / 2.0) + (1.0 - gsl_featureW) * 0.5 * gsl_featureSize;
  }
  return max(builtin_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, -7.0), vec3<f32>(12.0, 12.0, 7.0)), -gsl_feature);
}

fn color_linearToSrgbChannel(l: f32) -> f32 {
  return select(1.055 * pow(l, 0.41666666) - 0.055, l * 12.92, l <= 0.0031308);
}

fn color_gammaEncode(c: vec3<f32>) -> vec3<f32> {
  return vec3<f32>(color_linearToSrgbChannel(c.x), color_linearToSrgbChannel(c.y), color_linearToSrgbChannel(c.z));
}

fn color_oklab2rgb(c: vec3<f32>) -> vec3<f32> {
  let l_ = c.x + 0.39633778 * c.y + 0.21580376 * c.z;
  let l = l_ * l_ * l_;
  let m_ = c.x - 0.105561346 * c.y - 0.06385417 * c.z;
  let m = m_ * m_ * m_;
  let s_ = c.x - 0.08948418 * c.y - 1.2914855 * c.z;
  let s = s_ * s_ * s_;
  let lms = vec3<f32>(l, m, s);
  let lin = vec3<f32>(dot(vec3<f32>(4.0767417, -3.3077116, 0.23096994), lms), dot(vec3<f32>(-1.268438, 2.6097574, -0.34131938), lms), dot(vec3<f32>(-0.0041960864, -0.7034186, 1.7076147), lms));
  return color_gammaEncode(lin);
}

fn color_mixOklab__lift2(t: f32, gsl_lift1: vec3<f32>, gsl_lift2: vec3<f32>) -> vec3<f32> {
  return color_oklab2rgb(gsl_lift1 + gsl_lift2 * t);
}

fn gsl_remap_10(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>) -> vec3<f32> {
  var gsl_simpleValue = vec3<f32>(0.48, 0.52, 0.58);
  if (gsl_simpleDetail > 0.0) {
    let gsl_tmp_57 = 6.2831855 * p.z / 1.25;
    let gsl_tmp_56 = max(length(p.xy), 0.2);
    gsl_simpleValue = mix(gsl_simpleValue, color_mixOklab__lift2(clamp(-(-min(max(0.6765824 - clamp((acos(clamp(cos(gsl_tmp_57) * p.x / gsl_tmp_56 + sin(gsl_tmp_57) * p.y / gsl_tmp_56, -1.0, 1.0)) / 3.1415927 * 0.625 - 0.078125) * 1.7320508, 0.0, 0.6765824), 0.0), max(0.0, 0.5 * min(min(0.0 - p.z, p.z - -10.0), 5.3531647 - length(p.xy))))) / 0.6765824, 0.0, 1.0) * (1.0 - gsl_dispDrawn), vec3<f32>(0.6121907, -0.0052676746, -0.025598217), vec3<f32>(-0.3107356, 0.0030678916, 0.01491066)), gsl_simpleDetail);
  }
  return gsl_simpleValue;
}

fn gsl_remap_11(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>, material_standard: mat4x4<f32>) -> vec4<f32> {
  let gsl_tmp_60 = 6.2831855 * p.z / 1.25;
  let gsl_tmp_59 = max(length(p.xy), 0.2);
  return material_withDisplacement(material_standard, -min(max(0.6765824 - clamp((acos(clamp(cos(gsl_tmp_60) * p.x / gsl_tmp_59 + sin(gsl_tmp_60) * p.y / gsl_tmp_59, -1.0, 1.0)) / 3.1415927 * 0.625 - 0.078125) * 1.7320508, 0.0, 0.6765824), 0.0), max(0.0, 0.5 * min(min(0.0 - p.z, p.z - -10.0), 5.3531647 - length(p.xy)))))[0];
}

fn gsl_remap_12(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>, material_standard: mat4x4<f32>) -> vec4<f32> {
  let gsl_tmp_62 = 6.2831855 * p.z / 1.25;
  let gsl_tmp_61 = max(length(p.xy), 0.2);
  return material_withDisplacement(material_standard, -min(max(0.6765824 - clamp((acos(clamp(cos(gsl_tmp_62) * p.x / gsl_tmp_61 + sin(gsl_tmp_62) * p.y / gsl_tmp_61, -1.0, 1.0)) / 3.1415927 * 0.625 - 0.078125) * 1.7320508, 0.0, 0.6765824), 0.0), max(0.0, 0.5 * min(min(0.0 - p.z, p.z - -10.0), 5.3531647 - length(p.xy)))))[1];
}

fn gsl_remap_13(p: vec3<f32>, gsl_param_17_29: f32, vector_zero: vec3<f32>, material_standard: mat4x4<f32>) -> vec4<f32> {
  let gsl_tmp_64 = 6.2831855 * p.z / 1.25;
  let gsl_tmp_63 = max(length(p.xy), 0.2);
  return material_withDisplacement(material_standard, -min(max(0.6765824 - clamp((acos(clamp(cos(gsl_tmp_64) * p.x / gsl_tmp_63 + sin(gsl_tmp_64) * p.y / gsl_tmp_63, -1.0, 1.0)) / 3.1415927 * 0.625 - 0.078125) * 1.7320508, 0.0, 0.6765824), 0.0), max(0.0, 0.5 * min(min(0.0 - p.z, p.z - -10.0), 5.3531647 - length(p.xy)))))[2];
}

fn builtin_axis__lift1(p: vec3<f32>, origin: vec3<f32>, gsl_lift1: vec3<f32>) -> f32 {
  let offset = p - origin;
  let along = dot(offset, gsl_lift1);
  let perp = offset - gsl_lift1 * along;
  return length(perp);
}

fn material_withDisplacement(m: mat4x4<f32>, height: f32) -> mat4x4<f32> {
  let volume = m[2];
  return mat4x4<f32>(m[0], m[1], vec4<f32>(volume.x, volume.y, height, volume.w), m[3]);
}

fn drill_gcl_closure_thru__lift1(p: vec3<f32>, vector_zero: vec3<f32>, dia: f32, gsl_lift1: vec3<f32>) -> f32 {
  return builtin_cylinderZ__lift1(p, vector_zero, dia / 2.0, gsl_lift1);
}

fn drill_prismVoid(p: vec3<f32>, zTop: f32, section: f32, depth: f32) -> f32 {
  return max(section, zTop - depth - p.z);
}

fn drill_chamferSection(p: vec3<f32>, plane: f32, section: f32, leg: f32) -> f32 {
  return max((section - leg - (p.z - plane)) * 0.7071, section - leg);
}

fn sdShape(p: vec3<f32>, time: f32, gsl_param_17_29: f32) -> gsl_shape {
  gsl_featurePixel = select(0.0, gsl_vanishEye.w * mix(max(length(gsl_vanishEye.xyz - p), 1.0), 1.0, gsl_vanishView.x), gsl_vanishEye.w > 0.0);
  gsl_partNear = vec3<f32>(1e10, 1e10, 1e10);
  let vector_zero = vec3<f32>(0.0, 0.0, 0.0);
  let counterbored = gsl_remap(vec3<f32>(p.x + 39.0, p.y - 13.0, p.z), gsl_param_17_29, vector_zero);
  let countersunk = gsl_remap_2(vec3<f32>(p.x + 13.0, p.y - 13.0, p.z), gsl_param_17_29, vector_zero);
  let tapped = gsl_remap_3(vec3<f32>(p.x - 13.0, p.y - 13.0, p.z), gsl_param_17_29, vector_zero);
  let hexed = gsl_remap_4(vec3<f32>(p.x - 39.0, p.y - 13.0, p.z), gsl_param_17_29, vector_zero);
  let dFlatted = gsl_remap_5(vec3<f32>(p.x + 39.0, p.y + 13.0, p.z), gsl_param_17_29, vector_zero);
  let splined = gsl_remap_7(vec3<f32>(p.x + 13.0, p.y + 13.0, p.z), gsl_param_17_29, vector_zero);
  let keyed = gsl_remap_8(vec3<f32>(p.x - 13.0, p.y + 13.0, p.z), gsl_param_17_29, vector_zero);
  let slotted = gsl_remap_9(vec3<f32>(p.x - 39.0, p.y + 13.0, p.z), gsl_param_17_29, vector_zero);
  let gsl_s1 = gsl_shape(counterbored, 1u);
  let gsl_s2 = gsl_shape(countersunk, 2u);
  let gsl_s3 = gsl_shape(tapped, 3u);
  let gsl_s4 = gsl_shape(hexed, 4u);
  let gsl_s5 = gsl_shape(dFlatted, 5u);
  let gsl_s6 = gsl_shape(splined, 6u);
  let gsl_s7 = gsl_shape(keyed, 7u);
  let gsl_s8 = gsl_shape(slotted, 8u);
  return gsl_min(gsl_min(gsl_min(gsl_min(gsl_min(gsl_min(gsl_min(gsl_s1, gsl_s2), gsl_s3), gsl_s4), gsl_s5), gsl_s6), gsl_s7), gsl_s8);
}

fn gsl_colorField(p: vec3<f32>, time: f32, gsl_colorIdx: u32, gsl_param_17_29: f32) -> vec4<f32> {
  if (gsl_colorIdx == 1u) { return vec4<f32>(vec3<f32>(0.62, 0.64, 0.68), 1.0); }
  if (gsl_colorIdx == 2u) { return vec4<f32>(vec3<f32>(0.55, 0.58, 0.64), 1.0); }
  if (gsl_colorIdx == 3u) {
    let vector_zero = vec3<f32>(0.0, 0.0, 0.0);
    return vec4<f32>(clamp(gsl_remap_10(vec3<f32>(p.x - 13.0, p.y - 13.0, p.z), gsl_param_17_29, vector_zero) * 1.0, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)), 1.0);
  }
  if (gsl_colorIdx == 4u) { return vec4<f32>(vec3<f32>(0.42, 0.46, 0.54), 1.0); }
  if (gsl_colorIdx == 5u) { return vec4<f32>(vec3<f32>(0.66, 0.62, 0.56), 1.0); }
  if (gsl_colorIdx == 6u) { return vec4<f32>(vec3<f32>(0.6, 0.56, 0.5), 1.0); }
  if (gsl_colorIdx == 7u) { return vec4<f32>(vec3<f32>(0.52, 0.5, 0.46), 1.0); }
  if (gsl_colorIdx == 8u) { return vec4<f32>(vec3<f32>(0.7, 0.68, 0.64), 1.0); }
  return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}
fn gsl_materialField(p: vec3<f32>, time: f32, gsl_materialIdx: u32, gsl_param_17_29: f32) -> gsl_material {
  if (gsl_materialIdx == 3u) {
    let gsl_tmp_58 = vec3<f32>(p.x - 13.0, p.y - 13.0, p.z);
    let vector_zero = vec3<f32>(0.0, 0.0, 0.0);
    let material_standard = mat4x4<f32>(vec4<f32>(0.5, 0.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0));
    let gsl_m = mat4x4<f32>(clamp(gsl_remap_11(gsl_tmp_58, gsl_param_17_29, vector_zero, material_standard) * 1.0, vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(1.0, 1.0, 10000.0, 10000.0)), clamp(gsl_remap_12(gsl_tmp_58, gsl_param_17_29, vector_zero, material_standard) * 1.0, vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(1.0, 1.0, 1.0, 10000.0)), clamp(gsl_remap_13(gsl_tmp_58, gsl_param_17_29, vector_zero, material_standard) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0)), vec4<f32>(0.0, 0.0, 0.0, 0.0)); return gsl_material(gsl_m[0], gsl_m[1], gsl_m[2], gsl_m[3], 1.0);
  }
  return gsl_material(vec4<f32>(0.5, 0.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), 0.0);
}
var<private> gsl_vanishEye: vec4<f32>;
var<private> gsl_vanishView: vec4<f32>;
var<private> gsl_partNear: vec3<f32>;

fn gsl_vanish(lo: vec3<f32>, hi: vec3<f32>) -> vec4<f32> {
  if (gsl_vanishEye.w <= 0.0) { return vec4<f32>(1.0, 0.0, 1e10, 1e10); }
  let size = hi - lo;
  let dist = length(gsl_vanishEye.xyz - clamp(gsl_vanishEye.xyz, lo, hi));
  let pixel = gsl_vanishEye.w * mix(max(dist, 1.0), 1.0, gsl_vanishView.x);
  let edge = min(size.x, min(size.y, size.z));
  let px = edge / pixel;
  let w = smoothstep(gsl_vanishView.y, max(gsl_vanishView.z, gsl_vanishView.y + 1e-3), px);
  return vec4<f32>(w, (1.0 - w) * 0.5 * edge, px, edge);
}

fn gsl_boxDistance(q: vec3<f32>, lo: vec3<f32>, hi: vec3<f32>) -> f32 {
  return length(max(max(lo - q, q - hi), vec3<f32>(0.0)));
}

var<private> gsl_featurePixel: f32 = 0.0;

fn gsl_featureWeight(size: f32) -> f32 {
  if (gsl_featurePixel <= 0.0) { return 1.0; }
  return smoothstep(gsl_vanishView.y, max(gsl_vanishView.z, gsl_vanishView.y + 1e-3), size / gsl_featurePixel);
}

var<private> gsl_simpleDetail: f32 = 1.0;

var<private> gsl_dispDrawn: f32 = 0.0;
