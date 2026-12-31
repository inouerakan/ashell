// silk-bloom.glsl — Unfurl sutra dari u_origin + settle plush halus + pearl mist crest (ringan, 1 tap)
// Uniform otomatis: u_texture, u_progress, u_size, u_time, u_direction, u_origin

vec4 transition_color(vec2 uv) {
    float p = (u_direction >= 0)
        ? clamp(u_progress, 0.0, 1.0)
        : clamp(1.0 - u_progress, 0.0, 1.0);

    // Easing halus dengan ekor panjang & tenang
    float e = 1.0 - pow(1.0 - p, 3.2);

    // Titik asal bloom mengikuti tombol bar yang diklik (fallback aman di tepi atas)
    vec2 origin = vec2(clamp(u_origin.x, 0.08, 0.92), clamp(u_origin.y, 0.0, 0.16));
    float aspect = u_size.x / max(u_size.y, 1.0);

    // Transform plush ringan berporos di sekitar origin (tanpa bounce kasar)
    float settle = sin(p * 3.14159265) * smoothstep(0.32, 0.88, p) * 0.008;
    float scale = mix(0.935, 1.0, e) + settle;
    float y_drift = (1.0 - e) * 0.032;

    vec2 pivot = vec2(origin.x, 0.08);
    vec2 warped = pivot + (uv - pivot) / max(scale, 0.001) + vec2(0.0, y_drift);

    // Jarak radial ternormalisasi agar wave selalu tuntas sebelum p = 1.0
    vec2 d_vec = vec2((uv.x - origin.x) * aspect, uv.y - origin.y);
    float max_dx = max(origin.x, 1.0 - origin.x) * aspect;
    float max_dy = max(origin.y, 1.0 - origin.y);
    float max_d = max(length(vec2(max_dx, max_dy)), 0.001);
    float dn = length(d_vec) / max_d;

    // Lengkungan sutra lembut (trigonometri murni, tanpa noise/loop)
    float wave = (sin(uv.x * 7.2 + uv.y * 2.8) * 0.030
                + cos(uv.y * 6.0 - p * 2.2) * 0.016) * (1.0 - smoothstep(0.72, 1.0, p));

    float feather = 0.36;
    float front = mix(-0.26, 1.48, e);
    float reveal = smoothstep(0.0, feather, front - (dn + wave));

    // Ripple sangat tipis hanya di pita crest selama panel mekar
    float crest = sin(reveal * 3.14159265);
    crest = crest * crest;
    float ripple_amp = crest * (1.0 - e) * 0.009;
    vec2 raw_d = uv - origin;
    float raw_len = length(raw_d);
    vec2 radial_dir = (raw_len > 0.0001) ? (raw_d / raw_len) : vec2(0.0);
    vec2 sample_uv = warped - radial_dir * ripple_amp;

    // Edge anti-aliased supaya sudut rounded tetap bersih
    vec2 px = 1.5 / max(u_size, vec2(1.0));
    vec2 aa = smoothstep(vec2(0.0), px, sample_uv) *
              smoothstep(vec2(0.0), px, vec2(1.0) - sample_uv);
    float bounds = aa.x * aa.y;
    if (bounds <= 0.001) {
        return vec4(0.0);
    }

    vec4 col = texture(u_texture, sample_uv);
    float breath = smoothstep(0.0, 0.22, p);
    float alpha = reveal * breath * bounds;

    // Kilau pearl mist tipis menyapu sepanjang crest (nol di p=0 dan p=1)
    float sheen_env = sin(p * 3.14159265);
    float shape = smoothstep(0.0, 0.20, col.a);
    float sheen_a = crest * sheen_env * 0.17 * breath * bounds * shape;

    vec4 base = col * alpha;
    vec3 pearl_rgb = vec3(0.92, 0.96, 1.0);

    vec3 final_rgb = pearl_rgb * sheen_a + base.rgb * (1.0 - sheen_a);
    float final_a = sheen_a + base.a * (1.0 - sheen_a);
    return vec4(final_rgb, final_a);
}
