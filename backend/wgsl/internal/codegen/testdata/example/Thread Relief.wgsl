fn drill_prismVoid(p: vec3<f32>, zTop: f32, section: f32, depth: f32) -> f32 {
  return max(section, zTop - depth - p.z);
}

fn gsl_remap(p: vec3<f32>) -> f32 {
  let gsl_simpleWeight = gsl_simpleSized(10.0);
  var gsl_simplePart = 1e10;
  if (gsl_simpleWeight > 0.0) {
    gsl_simplePart = fastener_screw(max(max(max(length(p.xy) - 5.0, -p.z), p.z - 6.0), (length(p.xy) - 5.0 + p.z - 6.0 + 0.2) * 0.7071), max(max(max(length(p.xy) - 3.0, -20.0 - p.z), p.z - 3.0), (length(p.xy) - 3.0 + -p.z - 20.0 + 0.9) * 0.7071), drill_prismVoid(p, 6.0, max(max(abs(p.x) - 2.5, abs(0.5 * p.x + 0.8660254 * p.y) - 2.5), abs(0.5 * p.x - 0.8660254 * p.y) - 2.5), 3.0));
  }
  if (gsl_simpleWeight < 1.0) {
    gsl_simplePart = mix(max(min(max(max(length(p.xy) - 5.0, -p.z), p.z - 6.0), max(max(length(p.xy) - 3.0, -20.0 - p.z), p.z - 3.0)), gsl_boxSdf(p, vec3<f32>(-5.01, -5.01, -20.01), vec3<f32>(5.01, 5.01, 6.01))), gsl_simplePart, gsl_simpleWeight);
  }
  let screw = gsl_simplePart;
  return screw;
}

fn gsl_remap_2(p: vec3<f32>) -> f32 {
  let plate = max(builtin_gcl_closure_boxCentered__lift1(p, vec3<f32>(0.0, 0.0, 4.0), vec3<f32>(6.0, 6.0, 4.0)), 2.458734 - length(p.xy));
  return plate;
}

fn gsl_remap_3(p: vec3<f32>) -> f32 {
  let gsl_simpleWeight = gsl_simpleSized(10.0);
  var gsl_simplePart = 1e10;
  if (gsl_simpleWeight > 0.0) {
    gsl_simplePart = fastener_screw(max(max(max(length(p.xy) - 5.0, -p.z), p.z - 6.0), (length(p.xy) - 5.0 + p.z - 6.0 + 0.2) * 0.7071), max(max(max(length(p.xy) - 3.0, -16.0 - p.z), p.z - 3.0), (length(p.xy) - 3.0 + -p.z - 16.0 + 0.9) * 0.7071), drill_prismVoid(p, 6.0, max(max(abs(p.x) - 2.5, abs(0.5 * p.x + 0.8660254 * p.y) - 2.5), abs(0.5 * p.x - 0.8660254 * p.y) - 2.5), 3.0));
  }
  if (gsl_simpleWeight < 1.0) {
    gsl_simplePart = mix(max(min(max(max(length(p.xy) - 5.0, -p.z), p.z - 6.0), max(max(length(p.xy) - 3.0, -16.0 - p.z), p.z - 3.0)), gsl_boxSdf(p, vec3<f32>(-5.01, -5.01, -16.01), vec3<f32>(5.01, 5.01, 6.01))), gsl_simplePart, gsl_simpleWeight);
  }
  let stub = gsl_simplePart;
  return stub;
}

fn thread_helixPhase(p: vec3<f32>, pitch: f32) -> f32 {
  let ang = 6.2831855 * p.z / max(pitch, 0.01);
  let radial = max(length(p.xy), 0.2);
  let along = cos(ang) * p.x / radial + sin(ang) * p.y / radial;
  return acos(clamp(along, -1.0, 1.0)) / 3.1415927;
}

fn thread_profileDepth__lift1(p: vec3<f32>, pitch: f32, gsl_lift1: f32) -> f32 {
  let offset = thread_helixPhase(p, pitch) * pitch * 0.5;
  return clamp((offset - pitch / 16.0) * 1.7320508, 0.0, gsl_lift1);
}

fn thread_runout(p: vec3<f32>, zTop: f32, zBottom: f32, outerR: f32) -> f32 {
  return max(0.0, 0.5 * min(min(zTop - p.z, p.z - zBottom), outerR - length(p.xy)));
}

fn thread_maleRelief__lift1(p: vec3<f32>, pitch: f32, zTop: f32, zBottom: f32, gsl_lift1: f32, gsl_lift2: f32, gsl_lift3: f32) -> f32 {
  return -min(min(thread_profileDepth__lift1(p, pitch, gsl_lift1), thread_runout(p, zTop, zBottom, gsl_lift2)), max(0.0, length(p.xy) - gsl_lift3));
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

fn gsl_remap_4(p: vec3<f32>) -> vec3<f32> {
  var gsl_simpleValue = vec3<f32>(0.77, 0.78, 0.78);
  if (gsl_simpleDetail > 0.0) {
    gsl_simpleValue = mix(gsl_simpleValue, color_mixOklab__lift2(clamp(-thread_maleRelief__lift1(p, 1.0, 0.0, -20.0, 0.5412659, 3.541266, 1.9174682) / 0.5412659, 0.0, 1.0) * (1.0 - gsl_dispDrawn), vec3<f32>(0.82735664, -0.0027006546, -0.00083093974), vec3<f32>(-0.43547302, 0.0015609469, 0.00048014338)), gsl_simpleDetail);
  }
  return gsl_simpleValue;
}

fn gsl_remap_5(p: vec3<f32>) -> vec3<f32> {
  var gsl_simpleValue = vec3<f32>(0.9621, 0.9654, 0.9658);
  if (gsl_simpleDetail > 0.0) {
    let gsl_tmp_34 = 6.2831855 * p.z / 1.0;
    let gsl_tmp_33 = max(length(p.xy), 0.2);
    gsl_simpleValue = mix(gsl_simpleValue, color_mixOklab__lift2(clamp(-(-min(max(0.5412659 - clamp((acos(clamp(cos(gsl_tmp_34) * p.x / gsl_tmp_33 + sin(gsl_tmp_34) * p.y / gsl_tmp_33, -1.0, 1.0)) / 3.1415927 * 0.5 - 0.0625) * 1.7320508, 0.0, 0.5412659), 0.0), max(0.0, 0.5 * min(min(8.0 - p.z, p.z - 0.0), 4.082532 - length(p.xy))))) / 0.5412659, 0.0, 1.0) * (1.0 - gsl_dispDrawn), vec3<f32>(0.9730641, -0.0008192823, -0.0003939752), vec3<f32>(-0.5195752, 0.00047220706, 0.00022707127)), gsl_simpleDetail);
  }
  return gsl_simpleValue;
}

fn gsl_remap_6(p: vec3<f32>) -> vec3<f32> {
  var gsl_simpleValue = vec3<f32>(0.9621, 0.9654, 0.9658);
  if (gsl_simpleDetail > 0.0) {
    let gsl_tmp_36 = 6.2831855 * p.z / 1.0;
    let gsl_tmp_35 = max(length(p.xy), 0.2);
    gsl_simpleValue = mix(gsl_simpleValue, color_mixOklab__lift2(clamp(-(-min(max(0.5412659 - clamp((acos(clamp(cos(gsl_tmp_36) * p.x / gsl_tmp_35 + sin(gsl_tmp_36) * p.y / gsl_tmp_35, -1.0, 1.0)) / 3.1415927 * 0.5 - 0.0625) * 1.7320508, 0.0, 0.5412659), 0.0), max(0.0, 0.5 * min(min(8.0 - p.z, p.z - 0.0), 4.082532 - length(p.xy))))) / 0.5412659, 0.0, 1.0) * (1.0 - gsl_dispDrawn), vec3<f32>(0.9730641, -0.0008192823, -0.0003939752), vec3<f32>(-0.5195752, 0.00047220706, 0.00022707127)), gsl_simpleDetail);
  }
  return gsl_simpleValue;
}

fn gsl_remap_7(p: vec3<f32>) -> vec3<f32> {
  var gsl_simpleValue = vec3<f32>(0.77, 0.78, 0.78);
  if (gsl_simpleDetail > 0.0) {
    gsl_simpleValue = mix(gsl_simpleValue, color_mixOklab__lift2(clamp(-thread_maleRelief__lift1(p, 1.0, 0.0, -16.0, 0.5412659, 3.541266, 1.9174682) / 0.5412659, 0.0, 1.0) * (1.0 - gsl_dispDrawn), vec3<f32>(0.82735664, -0.0027006546, -0.00083093974), vec3<f32>(-0.43547302, 0.0015609469, 0.00048014338)), gsl_simpleDetail);
  }
  return gsl_simpleValue;
}

fn gsl_remap_8(p: vec3<f32>) -> vec4<f32> {
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.45, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), thread_maleRelief__lift1(p, 1.0, 0.0, -20.0, 0.5412659, 3.541266, 1.9174682))[0];
}

fn gsl_remap_9(p: vec3<f32>) -> vec4<f32> {
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.45, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), thread_maleRelief__lift1(p, 1.0, 0.0, -20.0, 0.5412659, 3.541266, 1.9174682))[1];
}

fn gsl_remap_10(p: vec3<f32>) -> vec4<f32> {
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.45, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), thread_maleRelief__lift1(p, 1.0, 0.0, -20.0, 0.5412659, 3.541266, 1.9174682))[2];
}

fn gsl_remap_11(p: vec3<f32>) -> vec4<f32> {
  let gsl_tmp_40 = 6.2831855 * p.z / 1.0;
  let gsl_tmp_39 = max(length(p.xy), 0.2);
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.4, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), -min(max(0.5412659 - clamp((acos(clamp(cos(gsl_tmp_40) * p.x / gsl_tmp_39 + sin(gsl_tmp_40) * p.y / gsl_tmp_39, -1.0, 1.0)) / 3.1415927 * 0.5 - 0.0625) * 1.7320508, 0.0, 0.5412659), 0.0), max(0.0, 0.5 * min(min(8.0 - p.z, p.z - 0.0), 4.082532 - length(p.xy)))))[0];
}

fn gsl_remap_12(p: vec3<f32>) -> vec4<f32> {
  let gsl_tmp_42 = 6.2831855 * p.z / 1.0;
  let gsl_tmp_41 = max(length(p.xy), 0.2);
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.4, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), -min(max(0.5412659 - clamp((acos(clamp(cos(gsl_tmp_42) * p.x / gsl_tmp_41 + sin(gsl_tmp_42) * p.y / gsl_tmp_41, -1.0, 1.0)) / 3.1415927 * 0.5 - 0.0625) * 1.7320508, 0.0, 0.5412659), 0.0), max(0.0, 0.5 * min(min(8.0 - p.z, p.z - 0.0), 4.082532 - length(p.xy)))))[1];
}

fn gsl_remap_13(p: vec3<f32>) -> vec4<f32> {
  let gsl_tmp_44 = 6.2831855 * p.z / 1.0;
  let gsl_tmp_43 = max(length(p.xy), 0.2);
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.4, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), -min(max(0.5412659 - clamp((acos(clamp(cos(gsl_tmp_44) * p.x / gsl_tmp_43 + sin(gsl_tmp_44) * p.y / gsl_tmp_43, -1.0, 1.0)) / 3.1415927 * 0.5 - 0.0625) * 1.7320508, 0.0, 0.5412659), 0.0), max(0.0, 0.5 * min(min(8.0 - p.z, p.z - 0.0), 4.082532 - length(p.xy)))))[2];
}

fn gsl_remap_14(p: vec3<f32>) -> vec4<f32> {
  let gsl_tmp_47 = 6.2831855 * p.z / 1.0;
  let gsl_tmp_46 = max(length(p.xy), 0.2);
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.4, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), -min(max(0.5412659 - clamp((acos(clamp(cos(gsl_tmp_47) * p.x / gsl_tmp_46 + sin(gsl_tmp_47) * p.y / gsl_tmp_46, -1.0, 1.0)) / 3.1415927 * 0.5 - 0.0625) * 1.7320508, 0.0, 0.5412659), 0.0), max(0.0, 0.5 * min(min(8.0 - p.z, p.z - 0.0), 4.082532 - length(p.xy)))))[0];
}

fn gsl_remap_15(p: vec3<f32>) -> vec4<f32> {
  let gsl_tmp_49 = 6.2831855 * p.z / 1.0;
  let gsl_tmp_48 = max(length(p.xy), 0.2);
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.4, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), -min(max(0.5412659 - clamp((acos(clamp(cos(gsl_tmp_49) * p.x / gsl_tmp_48 + sin(gsl_tmp_49) * p.y / gsl_tmp_48, -1.0, 1.0)) / 3.1415927 * 0.5 - 0.0625) * 1.7320508, 0.0, 0.5412659), 0.0), max(0.0, 0.5 * min(min(8.0 - p.z, p.z - 0.0), 4.082532 - length(p.xy)))))[1];
}

fn gsl_remap_16(p: vec3<f32>) -> vec4<f32> {
  let gsl_tmp_51 = 6.2831855 * p.z / 1.0;
  let gsl_tmp_50 = max(length(p.xy), 0.2);
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.4, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), -min(max(0.5412659 - clamp((acos(clamp(cos(gsl_tmp_51) * p.x / gsl_tmp_50 + sin(gsl_tmp_51) * p.y / gsl_tmp_50, -1.0, 1.0)) / 3.1415927 * 0.5 - 0.0625) * 1.7320508, 0.0, 0.5412659), 0.0), max(0.0, 0.5 * min(min(8.0 - p.z, p.z - 0.0), 4.082532 - length(p.xy)))))[2];
}

fn gsl_remap_17(p: vec3<f32>) -> vec4<f32> {
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.45, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), thread_maleRelief__lift1(p, 1.0, 0.0, -16.0, 0.5412659, 3.541266, 1.9174682))[0];
}

fn gsl_remap_18(p: vec3<f32>) -> vec4<f32> {
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.45, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), thread_maleRelief__lift1(p, 1.0, 0.0, -16.0, 0.5412659, 3.541266, 1.9174682))[1];
}

fn gsl_remap_19(p: vec3<f32>) -> vec4<f32> {
  return material_withDisplacement(mat4x4<f32>(vec4<f32>(0.45, 1.0, 1.5, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 0.0)), thread_maleRelief__lift1(p, 1.0, 0.0, -16.0, 0.5412659, 3.541266, 1.9174682))[2];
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

fn material_withDisplacement(m: mat4x4<f32>, height: f32) -> mat4x4<f32> {
  let volume = m[2];
  return mat4x4<f32>(m[0], m[1], vec4<f32>(volume.x, volume.y, height, volume.w), m[3]);
}

fn fastener_screw(head: f32, shank: f32, drive: f32) -> f32 {
  return max(min(head, shank), -drive);
}

fn gsl_shapeParts(p: vec3<f32>, time: f32) -> array<f32, 4> {
  gsl_featurePixel = select(0.0, gsl_vanishEye.w * mix(max(length(gsl_vanishEye.xyz - p), 1.0), 1.0, gsl_vanishView.x), gsl_vanishEye.w > 0.0);
  gsl_partNear = vec3<f32>(1e10, 1e10, 1e10);
  let looseScrew = gsl_remap(vec3<f32>(p.x + 18.0, p.y, p.z - 20.0));
  let tappedPlate = gsl_remap_2(vec3<f32>(p.x, p.y, p.z));
  let jointPlate = gsl_remap_2(vec3<f32>(p.x - 18.0, p.y, p.z));
  let jointScrew = gsl_remap_3(vec3<f32>(p.x - 18.0, p.y, p.z - 14.0));
  return array<f32, 4>(looseScrew, tappedPlate, jointPlate, jointScrew);
}

fn sdShape(p: vec3<f32>, time: f32) -> gsl_shape {
  let gsl_d = gsl_shapeParts(p, time);
  let gsl_s1 = gsl_shape(gsl_d[0], 1u);
  let gsl_s2 = gsl_shape(gsl_d[1], 2u);
  let gsl_s3 = gsl_shape(gsl_d[2], 3u);
  let gsl_s4 = gsl_shape(gsl_d[3], 4u);
  return gsl_min(gsl_min(gsl_min(gsl_s1, gsl_s2), gsl_s3), gsl_s4);
}
fn gsl_colorField(p: vec3<f32>, time: f32, gsl_colorIdx: u32) -> vec4<f32> {
  if (gsl_colorIdx == 1u) { return vec4<f32>(clamp(gsl_remap_4(vec3<f32>(p.x + 18.0, p.y, p.z - 20.0)) * 1.0, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)), 1.0); }
  if (gsl_colorIdx == 2u) { return vec4<f32>(clamp(gsl_remap_5(vec3<f32>(p.x, p.y, p.z)) * 1.0, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)), 1.0); }
  if (gsl_colorIdx == 3u) { return vec4<f32>(clamp(gsl_remap_6(vec3<f32>(p.x - 18.0, p.y, p.z)) * 1.0, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)), 1.0); }
  if (gsl_colorIdx == 4u) { return vec4<f32>(clamp(gsl_remap_7(vec3<f32>(p.x - 18.0, p.y, p.z - 14.0)) * 1.0, vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 1.0, 1.0)), 1.0); }
  return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}
fn gsl_materialField(p: vec3<f32>, time: f32, gsl_materialIdx: u32) -> gsl_material {
  if (gsl_materialIdx == 1u) {
    let gsl_tmp_37 = vec3<f32>(p.x + 18.0, p.y, p.z - 20.0);
    let gsl_m = mat4x4<f32>(clamp(gsl_remap_8(gsl_tmp_37) * 1.0, vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(1.0, 1.0, 10000.0, 10000.0)), clamp(gsl_remap_9(gsl_tmp_37) * 1.0, vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(1.0, 1.0, 1.0, 10000.0)), clamp(gsl_remap_10(gsl_tmp_37) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0)), vec4<f32>(0.0, 0.0, 0.0, 0.0)); return gsl_material(gsl_m[0], gsl_m[1], gsl_m[2], gsl_m[3], 1.0);
  }
  if (gsl_materialIdx == 2u) {
    let gsl_tmp_38 = vec3<f32>(p.x, p.y, p.z);
    let gsl_m = mat4x4<f32>(clamp(gsl_remap_11(gsl_tmp_38) * 1.0, vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(1.0, 1.0, 10000.0, 10000.0)), clamp(gsl_remap_12(gsl_tmp_38) * 1.0, vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(1.0, 1.0, 1.0, 10000.0)), clamp(gsl_remap_13(gsl_tmp_38) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0)), vec4<f32>(0.0, 0.0, 0.0, 0.0)); return gsl_material(gsl_m[0], gsl_m[1], gsl_m[2], gsl_m[3], 1.0);
  }
  if (gsl_materialIdx == 3u) {
    let gsl_tmp_45 = vec3<f32>(p.x - 18.0, p.y, p.z);
    let gsl_m = mat4x4<f32>(clamp(gsl_remap_14(gsl_tmp_45) * 1.0, vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(1.0, 1.0, 10000.0, 10000.0)), clamp(gsl_remap_15(gsl_tmp_45) * 1.0, vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(1.0, 1.0, 1.0, 10000.0)), clamp(gsl_remap_16(gsl_tmp_45) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0)), vec4<f32>(0.0, 0.0, 0.0, 0.0)); return gsl_material(gsl_m[0], gsl_m[1], gsl_m[2], gsl_m[3], 1.0);
  }
  if (gsl_materialIdx == 4u) {
    let gsl_tmp_52 = vec3<f32>(p.x - 18.0, p.y, p.z - 14.0);
    let gsl_m = mat4x4<f32>(clamp(gsl_remap_17(gsl_tmp_52) * 1.0, vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(1.0, 1.0, 10000.0, 10000.0)), clamp(gsl_remap_18(gsl_tmp_52) * 1.0, vec4<f32>(0.0, 0.0, 0.0, 0.0), vec4<f32>(1.0, 1.0, 1.0, 10000.0)), clamp(gsl_remap_19(gsl_tmp_52) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0)), vec4<f32>(0.0, 0.0, 0.0, 0.0)); return gsl_material(gsl_m[0], gsl_m[1], gsl_m[2], gsl_m[3], 1.0);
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

var<private> gsl_simpleRung: f32;

fn gsl_simple(lo: vec3<f32>, hi: vec3<f32>) -> f32 {
  if (gsl_featurePixel <= 0.0 || gsl_simpleRung <= 0.0) { return 1.0; }
  let size = hi - lo;
  return smoothstep(0.5 * gsl_simpleRung, gsl_simpleRung, min(size.x, min(size.y, size.z)) / gsl_featurePixel);
}

fn gsl_simpleSized(size: f32) -> f32 {
  if (gsl_featurePixel <= 0.0 || gsl_simpleRung <= 0.0) { return 1.0; }
  return smoothstep(0.5 * gsl_simpleRung, gsl_simpleRung, size / gsl_featurePixel);
}

fn gsl_boxSdf(q: vec3<f32>, lo: vec3<f32>, hi: vec3<f32>) -> f32 {
  let d = abs(q - 0.5 * (lo + hi)) - 0.5 * (hi - lo);
  return length(max(d, vec3<f32>(0.0))) + min(max(d.x, max(d.y, d.z)), 0.0);
}

var<private> gsl_simpleDetail: f32 = 1.0;

var<private> gsl_dispDrawn: f32 = 0.0;

fn gsl_heights(p: vec3<f32>, time: f32) -> array<vec2<f32>, 4> {
  let gsl_tmp_37 = vec3<f32>(p.x + 18.0, p.y, p.z - 20.0);
  let gsl_tmp_38 = vec3<f32>(p.x, p.y, p.z);
  let gsl_tmp_45 = vec3<f32>(p.x - 18.0, p.y, p.z);
  let gsl_tmp_52 = vec3<f32>(p.x - 18.0, p.y, p.z - 14.0);
  let gsl_v0 = clamp(gsl_remap_10(gsl_tmp_37) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0));
  let gsl_v1 = clamp(gsl_remap_13(gsl_tmp_38) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0));
  let gsl_v2 = clamp(gsl_remap_16(gsl_tmp_45) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0));
  let gsl_v3 = clamp(gsl_remap_19(gsl_tmp_52) * 1.0, vec4<f32>(0.0, 0.0, -10000.0, 0.0), vec4<f32>(1.0, 10000.0, 10000.0, 10000.0));
  return array<vec2<f32>, 4>(vec2<f32>(gsl_v0.z, gsl_v0.w), vec2<f32>(gsl_v1.z, gsl_v1.w), vec2<f32>(gsl_v2.z, gsl_v2.w), vec2<f32>(gsl_v3.z, gsl_v3.w));
}

fn gsl_sdShapeDisplaced(p: vec3<f32>, time: f32, gsl_dispK: f32, gsl_buildK: f32) -> gsl_shape {
  let gsl_d = gsl_shapeParts(p, time);
  let gsl_h = gsl_heights(p, time);
  let gsl_s1 = gsl_shape(gsl_d[0] - (gsl_h[0].x - gsl_h[0].y) * gsl_dispK - gsl_h[0].y * gsl_buildK, 1u);
  let gsl_s2 = gsl_shape(gsl_d[1] - (gsl_h[1].x - gsl_h[1].y) * gsl_dispK - gsl_h[1].y * gsl_buildK, 2u);
  let gsl_s3 = gsl_shape(gsl_d[2] - (gsl_h[2].x - gsl_h[2].y) * gsl_dispK - gsl_h[2].y * gsl_buildK, 3u);
  let gsl_s4 = gsl_shape(gsl_d[3] - (gsl_h[3].x - gsl_h[3].y) * gsl_dispK - gsl_h[3].y * gsl_buildK, 4u);
  return gsl_min(gsl_min(gsl_min(gsl_s1, gsl_s2), gsl_s3), gsl_s4);
}
