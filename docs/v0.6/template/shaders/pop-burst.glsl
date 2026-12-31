// pop-burst.glsl — Penutupan santai & minimal: micro-dip halus, mekar tipis, pudar seperti kabut (ringan, 1 tap)
// Uniform otomatis: u_texture, u_progress, u_size, u_time, u_direction, u_origin

vec4 transition_color(vec2 uv) {
    // Saat tutup (u_direction == -1): t berjalan 0.0 (terbuka) -> 1.0 (hilang)
    float t = (u_direction < 0)
        ? clamp(u_progress, 0.0, 1.0)
        : clamp(1.0 - u_progress, 0.0, 1.0);

    // Gerak minimal & santai: micro-dip lembut (0.988) lalu mekar tipis (1.038)
    float dip = sin(clamp(t / 0.34, 0.0, 1.0) * 3.14159265) * 0.014;
    float swell_p = smoothstep(0.14, 1.0, t);
    float swell = (1.0 - pow(1.0 - swell_p, 2.4)) * 0.038;
    float scale = 1.0 - dip + swell;

    // Sedikit melayang naik saat memudar
    float float_up = smoothstep(0.0, 1.0, t) * 0.022;

    vec2 center = vec2(0.5, 0.46);
    vec2 delta = uv - center;
    vec2 sample_uv = center + delta / max(scale, 0.001) + vec2(0.0, float_up);

    // Edge anti-aliased
    vec2 px = 1.5 / max(u_size, vec2(1.0));
    vec2 aa = smoothstep(vec2(0.0), px, sample_uv) *
              smoothstep(vec2(0.0), px, vec2(1.0) - sample_uv);
    float bounds = aa.x * aa.y;
    if (bounds <= 0.001) {
        return vec4(0.0);
    }

    vec4 col = texture(u_texture, sample_uv);

    // Dissolve radial lembut dengan gelombang trigonometri ringan (tanpa noise/loop)
    float radial = clamp(length(vec2(delta.x, delta.y * 1.08)) * 1.38, 0.0, 1.0);
    float wave = sin(delta.x * 9.5 + t * 2.2) * cos(delta.y * 8.0 - t * 1.8) * 0.042;
    float dissolve_p = smoothstep(0.16, 1.0, t);
    float thr = mix(-0.32, 1.32, dissolve_p);
    float mask = smoothstep(thr - 0.38, thr + 0.08, (1.0 - radial) + wave);

    // Fade halus mulai dari awal-tengah hingga tepat 0.0 di t = 1.0
    float fade = 1.0 - smoothstep(0.28, 1.0, t);
    float alpha = mask * fade * bounds;

    // Kilau kabut sangat tipis & minimal
    float crest = sin(clamp(mask, 0.0, 1.0) * 3.14159265);
    float sheen_env = sin(t * 3.14159265);
    float shape = smoothstep(0.0, 0.20, col.a);
    float sheen_a = crest * sheen_env * 0.10 * fade * bounds * shape;

    vec4 base = col * alpha;
    vec3 mist_rgb = vec3(0.92, 0.96, 1.0);

    vec3 final_rgb = mist_rgb * sheen_a + base.rgb * (1.0 - sheen_a);
    float final_a = sheen_a + base.a * (1.0 - sheen_a);
    return vec4(final_rgb, final_a);
}
