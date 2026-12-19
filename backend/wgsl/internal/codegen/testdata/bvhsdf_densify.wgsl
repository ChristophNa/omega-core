fn sdShape(p: vec3<f32>, time: f32, sdfTex0: texture_3d<f32>, sdfSmp0: sampler, sdfBMin0: vec3<f32>, sdfBSize0: vec3<f32>, sdfTex1: texture_3d<f32>, sdfSmp1: sampler, sdfBMin1: vec3<f32>, sdfBSize1: vec3<f32>) -> gsl_shape {
  let gsl_s1 = gsl_shape(min((length(max(vec3<f32>(0.0), max(sdfBMin0 - p, p - (sdfBMin0 + sdfBSize0)))) + textureSampleLevel(sdfTex0, sdfSmp0, clamp((p - sdfBMin0) / sdfBSize0, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0).r), (length(max(vec3<f32>(0.0), max(sdfBMin1 - p, p - (sdfBMin1 + sdfBSize1)))) + textureSampleLevel(sdfTex1, sdfSmp1, clamp((p - sdfBMin1) / sdfBSize1, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0).r)), 1u);
  return gsl_s1;
}
