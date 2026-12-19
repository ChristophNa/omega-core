fn sdShape(p: vec3<f32>, time: f32, sdfTex0: texture_3d<f32>, sdfSmp0: sampler, sdfBMin0: vec3<f32>, sdfBSize0: vec3<f32>) -> gsl_shape {
  let gsl_s1 = gsl_shape((length(max(vec3<f32>(0.0), max(sdfBMin0 - p, p - (sdfBMin0 + sdfBSize0)))) + textureSampleLevel(sdfTex0, sdfSmp0, clamp((p - sdfBMin0) / sdfBSize0, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0).r) - 0.1, 1u);
  return gsl_s1;
}
