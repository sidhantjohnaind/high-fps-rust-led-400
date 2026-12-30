//! Exact safe-Rust port of all 31 v0.16 Particle System (PS) effects
//! (`FX_MODE_PARTICLE*` and `FX_MODE_PS*`, server IDs `308..=338`).
//!
//! Original C++ effects by DedeHai (Damian Schneider) in v0.16 `FX.cpp`.
//! Reuses [`crate::fx_particles`] and [`crate::fx_runtime`] with:
//! - Zero `unsafe`
//! - Zero per-frame heap allocations
//! - Full overflow / divide-by-zero / bounds guards for debug-mode safety.

use crate::fx_runtime::{
    FxDefaults, SegFxCtx, cos8_t, cos16_t, cubicwave8, map_i64, next_hw_rand, perlin8_1d,
    perlin8_2d, perlin8_3d, sin16_t, sqrt32_bw, tristate_square8,
};
use crate::fx_particles::{
    PS_P_HALFRADIUS, PS_P_MAXSPEED, PS_P_MINSURFACEHARDNESS, PS_P_RADIUS, PS_P_RADIUS_1D,
    PS_P_RADIUS_SHIFT_1D, PsEnv, PsParticle, PsSettings1D, PsSettings2D, init_ps1d, init_ps2d,
};

// ============================================================================
// Public Dispatch & Metadata API
// ============================================================================

/// Returns the default v0.16 slider/palette/option values for a PS effect (`308..=338`).
pub fn fx_ps_defaults(server_id: usize) -> Option<FxDefaults> {
    let base = FxDefaults {
        sx: 128,
        ix: 128,
        pal: 0,
        c1: 128,
        c2: 128,
        c3: 16,
        o1: false,
        o2: false,
        o3: false,
    };
    let d = match server_id {
        // 308: PS Volcano (fx_id 187, flags "2")
        308 => FxDefaults {
            pal: 35,
            sx: 100,
            ix: 190,
            c1: 0,
            c2: 160,
            c3: 6,
            o1: true,
            ..base
        },
        // 309: PS Fire (fx_id 188, flags "2")
        309 => FxDefaults {
            pal: 35,
            sx: 110,
            c1: 110,
            c2: 50,
            c3: 31,
            o1: true,
            ..base
        },
        // 310: PS Fireworks (fx_id 189, flags "2")
        310 => FxDefaults {
            pal: 11,
            ix: 50,
            c1: 40,
            c2: 0,
            c3: 12,
            ..base
        },
        // 311: PS Vortex (fx_id 190, flags "2")
        311 => FxDefaults {
            pal: 27,
            c1: 200,
            c2: 0,
            c3: 0,
            ..base
        },
        // 312: PS Fuzzy Noise (fx_id 191, flags "2")
        312 => FxDefaults {
            pal: 64,
            sx: 50,
            ix: 200,
            c1: 130,
            c2: 30,
            c3: 5,
            ..base
        },
        // 313: PS Ballpit (fx_id 192, flags "2")
        313 => FxDefaults {
            pal: 11,
            sx: 100,
            ix: 220,
            c1: 70,
            c2: 180,
            c3: 31,
            o3: true,
            ..base
        },
        // 314: PS Box (fx_id 193, flags "2")
        314 => FxDefaults {
            pal: 53,
            ix: 50,
            c3: 1,
            o1: true,
            ..base
        },
        // 315: PS Attractor (fx_id 194, flags "2")
        315 => FxDefaults {
            pal: 9,
            sx: 100,
            ix: 82,
            c1: 2,
            c2: 0,
            ..base
        },
        // 316: PS Impact (fx_id 195, flags "2")
        316 => FxDefaults {
            pal: 0,
            sx: 32,
            ix: 85,
            c1: 70,
            c2: 130,
            c3: 0,
            o3: true,
            ..base
        },
        // 317: PS Waterfall (fx_id 196, flags "2")
        317 => FxDefaults {
            pal: 9,
            sx: 15,
            ix: 200,
            c1: 32,
            c2: 160,
            o3: true,
            ..base
        },
        // 318: PS Spray (fx_id 197, flags "2v")
        318 => FxDefaults {
            pal: 0,
            sx: 150,
            ix: 150,
            c1: 220,
            c2: 30,
            c3: 21,
            ..base
        },
        // 319: PS GEQ 2D (fx_id 198, flags "2f")
        319 => FxDefaults {
            pal: 0,
            sx: 155,
            ix: 200,
            c1: 0,
            ..base
        },
        // 320: PS GEQ Nova (fx_id 199, flags "2f")
        320 => FxDefaults {
            pal: 13,
            ix: 180,
            c1: 0,
            c2: 0,
            c3: 8,
            ..base
        },
        // 321: PS Ghost Rider (fx_id 200, flags "2")
        321 => FxDefaults {
            pal: 1,
            sx: 70,
            ix: 0,
            c1: 220,
            c2: 30,
            c3: 21,
            o1: true,
            ..base
        },
        // 322: PS Blobs (fx_id 201, flags "2v")
        322 => FxDefaults {
            sx: 30,
            ix: 64,
            c1: 200,
            c2: 130,
            c3: 0,
            o3: true,
            ..base
        },
        // 323: PS DripDrop (fx_id 202, flags "1")
        323 => FxDefaults {
            pal: 0,
            sx: 150,
            ix: 25,
            c1: 220,
            c2: 30,
            c3: 21,
            ..base
        },
        // 324: PS Pinball (fx_id 203, flags "1")
        324 => FxDefaults {
            pal: 0,
            ix: 220,
            c2: 0,
            c3: 8,
            o1: true,
            ..base
        },
        // 325: PS Dancing Shadows (fx_id 204, flags "1")
        325 => FxDefaults {
            sx: 100,
            ix: 180,
            c1: 0,
            c2: 0,
            ..base
        },
        // 326: PS Fireworks 1D (fx_id 205, flags "1")
        326 => FxDefaults {
            c2: 30,
            o1: true,
            ..base
        },
        // 327: PS Sparkler (fx_id 206, flags "1")
        327 => FxDefaults {
            pal: 0,
            sx: 255,
            c1: 0,
            c2: 0,
            c3: 6,
            ..base
        },
        // 328: PS Hourglass (fx_id 207, flags "1")
        328 => FxDefaults {
            pal: 34,
            sx: 5,
            ix: 200,
            c1: 140,
            c2: 80,
            c3: 4,
            o1: true,
            o2: true,
            o3: true,
            ..base
        },
        // 329: PS Spray 1D (fx_id 208, flags "1")
        329 => FxDefaults {
            sx: 200,
            ix: 220,
            c1: 0,
            c2: 0,
            ..base
        },
        // 330: PS 1D Balance (fx_id 209, flags "1")
        330 => FxDefaults {
            pal: 18,
            c2: 0,
            c3: 4,
            o1: true,
            ..base
        },
        // 331: PS Chase (fx_id 210, flags "1")
        331 => FxDefaults {
            pal: 11,
            sx: 50,
            c2: 5,
            c3: 0,
            ..base
        },
        // 332: PS Starburst (fx_id 211, flags "1")
        332 => FxDefaults {
            pal: 52,
            sx: 150,
            ix: 150,
            c1: 120,
            c2: 0,
            c3: 21,
            ..base
        },
        // 333: PS GEQ 1D (fx_id 212, flags "1f")
        333 => FxDefaults {
            pal: 0,
            sx: 50,
            ix: 200,
            c1: 0,
            c2: 0,
            c3: 0,
            o1: true,
            o2: true,
            ..base
        },
        // 334: PS Fire 1D (fx_id 213, flags "1")
        334 => FxDefaults {
            pal: 35,
            sx: 100,
            ix: 50,
            c1: 80,
            c2: 100,
            c3: 28,
            o1: true,
            o2: true,
            ..base
        },
        // 335: PS Sonic Stream (fx_id 214, flags "1f")
        335 => FxDefaults {
            c3: 0,
            o2: true,
            ..base
        },
        // 336: PS Sonic Boom (fx_id 215, flags "1f")
        336 => FxDefaults {
            c2: 63,
            c3: 0,
            o2: true,
            ..base
        },
        // 337: PS Springy (fx_id 216, flags "1f")
        337 => FxDefaults {
            pal: 54,
            c2: 0,
            c3: 23,
            ..base
        },
        // 338: PS Galaxy (fx_id 217, flags "2")
        338 => FxDefaults {
            pal: 59,
            sx: 80,
            c1: 1,
            c3: 4,
            ..base
        },
        _ => return None,
    };
    Some(d)
}

/// Returns `true` for 2D particle system effects (`flags` contains `'2'`).
pub fn fx_ps_is_2d(server_id: usize) -> bool {
    matches!(server_id, 308..=322 | 338)
}

/// Runs the particle system effect for `server_id`. Returns `false` if not handled.
pub fn run_fx_ps_mode(server_id: usize, ctx: &mut SegFxCtx<'_>) -> bool {
    match server_id {
        308 => mode_particlevolcano(ctx),
        309 => mode_particlefire(ctx),
        310 => mode_particlefireworks(ctx),
        311 => mode_particlevortex(ctx),
        312 => mode_particleperlin(ctx),
        313 => mode_particlepit(ctx),
        314 => mode_particlebox(ctx),
        315 => mode_particleattractor(ctx),
        316 => mode_particleimpact(ctx),
        317 => mode_particlewaterfall(ctx),
        318 => mode_particlespray(ctx),
        319 => mode_particle_geq(ctx),
        320 => mode_particlecenter_geq(ctx),
        321 => mode_particleghostrider(ctx),
        322 => mode_particleblobs(ctx),
        323 => mode_particle_drip(ctx),
        324 => mode_particle_pinball(ctx),
        325 => mode_particle_dancing_shadows(ctx),
        326 => mode_particle_fireworks_1d(ctx),
        327 => mode_particle_sparkler(ctx),
        328 => mode_particle_hourglass(ctx),
        329 => mode_particle_1d_spray(ctx),
        330 => mode_particle_balance(ctx),
        331 => mode_particle_chase(ctx),
        332 => mode_particle_starburst(ctx),
        333 => mode_particle_1d_geq(ctx),
        334 => mode_particle_fire_1d(ctx),
        335 => mode_particle_1d_sonic_stream(ctx),
        336 => mode_particle_1d_sonic_boom(ctx),
        337 => mode_particle_springy(ctx),
        338 => mode_particlegalaxy(ctx),
        _ => return false,
    }
    true
}

// ============================================================================
// Shared Helpers (zero unsafe, zero allocations)
// ============================================================================

#[inline(always)]
fn fallback_static(ctx: &mut SegFxCtx<'_>) {
    ctx.fill(ctx.colors[0]);
}

#[inline(always)]
fn map_i32(x: i32, in_min: i32, in_max: i32, out_min: i32, out_max: i32) -> i32 {
    map_i64(x as i64, in_min as i64, in_max as i64, out_min as i64, out_max as i64)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

#[inline(always)]
fn rand8(rng: &mut u64) -> u8 {
    next_hw_rand(rng) as u8
}

#[inline(always)]
fn rand8_lim(rng: &mut u64, lim: u8) -> u8 {
    (((rand8(rng) as u16) * (lim as u16)) >> 8) as u8
}

#[inline(always)]
fn rand16(rng: &mut u64) -> u16 {
    next_hw_rand(rng) as u16
}

#[inline(always)]
fn rand16_lim(rng: &mut u64, lim: u16) -> u16 {
    (((rand16(rng) as u32) * (lim as u32)) >> 16) as u16
}

#[inline(always)]
fn rand16_range(rng: &mut u64, min: u16, lim: u16) -> u16 {
    if lim <= min {
        return min;
    }
    let delta = lim - min;
    rand16_lim(rng, delta).wrapping_add(min)
}

#[inline(always)]
fn rand32_lim(rng: &mut u64, lim: u32) -> u32 {
    if lim == 0 {
        return 0;
    }
    (((next_hw_rand(rng) as u64) * (lim as u64)) >> 32) as u32
}

#[inline(always)]
fn read_u32(data: &[u8], off: usize) -> u32 {
    if off.saturating_add(4) <= data.len() {
        u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
    } else {
        0
    }
}

#[inline(always)]
fn write_u32(data: &mut [u8], off: usize, val: u32) {
    if off.saturating_add(4) <= data.len() {
        let bytes = val.to_le_bytes();
        data[off..off + 4].copy_from_slice(&bytes);
    }
}

#[inline(always)]
fn read_i32(data: &[u8], off: usize) -> i32 {
    read_u32(data, off) as i32
}

#[inline(always)]
fn write_i32(data: &mut [u8], off: usize, val: i32) {
    write_u32(data, off, val as u32);
}

#[inline(always)]
fn hash_settings_u16(vals: &[u16]) -> u16 {
    let mut h: u32 = 0x811C_9DC5;
    for &v in vals {
        h ^= v as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    ((h >> 16) ^ h) as u16
}

#[inline(always)]
fn read_particle_2d(data: &[u8]) -> PsParticle {
    if data.len() < 10 {
        return PsParticle::default();
    }
    PsParticle {
        x: i16::from_le_bytes([data[0], data[1]]),
        y: i16::from_le_bytes([data[2], data[3]]),
        ttl: u16::from_le_bytes([data[4], data[5]]),
        vx: data[6] as i8,
        vy: data[7] as i8,
        hue: data[8],
        sat: data[9],
    }
}

#[inline(always)]
fn write_particle_2d(data: &mut [u8], p: PsParticle) {
    if data.len() < 10 {
        return;
    }
    data[0..2].copy_from_slice(&p.x.to_le_bytes());
    data[2..4].copy_from_slice(&p.y.to_le_bytes());
    data[4..6].copy_from_slice(&p.ttl.to_le_bytes());
    data[6] = p.vx as u8;
    data[7] = p.vy as u8;
    data[8] = p.hue;
    data[9] = p.sat;
}

// ============================================================================
// 2D Particle System Effects (308..=322, 338)
// ============================================================================

/// 308: PS Volcano (`mode_particlevolcano`, ID 187).
fn mode_particlevolcano(ctx: &mut SegFxCtx<'_>) {
    const NUMBER_OF_SOURCES: usize = 1;
    let volcano_settings = PsSettings2D::from_byte(0b0000_0100); // bounce_x

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, NUMBER_OF_SOURCES, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_bounce_y(true);
            ps.set_gravity(8);
            ps.set_kill_out_of_bounds(true);
            ps.set_motion_blur(230);
            let num_sprays = ps.num_sources.min(NUMBER_OF_SOURCES);
            let max_x = ps.max_x.max(0);
            for i in 0..num_sprays {
                ps.sources[i].source.hue = rand8(&mut ctx.state.rng);
                let x = (max_x / (num_sprays as i32 + 1)).saturating_mul(i as i32 + 1);
                ps.sources[i].source.x = x.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                ps.sources[i].max_life = 300;
                ps.sources[i].min_life = 250;
                ps.sources[i].source_flags.collide = true;
                ps.sources[i].source_flags.perpetual = true;
            }
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    let num_sprays = ps.num_sources.min(NUMBER_OF_SOURCES).min(ps.sources.len());
    let interval = 11u32.saturating_sub((ctx.intensity / 25) as u32).max(1);
    if ctx.state.call % interval == 0 {
        let move_spd = (ctx.c1 >> 2) as i8;
        for i in 0..num_sprays {
            let mut src = ps.sources[i];
            src.source.y = (PS_P_RADIUS + 5) as i16;
            src.source.vy = 0;
            src.source.hue = src.source.hue.wrapping_add(1);
            src.source.vx = if src.source.vx > 0 {
                move_spd
            } else {
                move_spd.wrapping_neg()
            };
            src.vy = (ctx.speed >> 2) as i8;
            src.vx = 0;
            src.var = (ctx.c3 >> 1) as i8;
            ps.spray_emit(src, &mut ctx.state.rng);
            ps.set_wall_hardness(255);
            ps.particle_move_update(
                &mut src.source,
                &mut src.source_flags,
                Some(volcano_settings),
                None,
                &mut ctx.state.rng,
            );
            ps.sources[i] = src;
        }
    }

    ps.update_system(ctx.width, ctx.height);
    ps.set_color_by_age(ctx.o1);
    ps.set_bounce_x(ctx.o2);
    ps.set_wall_hardness(ctx.c2);
    if ctx.o3 {
        ps.enable_particle_collisions(true, ctx.c2);
    } else {
        ps.enable_particle_collisions(false, 255);
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 309: PS Fire (`mode_particlefire`, ID 188).
fn mode_particlefire(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps2d(ctx, ctx.width, false, false) {
            fallback_static(ctx);
            return;
        }
        ctx.state.allocate_data(4);
        ctx.state.aux0 = ctx.state.hw_random16();
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_wrap_x(ctx.o2);
    ps.set_motion_blur(if ctx.o1 { 170 } else { 0 });
    ps.set_smear_blur(if ctx.o1 { 0 } else { 60 });

    let firespeed = ctx.speed.max(100) as u32;
    if ctx.speed < 100 {
        if ctx.state.data.len() < 4 {
            ctx.state.allocate_data(4);
        }
        let lastcall = read_u32(&ctx.state.data, 0);
        let period = ctx.now_ms.wrapping_sub(lastcall);
        let min_period = map_i32(ctx.speed as i32, 0, 99, 50, 10).max(0) as u32;
        if ctx.state.call > 0 && period < min_period {
            ctx.state.call = ctx.state.call.saturating_sub(1);
            ctx.state.ps2d = Some(ps);
            return;
        }
        write_u32(&mut ctx.state.data, 0, ctx.now_ms);
    }

    let spread = ((ps.max_x.max(0) as u32) >> 5).saturating_mul(ctx.c3 as u32 + 1);
    let num_flames = ps
        .num_sources
        .min(ps.sources.len())
        .min(4 + ((spread / PS_P_RADIUS as u32) << 1) as usize)
        .max(1);
    let percycle = (num_flames * 2) / 3;

    let c1_sq = ((ctx.c1 as u32).saturating_mul(ctx.c1 as u32)) >> 8;
    let height_half = (ctx.height >> 1).min(u16::MAX as usize) as u16;
    let ttl_div = (1 + (firespeed >> 5)).max(1);
    let base_vy = (ctx.height >> 1) as u32 + (firespeed >> 4) + (ctx.c1 as u32 >> 4);
    let var_lim = (2 + (firespeed >> 4)).min(u16::MAX as u32) as u16;

    for i in 0..num_flames {
        if ps.sources[i].source.ttl > 0 {
            if (ctx.state.call & 1) != 0 {
                ps.sources[i].source.ttl -= 1;
            }
        } else {
            let x = (ps.max_x >> 1) - (spread >> 1) as i32
                + rand32_lim(&mut ctx.state.rng, spread) as i32;
            ps.sources[i].source.x = x.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            ps.sources[i].source.y = -((PS_P_RADIUS << 2) as i16);
            let ttl_val = 20u32 + (rand16_lim(&mut ctx.state.rng, c1_sq.min(u16::MAX as u32) as u16) as u32) / ttl_div;
            ps.sources[i].source.ttl = ttl_val.min(u16::MAX as u32) as u16;
            let max_life = rand16_lim(&mut ctx.state.rng, height_half).saturating_add(16);
            ps.sources[i].max_life = max_life;
            ps.sources[i].min_life = max_life >> 1;
            ps.sources[i].vx = (rand16_lim(&mut ctx.state.rng, 5) as i32 - 2) as i8;
            ps.sources[i].vy = base_vy.min(127) as i8;
            ps.sources[i].var = (2 + rand16_lim(&mut ctx.state.rng, var_lim) as i32).min(127) as i8;
        }
    }

    if ctx.state.call % 3 == 0 {
        ctx.state.aux0 = ctx.state.aux0.wrapping_add(1);
        if ctx.state.call % 10 == 0 {
            ctx.state.aux1 = ctx.state.aux1.wrapping_add(1);
        }
        let wind = (((perlin8_2d(ctx.state.aux0, ctx.state.aux1) as i32 - 127) * ctx.c2 as i32)
            >> 7)
            .clamp(-127, 127) as i8;
        ps.apply_force_all(wind, 0);
    }
    ctx.state.step = ctx.state.step.wrapping_add(1);

    let used = ps.used_particles.min(ps.particles.len());
    if ctx.o3 {
        let turb_period = map_i32(firespeed as i32, 0, 255, 4, 15).max(1) as u32;
        if ctx.state.call % turb_period == 0 {
            let z = ctx.state.step.wrapping_shl(4) as u16;
            let quarter_y = ps.max_y / 4;
            for i in 0..used {
                if (ps.particles[i].y as i32) < quarter_y {
                    let curl =
                        perlin8_3d(ps.particles[i].x as u16, ps.particles[i].y as u16, z) as i32
                            - 127;
                    let dvx = (curl * (firespeed as i32 + 10)) >> 9;
                    ps.particles[i].vx = (ps.particles[i].vx as i32 + dvx).clamp(-127, 127) as i8;
                }
            }
        }
    }

    if rand8(&mut ctx.state.rng) < 10u8.saturating_add(ctx.intensity >> 2) {
        let src0 = ps.sources[0];
        let spark_vy = ((ctx.height >> 1) as u32
            + (firespeed >> 4)
            + ((30 + (ctx.intensity as u32 >> 1) + ctx.c1 as u32) >> 4))
            .min(127) as i8;
        for i in 0..used {
            if ps.particles[i].ttl == 0 {
                ps.particles[i].ttl =
                    rand16_lim(&mut ctx.state.rng, ctx.height.min(u16::MAX as usize) as u16)
                        .saturating_add(30);
                ps.particles[i].x = src0.source.x;
                ps.particles[i].y = src0.source.y;
                ps.particles[i].vx = src0.source.vx;
                ps.particles[i].vy = spark_vy;
                break;
            }
        }
    }

    let mut j = rand16(&mut ctx.state.rng) as usize;
    for _ in 0..percycle {
        j = (j + 1) % num_flames;
        let src = ps.sources[j];
        ps.flame_emit(src, &mut ctx.state.rng);
    }

    {
        let fire_ix = ctx.intensity;
        let mut env = PsEnv::from_ctx(ctx);
        ps.update_fire(fire_ix, &mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 310: PS Fireworks (`mode_particlefireworks`, ID 189).
fn mode_particlefireworks(ctx: &mut SegFxCtx<'_>) {
    const NUMBER_OF_SOURCES: usize = 8;

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, NUMBER_OF_SOURCES, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.set_wall_hardness(120);
            let num_rockets = ps.num_sources.min(NUMBER_OF_SOURCES).min(ps.sources.len());
            for j in 0..num_rockets {
                ps.sources[j].source.ttl = (500 * j) as u16;
                ps.sources[j].source.vy = -1;
                ps.sources[j].source_flags.custom1 = true; // explicit standby phase
                ps.sources[j].source_flags.outofbounds = true;
            }
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    let max_rockets = ps.num_sources.min(NUMBER_OF_SOURCES).min(ps.sources.len()).max(1);
    let min_rockets = max_rockets.min(4);
    let num_rockets = map_i32(ctx.speed as i32, 0, 255, min_rockets as i32, max_rockets as i32)
        .clamp(1, max_rockets as i32) as usize;

    ps.set_wrap_x(ctx.o1);
    ps.set_bounce_y(ctx.o2);
    let g_min = if ctx.o2 { 1 } else { 0 };
    ps.set_gravity(map_i32(ctx.c3.min(31) as i32, 0, 31, g_min, 10).clamp(-127, 127) as i8);
    ps.set_motion_blur(map_i32(ctx.c2 as i32, 0, 255, 0, 245) as u8);

    let max_x_half = (ps.max_x >> 1).max(0) as u32;
    let max_x_qtr = ps.max_x >> 2;
    let mut explode = [false; NUMBER_OF_SOURCES];
    for j in 0..num_rockets {
        let mut src = ps.sources[j];
        if src.source_flags.custom1 {
            // Standby phase: keep parked offscreen and count down ttl without bounce/OOB kill.
            src.source.y = ps.max_y.saturating_add(1000).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            src.source_flags.outofbounds = true;
            if src.source.ttl > 0 {
                src.source.ttl -= 1;
            } else {
                src.source_flags.custom1 = false;
                src.source_flags.outofbounds = false;
                src.source.y = PS_P_RADIUS as i16;
                let rx = max_x_qtr.saturating_add(rand32_lim(&mut ctx.state.rng, max_x_half) as i32);
                src.source.x = rx.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                let vy = ctx.c3 as i32 + rand16_lim(&mut ctx.state.rng, (ctx.c1 >> 3) as u16) as i32 + 5;
                src.source.vy = vy.clamp(-127, 127) as i8;
                src.source.vx = (rand16_lim(&mut ctx.state.rng, 7) as i32 - 3) as i8;
                src.source.sat = 30;
                src.source.ttl = rand16_lim(&mut ctx.state.rng, ctx.c1 as u16)
                    .wrapping_add((ctx.c1 >> 1) as u16);
                src.max_life = 40;
                src.min_life = 10;
                src.vx = 0;
                src.vy = -5;
                src.var = 4;
            }
        } else {
            // Rising phase: disable wall bounce so rockets never loop explosions on tiny matrices.
            ps.apply_gravity_part(&mut src.source);
            let mut rocket_opts = ps.settings;
            rocket_opts.bounce_y = false;
            ps.particle_move_update(
                &mut src.source,
                &mut src.source_flags,
                Some(rocket_opts),
                None,
                &mut ctx.state.rng,
            );
            if src.source.ttl == 0 || src.source.vy <= 0 {
                explode[j] = true;
            }
        }
        ps.sources[j] = src;
    }

    for j in 0..num_rockets {
        let mut src = ps.sources[j];
        let mut emit_particles: u32;
        let mut circular_explosion = false;
        let mut speed = 0i32;
        let mut angle = 0u16;
        let mut angle_inc = 0u16;
        let mut base_angle = 0u16;
        let mut per_circle = 1i32;
        let mut hue_inc = 0u8;
        let mut frequency = 0u32;
        let mut counter = 0i32;

        if explode[j] {
            src.source_flags.custom1 = true;
            src.source.hue = rand8(&mut ctx.state.rng);
            src.source.sat = (rand16_lim(&mut ctx.state.rng, 55) as u8).wrapping_add(200);
            src.max_life = 200;
            src.min_life = 100;
            let standby_lim = 2000u32.saturating_sub((ctx.speed as u32) << 2) as u16;
            let standby_base = 550u32.saturating_sub((ctx.speed as u32) << 1) as u16;
            src.source.ttl = rand16_lim(&mut ctx.state.rng, standby_lim).saturating_add(standby_base);
            src.var = ((ctx.intensity >> 4) + 5).min(127) as i8;
            src.source.vy = -1;
            let ix_qtr = (ctx.intensity >> 2) as u16;
            emit_particles = rand16_lim(&mut ctx.state.rng, ix_qtr) as u32 + ix_qtr as u32 + 5;

            if (next_hw_rand(&mut ctx.state.rng) & 1) != 0 {
                circular_explosion = true;
                speed = 2 + rand16_lim(&mut ctx.state.rng, 3) as i32 + (ctx.intensity >> 6) as i32;
                let ai = 2730u32 + rand16_lim(&mut ctx.state.rng, 5461) as u32;
                angle_inc = ai as u16;
                angle = rand16(&mut ctx.state.rng);
                base_angle = angle;
                per_circle = (0xFFFFu32 / ai.max(1)) as i32 + 1;
                hue_inc = (rand16(&mut ctx.state.rng) & 127) as u8;
                let circles =
                    1 + rand16_lim(&mut ctx.state.rng, 3) as i32 + (ctx.intensity >> 6) as i32;
                frequency = (rand16(&mut ctx.state.rng) & 127) as u32;
                emit_particles = (per_circle.saturating_mul(circles)).max(0) as u32;
                src.var = (angle & 1) as i8;
            }
        } else if !src.source_flags.custom1 {
            emit_particles = 1;
        } else {
            emit_particles = 0;
        }

        for _ in 0..emit_particles {
            if circular_explosion {
                let phase = (((angle as u32).wrapping_mul(frequency) >> 4) as u16)
                    .wrapping_add(base_angle);
                let sine_mod = 0xEFFFi32 + sin16_t(phase) as i32;
                let cur_speed = (speed / 2 + ((sine_mod.wrapping_mul(speed)) >> 16)) >> 1;
                ps.angle_emit(&mut src, angle, cur_speed, &mut ctx.state.rng);
                counter += 1;
                if counter > per_circle {
                    counter = 0;
                    speed = speed.saturating_add(3 + (ctx.intensity >> 6) as i32);
                    src.source.hue = src.source.hue.wrapping_add(hue_inc);
                    src.source.sat = (100 + rand16_lim(&mut ctx.state.rng, 156)) as u8;
                }
                angle = angle.wrapping_add(angle_inc);
            } else {
                ps.spray_emit(src, &mut ctx.state.rng);
                if j % 3 == 0 {
                    src.source.hue = rand8(&mut ctx.state.rng);
                }
            }
        }
        if src.source_flags.custom1 {
            src.source.y = ps.max_y.saturating_add(1000).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            src.source_flags.outofbounds = true;
        }
        ps.sources[j] = src;
    }

    if ctx.o3 {
        let used = ps.used_particles.min(ps.particles.len());
        for i in 0..used {
            let mut part = ps.particles[i];
            let mut flags = ps.particle_flags[i];
            ps.particle_move_update(&mut part, &mut flags, None, None, &mut ctx.state.rng);
            ps.particles[i] = part;
            ps.particle_flags[i] = flags;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 311: PS Vortex (`mode_particlevortex`, ID 190).
fn mode_particlevortex(ctx: &mut SegFxCtx<'_>) {
    const NUMBER_OF_SOURCES: usize = 8;

    if ctx.len == 1 {
        fallback_static(ctx);
        return;
    }

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, NUMBER_OF_SOURCES, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_motion_blur(130);
            let count = ps.num_sources.min(NUMBER_OF_SOURCES).min(ps.sources.len());
            let cx = ((ps.max_x.saturating_add(1)) >> 1).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let cy = ((ps.max_y.saturating_add(1)) >> 1).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            for i in 0..count {
                ps.sources[i].source.x = cx;
                ps.sources[i].source.y = cy;
                ps.sources[i].max_life = 900;
                ps.sources[i].min_life = 800;
            }
            ps.set_kill_out_of_bounds(true);
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    let spraycount = ps
        .num_sources
        .min(ps.sources.len())
        .min(1 + (ctx.c1 as usize >> 5))
        .max(1);

    ps.set_smear_blur(if ctx.o1 { 90 } else { 0 });

    let color_offset = 0xFFu32 / spraycount as u32;
    for i in 0..spraycount {
        ps.sources[i].source.hue = (color_offset * i as u32) as u8;
    }

    let mut direction = ctx.o2;
    let mut current_speed = ctx.state.step as i32;

    if ctx.c2 > 0 {
        if ctx.state.data.len() < 4 {
            ctx.state.allocate_data(4);
        }
        let mut change_interval = 1040u32.saturating_sub((ctx.c2 as u32) << 2);
        direction = (ctx.state.aux1 & 0x01) != 0;
        let next_call = read_u32(&ctx.state.data, 0);
        if ctx.state.call == 0 || (ctx.state.call.wrapping_sub(next_call) as i32) >= 0 {
            if ctx.state.call != 0 && next_call != 0 {
                ctx.state.aux1 |= 0x02;
                if direction {
                    ctx.state.aux1 &= !0x01;
                } else {
                    ctx.state.aux1 |= 0x01;
                }
            }
            if ctx.o3 {
                let lim = change_interval.min(u16::MAX as u32) as u16;
                change_interval = 20u32
                    .saturating_add(change_interval)
                    .saturating_add(rand16_lim(&mut ctx.state.rng, lim) as u32);
            }
            let target = ctx.state.call.wrapping_add(change_interval.max(1));
            write_u32(&mut ctx.state.data, 0, if target == 0 { 1 } else { target });
        }
    }

    let target_speed = (if direction { 1i32 } else { -1i32 }) * ((ctx.speed as i32) << 3);
    let speed_diff = target_speed.wrapping_sub(current_speed);
    let mut speed_inc = speed_diff / 50;
    if speed_inc == 0 {
        if speed_diff < 0 {
            speed_inc = -1;
        } else if speed_diff > 0 {
            speed_inc = 1;
        }
    }
    current_speed = current_speed.wrapping_add(speed_inc);
    ctx.state.aux0 = ctx.state.aux0.wrapping_add(current_speed as u16);
    ctx.state.step = current_speed as u32;

    let angle_offset = (0xFFFFu32 / spraycount as u32) as u16;
    let skip = (PS_P_HALFRADIUS as u32 / (ctx.intensity as u32 + 1)) + 1;
    if ctx.state.call % skip == 0 {
        let mut j = rand16_lim(&mut ctx.state.rng, spraycount as u16) as usize;
        let emit_speed = (ctx.intensity as i32 >> 2) + 1;
        for _ in 0..spraycount {
            let mut src = ps.sources[j];
            src.var = (ctx.c3 >> 1) as i8;
            let angle = ctx.state.aux0.wrapping_add(angle_offset.wrapping_mul(j as u16));
            ps.angle_emit(&mut src, angle, emit_speed, &mut ctx.state.rng);
            ps.sources[j] = src;
            j = (j + 1) % spraycount;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 312: PS Fuzzy Noise (`mode_particleperlin`, ID 191).
fn mode_particleperlin(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, true, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.set_motion_blur(230);
            ps.set_bounce_y(true);
        }
        ctx.state.aux0 = rand16(&mut ctx.state.rng);
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_wrap_x(ctx.o1);
    ps.set_bounce_x(!ctx.o1);
    ps.set_wall_hardness(ctx.c1);
    ps.enable_particle_collisions(ctx.o3, ctx.c1);
    ps.set_used_particles(map_i32(ctx.intensity as i32, 0, 255, 25, 128) as u8);
    ps.set_smear_blur(if ctx.o2 { 15 } else { 0 });

    ctx.state.aux0 = ctx.state.aux0.wrapping_add(1 + (ctx.speed as u16 >> 5));
    let scale = (16i32 - ((31 - ctx.c3.min(31) as i32) >> 1)).max(1);
    let max_x_u = ps.max_x.max(0) as u32;
    let max_y_u = ps.max_y.max(0) as u32;
    let used = ps.used_particles.min(ps.particles.len());
    let apply_slope = (ctx.state.call % 8) == 0;
    let z = ctx.state.aux0;

    for i in 0..used {
        if ps.particles[i].ttl == 0 {
            ps.particles[i].ttl = rand16_lim(&mut ctx.state.rng, 500).wrapping_add(200);
            ps.particles[i].x =
                rand32_lim(&mut ctx.state.rng, max_x_u).min(i16::MAX as u32) as i16;
            ps.particles[i].y =
                rand32_lim(&mut ctx.state.rng, max_y_u).min(i16::MAX as u32) as i16;
            ps.particle_flags[i].collide = true;
        }
        let xnoise = (ps.particles[i].x as i32 / scale) as u16;
        let ynoise = (ps.particles[i].y as i32 / scale) as u16;
        let base_height = perlin8_3d(xnoise, ynoise, z);
        ps.particles[i].hue = base_height;
        if apply_slope {
            let xslope = (base_height as i32 - perlin8_3d(xnoise.wrapping_sub(10), ynoise, z) as i32)
                .clamp(-127, 127) as i8;
            let yslope = (base_height as i32 - perlin8_3d(xnoise, ynoise.wrapping_sub(10), z) as i32)
                .clamp(-127, 127) as i8;
            ps.apply_force_idx(i, xslope, yslope);
        }
    }

    let fric_interval = 16u32.saturating_sub((ctx.c2 >> 4) as u32).max(1);
    if ctx.state.call % fric_interval == 0 {
        ps.apply_friction_all(2);
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 313: PS Ballpit (`mode_particlepit`, ID 192).
fn mode_particlepit(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, true, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.set_gravity(8);
            ps.set_used_particles(170);
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_wrap_x(ctx.o1);
    ps.set_bounce_x(ctx.o2);
    ps.set_bounce_y(ctx.o3);
    ps.set_wall_hardness(ctx.c2.min(150));
    if ctx.c2 > 0 {
        ps.enable_particle_collisions(true, ctx.c2);
    } else {
        ps.enable_particle_collisions(false, 255);
    }

    let interval = 128u32.saturating_sub((ctx.intensity >> 1) as u32).max(1);
    if ctx.state.call % interval == 0 && ctx.intensity > 0 {
        let used = ps.used_particles.min(ps.particles.len());
        let max_x_u = ps.max_x.max(0) as u32;
        let spawn_y = ps.max_y.saturating_mul(2).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        for i in 0..used {
            if ps.particles[i].ttl == 0 {
                let ttl_base = 1500u32.saturating_sub((ctx.speed as u32) << 2);
                ps.particles[i].ttl = ttl_base
                    .saturating_add(rand16_lim(&mut ctx.state.rng, 500) as u32)
                    .min(u16::MAX as u32) as u16;
                ps.particles[i].x =
                    rand32_lim(&mut ctx.state.rng, max_x_u).min(i16::MAX as u32) as i16;
                ps.particles[i].y = spawn_y;
                ps.particles[i].vx = (rand16_lim(&mut ctx.state.rng, (ctx.speed >> 1) as u16)
                    as i32
                    - (ctx.speed >> 2) as i32)
                    .clamp(-127, 127) as i8;
                ps.particles[i].vy = map_i32(ctx.speed as i32, 0, 255, -5, -100) as i8;
                ps.particles[i].hue = rand8(&mut ctx.state.rng);
                ps.particle_flags[i].collide = true;
                ps.particles[i].sat = ctx.c3.wrapping_shl(3).wrapping_add(7);
                if ctx.c1 == 255 {
                    ps.per_particle_size = true;
                    let sz = rand16_lim(&mut ctx.state.rng, 255) as u8;
                    if let Some(adv) = ps.adv_part_props.as_mut() {
                        if i < adv.len() {
                            adv[i].size = sz;
                        }
                    }
                } else {
                    ps.set_particle_size(ctx.c1);
                    if let Some(adv) = ps.adv_part_props.as_mut() {
                        if i < adv.len() {
                            adv[i].size = ctx.c1;
                        }
                    }
                }
                break;
            }
        }
    }

    let friction = if ctx.speed < 50 {
        50 - ctx.speed as i32
    } else {
        1 + ctx.o1 as i32
    };
    if ctx.state.call % 6 == 0 {
        ps.apply_friction_all(friction);
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 314: PS Box (`mode_particlebox`, ID 193).
fn mode_particlebox(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, true, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_bounce_x(true);
            ps.set_bounce_y(true);
        }
        ctx.state.aux0 = rand16(&mut ctx.state.rng);
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_wall_hardness(ctx.c2.min(200));
    ps.enable_particle_collisions(true, ctx.c2.max(2));

    let max_particle_size = (ctx.width.saturating_mul(ctx.height) >> 2).min(255) as i32;
    let current_size = map_i32(ctx.c3.min(31) as i32, 0, 31, 0, max_particle_size).clamp(0, 255) as u8;
    let used_pct = (map_i32(ctx.intensity as i32, 0, 255, 2, 153)
        / (1 + (current_size as i32 >> 4)))
        .clamp(1, 255) as u8;
    ps.set_used_particles(used_pct);

    if ctx.c3 < 31 {
        ps.set_particle_size(current_size);
    } else {
        ps.per_particle_size = true;
    }

    let used = ps.used_particles.min(ps.particles.len());
    let max_x_lim = ps.max_x.clamp(0, u16::MAX as i32) as u16;
    let max_y_lim = ps.max_y.clamp(0, u16::MAX as i32) as u16;
    for i in 0..used {
        if ps.particles[i].ttl < 260 {
            ps.particles[i].ttl = 260;
            ps.particles[i].x =
                (rand16_lim(&mut ctx.state.rng, max_x_lim) as i32).min(i16::MAX as i32) as i16;
            ps.particles[i].y =
                (rand16_lim(&mut ctx.state.rng, max_y_lim) as i32).min(i16::MAX as i32) as i16;
            ps.particles[i].hue = rand8(&mut ctx.state.rng);
            ps.particle_flags[i].perpetual = true;
            ps.particle_flags[i].collide = true;
            let sz = rand8_lim(&mut ctx.state.rng, max_particle_size as u8);
            if let Some(adv) = ps.adv_part_props.as_mut() {
                if i < adv.len() {
                    adv[i].size = sz;
                }
            }
            break;
        }
    }

    let force_interval = ((255 - ctx.speed as u32) >> 6) + 1;
    if ctx.state.call % force_interval == 0 && ctx.speed > 0 {
        let increment = (ctx.speed as u16 >> 6) + 1;
        if ctx.o2 {
            let denom = ((400 - ctx.speed as i32) >> 3).max(1);
            let spd = tristate_square8((ctx.now_ms >> 7) as u8, 90, 15) as i32 / denom;
            ctx.state.aux0 = ctx.state.aux0.wrapping_add(spd as u16);
            if spd == 0 {
                ctx.state.aux0 = 190;
            }
        } else {
            ctx.state.aux0 = ctx.state.aux0.wrapping_sub(increment);
        }

        let (xgravity, mut ygravity) = if ctx.o1 {
            let xg = ((perlin8_1d(ctx.state.aux0) as i32 - 127) * ctx.c1 as i32) / 128;
            let yg = ((perlin8_1d(ctx.state.aux0.wrapping_add(10000)) as i32 - 127)
                * ctx.c1 as i32)
                / 128;
            (xg, yg)
        } else {
            let ang = ctx.state.aux0.wrapping_shl(8);
            let xg = (ctx.c1 as i32 * cos16_t(ang) as i32) / 0xFFFF;
            let yg = (ctx.c1 as i32 * sin16_t(ang) as i32) / 0xFFFF;
            (xg, yg)
        };
        if ctx.o3 && ygravity > 0 {
            ygravity = -ygravity;
        }
        ps.apply_force_all(xgravity.clamp(-127, 127) as i8, ygravity.clamp(-127, 127) as i8);
    }

    if (ctx.state.call & 0x0F) == 0 {
        ps.apply_friction_all(1);
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 315: PS Attractor (`mode_particleattractor`, ID 194).
fn mode_particleattractor(ctx: &mut SegFxCtx<'_>) {
    let source_settings = PsSettings2D::from_byte(0b0000_1100); // bounce_x | bounce_y

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, true, false) {
            fallback_static(ctx);
            return;
        }
        ctx.state.allocate_data(10);
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.sources[0].source.hue = rand8(&mut ctx.state.rng);
            ps.sources[0].source.vx = -7;
            ps.sources[0].source_flags.collide = true;
            ps.sources[0].source_flags.perpetual = true;
            ps.sources[0].max_life = 350;
            ps.sources[0].min_life = 50;
            ps.sources[0].var = 4;
            ps.set_wall_hardness(255);
            ps.set_wall_roughness(200);
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    if ctx.state.data.len() < 10 {
        ctx.state.allocate_data(10);
    }

    ps.update_system(ctx.width, ctx.height);
    ps.set_color_by_age(ctx.o1);
    ps.set_particle_size(ctx.c1 >> 1);
    ps.set_used_particles(map_i32(ctx.intensity as i32, 0, 255, 25, 190) as u8);

    let mut attractor = read_particle_2d(&ctx.state.data);
    let mut attractor_flags = crate::fx_particles::PsParticleFlags::default();
    attractor.ttl = 100;
    if ctx.o2 {
        if ctx.state.call % 3 == 0 {
            ps.particle_move_update(
                &mut attractor,
                &mut attractor_flags,
                Some(source_settings),
                None,
                &mut ctx.state.rng,
            );
        }
    } else {
        attractor.x = (ps.max_x >> 1).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        attractor.y = (ps.max_y >> 1).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    }
    if ctx.state.call == 0 {
        attractor.vx = ps.sources[0].source.vy;
        attractor.vy = ps.sources[0].source.vx;
    }
    write_particle_2d(&mut ctx.state.data, attractor);

    if ctx.c2 > 0 {
        ps.enable_particle_collisions(true, map_i32(ctx.c2 as i32, 1, 255, 120, 255) as u8);
    } else {
        ps.enable_particle_collisions(false, 255);
    }

    if ctx.state.call % 5 == 0 {
        ps.sources[0].source.hue = ps.sources[0].source.hue.wrapping_add(1);
    }

    ctx.state.aux0 = ctx.state.aux0.wrapping_add(256);
    {
        let mut src = ps.sources[0];
        let angle = if ctx.state.call % 2 == 0 {
            ctx.state.aux0
        } else {
            ctx.state.aux0.wrapping_add(0x7FFF)
        };
        ps.angle_emit(&mut src, angle, 12, &mut ctx.state.rng);
        ps.sources[0] = src;
    }

    let mut strength = ctx.speed;
    if ctx.audio.is_active() {
        strength = ((ctx.speed as u32 * ctx.audio.volume_smth as u32) >> 8) as u8;
    }
    let used = ps.used_particles.min(ps.particles.len());
    for i in 0..used {
        ps.point_attractor(i, attractor, strength, ctx.o3);
    }

    let fric_interval = (33i32 - ctx.c3 as i32).max(1) as u32;
    if ctx.state.call % fric_interval == 0 {
        ps.apply_friction_all(2);
    }

    {
        let mut src = ps.sources[0];
        ps.particle_move_update(
            &mut src.source,
            &mut src.source_flags,
            Some(source_settings),
            None,
            &mut ctx.state.rng,
        );
        ps.sources[0] = src;
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 316: PS Impact (`mode_particleimpact`, ID 195).
fn mode_particleimpact(ctx: &mut SegFxCtx<'_>) {
    const NUMBER_OF_SOURCES: usize = 8;
    let meteor_settings = PsSettings2D::from_byte(0b0010_1000); // bounce_y | use_gravity

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, NUMBER_OF_SOURCES, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.set_gravity(8);
            ps.set_bounce_y(true);
            ps.set_wall_roughness(220);
            let num_meteors = ps.num_sources.min(NUMBER_OF_SOURCES).min(ps.sources.len());
            for i in 0..num_meteors {
                ps.sources[i].source.ttl = rand16_lim(&mut ctx.state.rng, (10 * i) as u16);
                ps.sources[i].source.vy = 10;
            }
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_wrap_x(ctx.o1);
    ps.set_bounce_x(ctx.o2);
    ps.set_motion_blur(ctx.c3.wrapping_shl(3));
    let hardness = map_i32(ctx.c2 as i32, 0, 255, PS_P_MINSURFACEHARDNESS - 2, 255) as u8;
    ps.set_wall_hardness(hardness);
    ps.enable_particle_collisions(ctx.o3, hardness);

    let num_meteors = ps.num_sources.min(NUMBER_OF_SOURCES).min(ps.sources.len());
    let used = ps.used_particles.min(ps.particles.len());

    for i in 0..num_meteors {
        let mut src = ps.sources[i];
        let emit_particles: u32 = if src.source.vy < 0 {
            1
        } else if src.source.vy > 0 {
            0
        } else {
            src.source.vy = 10;
            let hi = (rand16_lim(&mut ctx.state.rng, (used >> 2).min(u16::MAX as usize) as u16) as i32).max(10);
            map_i32(ctx.intensity as i32, 0, 255, 10, hi).max(0) as u32
        };
        ps.sources[i] = src;
        for _ in 0..emit_particles {
            ps.spray_emit(src, &mut ctx.state.rng);
        }
    }

    let max_x_u = ps.max_x.max(0) as u32;
    let spawn_y = ps.max_y.saturating_add(PS_P_RADIUS << 2).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    let standby_lim = 768u32.saturating_sub((ctx.speed as u32) << 1) as u16;
    for i in 0..num_meteors {
        let mut src = ps.sources[i];
        if src.source.ttl > 0 {
            src.source.ttl -= 1;
            if src.source.vy < 0 {
                ps.apply_gravity_part(&mut src.source);
                ps.particle_move_update(
                    &mut src.source,
                    &mut src.source_flags,
                    Some(meteor_settings),
                    None,
                    &mut ctx.state.rng,
                );
                if (src.source.y as i32) < (PS_P_RADIUS << 1) {
                    src.source.vy = 0;
                    src.source.vx = 0;
                    src.source_flags.collide = true;
                    src.max_life = 1250;
                    src.min_life = 250;
                    src.source.ttl = rand16_lim(&mut ctx.state.rng, standby_lim).saturating_add(40);
                    src.vy = (ctx.c1 >> 2) as i8;
                    src.var = (ctx.c1 >> 2) as i8;
                }
            }
        } else if src.source.vy > 0 {
            src.source.y = spawn_y;
            src.source.x = rand32_lim(&mut ctx.state.rng, max_x_u).min(i16::MAX as u32) as i16;
            src.source.vy = -(rand16_lim(&mut ctx.state.rng, 30) as i32 + 30) as i8;
            src.source.vx = (rand16_lim(&mut ctx.state.rng, 50) as i32 - 25) as i8;
            src.source.hue = rand8(&mut ctx.state.rng);
            src.source.ttl = 500;
            src.source_flags.collide = false;
            src.max_life = 300;
            src.min_life = 100;
            src.vy = -9;
            src.var = 3;
        }
        ps.sources[i] = src;
    }

    for i in 0..used {
        if ps.particles[i].ttl > 5 {
            ps.particles[i].ttl -= 5;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 317: PS Waterfall (`mode_particlewaterfall`, ID 196).
fn mode_particlewaterfall(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 12, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_gravity(8);
            ps.set_kill_out_of_bounds(true);
            ps.set_motion_blur(190);
            ps.set_smear_blur(30);
            let n = ps.num_sources.min(ps.sources.len());
            for i in 0..n {
                ps.sources[i].source.hue = (i * 90) as u8;
                ps.sources[i].source_flags.collide = true;
                ps.sources[i].max_life = 400;
                ps.sources[i].min_life = 150;
            }
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_wrap_x(ctx.o1);
    ps.set_bounce_x(ctx.o2);
    ps.set_bounce_y(ctx.o3);
    ps.set_wall_hardness(ctx.c2);

    let num_sprays = ps
        .num_sources
        .min(ps.sources.len())
        .min((ps.max_x_pixel / 6).max(2) as usize)
        .max(1);

    if ctx.c2 > 0 {
        ps.enable_particle_collisions(true, ctx.c2);
    } else {
        ps.enable_particle_collisions(false, 255);
        ps.set_wall_hardness(120);
    }

    let hue_var = (ctx.c1 >> 1) as u16;
    for i in 0..num_sprays {
        let dh = 1u8.wrapping_add(rand16_lim(&mut ctx.state.rng, hue_var) as u8);
        ps.sources[i].source.hue = ps.sources[i].source.hue.wrapping_add(dh);
    }

    let interval = 12u32.saturating_sub((ctx.intensity >> 5) as u32).max(1);
    if ctx.state.call % interval == 0 && ctx.intensity > 0 {
        let max_pos = (ps.max_x_pixel - num_sprays as i32).saturating_mul(PS_P_RADIUS);
        let base_x = map_i32(ctx.c3.min(31) as i32, 0, 31, 0, max_pos);
        for i in 0..num_sprays {
            let mut src = ps.sources[i];
            src.vy = -((ctx.speed >> 3) as i8);
            src.source.x = base_x
                .saturating_add(i as i32 * PS_P_RADIUS * 2)
                .clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            src.source.y = ps
                .max_y
                .saturating_add(PS_P_RADIUS * (((i as i32) << 2) + 4))
                .clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            src.var = (ctx.c1 >> 3) as i8;
            ps.sources[i] = src;
            ps.spray_emit(src, &mut ctx.state.rng);
        }
    }

    if ctx.state.call % 20 == 0 {
        ps.apply_friction_all(1);
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 318: PS Spray (`mode_particlespray`, ID 197).
fn mode_particlespray(ctx: &mut SegFxCtx<'_>) {
    const HARDNESS: u8 = 200;

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.set_bounce_y(true);
            ps.set_motion_blur(200);
            ps.set_smear_blur(10);
            ps.sources[0].source.hue = rand8(&mut ctx.state.rng);
            ps.sources[0].source_flags.collide = true;
            ps.sources[0].var = 3;
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_bounce_x(!ctx.o2);
    ps.set_wrap_x(ctx.o2);
    ps.set_wall_hardness(HARDNESS);
    ps.set_gravity(if ctx.o1 { 8 } else { 0 });
    ps.enable_particle_collisions(ctx.o3, HARDNESS);

    let mut src = ps.sources[0];
    src.source.x = map_i32(ctx.c1 as i32, 0, 255, 0, ps.max_x).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    src.source.y = map_i32(ctx.c2 as i32, 0, 255, 0, ps.max_y).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    let angle = ((256i32.wrapping_sub(((ctx.c3 as i32) + 1) << 3)) << 8) as u16;

    if ctx.audio.is_active() {
        let vol_smth = ctx.audio.volume_smth as u32;
        let vol_raw = ctx.audio.volume as u32;
        src.min_life = 30;
        let interval = 11u32.saturating_sub(vol_smth / 25).max(1);
        if ctx.state.call % 20 == 0 || ctx.state.call % interval == 0 {
            src.max_life = ((vol_smth >> 1) + (ctx.intensity as u32 >> 1))
                .max(src.min_life as u32) as u16;
            src.var = (1 + ((vol_raw * ctx.speed as u32) >> 12)).min(127) as i8;
            let emit_speed = ((ctx.speed as u32 >> 2) + (vol_raw >> 3)) as i32;
            src.source.hue = src.source.hue.wrapping_add((vol_smth / 30) as u8);
            ps.angle_emit(&mut src, angle, emit_speed, &mut ctx.state.rng);
        }
    } else {
        let interval = 11u32.saturating_sub((ctx.intensity / 25) as u32).max(1);
        if ctx.state.call % interval == 0 {
            src.max_life = 300 + ctx.intensity as u16;
            src.min_life = 150 + ctx.intensity as u16;
            src.source.hue = src.source.hue.wrapping_add(1);
            ps.angle_emit(&mut src, angle, (ctx.speed >> 2) as i32, &mut ctx.state.rng);
        }
    }
    ps.sources[0] = src;

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 319: PS GEQ 2D (`mode_particleGEQ`, ID 198).
fn mode_particle_geq(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.set_used_particles(170);
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_wrap_x(ctx.o1);
    ps.set_bounce_x(ctx.o2);
    ps.set_bounce_y(ctx.o3);
    ps.set_wall_hardness(ctx.c2);
    ps.set_gravity(ctx.c3.min(31).wrapping_shl(2) as i8);

    let (_vol, _peak, _major_peak, fft) = ctx.audio_data();
    let binwidth = ((ps.max_x.max(0) as u32).saturating_add(1)) >> 4;
    let binwidth_u16 = binwidth.min(u16::MAX as u32) as u16;
    let threshold = 300u32.saturating_sub(ctx.intensity as u32);
    let used = ps.used_particles.min(ps.particles.len());
    let mut i = 0usize;

    for bin in 0..16usize {
        let f = fft[bin] as u32;
        let xposition = (binwidth * bin as u32 + (binwidth >> 1)) as i32;
        let emit_speed = ((f * ctx.speed as u32) >> 9).min(127) as u8;
        let mut emit_particles = 0u32;

        if f > threshold {
            emit_particles = 1;
        } else if f > 0 {
            let restvolume = ((threshold.saturating_sub(f)) >> 2) + 2;
            if (rand16(&mut ctx.state.rng) as u32) % restvolume == 0 {
                emit_particles = 1;
            }
        }

        while i < used && emit_particles > 0 {
            if ps.particles[i].ttl == 0 {
                let hi = emit_speed as i32
                    + rand16_lim(&mut ctx.state.rng, emit_speed as u16) as i32;
                let ttl = 20 + map_i32(ctx.intensity as i32, 0, 255, (emit_speed >> 1) as i32, hi).max(0);
                ps.particles[i].ttl = ttl.min(u16::MAX as i32) as u16;
                let px = xposition + rand16_lim(&mut ctx.state.rng, binwidth_u16) as i32
                    - (binwidth >> 1) as i32;
                ps.particles[i].x = px.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                ps.particles[i].y = 0;
                ps.particles[i].vx = (rand16_lim(&mut ctx.state.rng, (ctx.c1 >> 1) as u16) as i32
                    - (ctx.c1 >> 2) as i32)
                    .clamp(-127, 127) as i8;
                ps.particles[i].vy = emit_speed as i8;
                ps.particles[i].hue =
                    ((bin << 4) as i32 + rand16_lim(&mut ctx.state.rng, 17) as i32 - 8) as u8;
                emit_particles -= 1;
            }
            i += 1;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 320: PS GEQ Nova (`mode_particlecenterGEQ`, ID 199).
fn mode_particlecenter_geq(ctx: &mut SegFxCtx<'_>) {
    const NUMBER_OF_SOURCES: usize = 16;

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, NUMBER_OF_SOURCES, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            let num_sprays = ps.num_sources.min(NUMBER_OF_SOURCES).min(ps.sources.len());
            let cx = ((ps.max_x.saturating_add(1)) >> 1).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let cy = ((ps.max_y.saturating_add(1)) >> 1).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            for i in 0..num_sprays {
                ps.sources[i].source.x = cx;
                ps.sources[i].source.y = cy;
                ps.sources[i].source.hue = (i * 16) as u8;
                ps.sources[i].max_life = 400;
                ps.sources[i].min_life = 200;
            }
            ps.set_kill_out_of_bounds(true);
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    let num_sprays = ps.num_sources.min(NUMBER_OF_SOURCES).min(ps.sources.len()).max(1);

    let (_vol, _peak, _major_peak, fft) = ctx.audio_data();
    let threshold = 300u32.saturating_sub(ctx.intensity as u32);

    if ctx.o2 {
        ctx.state.aux0 = ctx.state.aux0.wrapping_add((ctx.c1 as u16) << 2);
    } else {
        ctx.state.aux0 = ctx.state.aux0.wrapping_sub((ctx.c1 as u16) << 2);
    }

    let angle_offset = (0xFFFFu32 / num_sprays as u32) as u16;
    let hue_interval = 32u32.saturating_sub((ctx.c2 >> 3) as u32).max(1);
    let mut j = rand16_lim(&mut ctx.state.rng, num_sprays as u16) as usize;

    for _ in 0..num_sprays {
        let mut src = ps.sources[j];
        if ctx.state.call % hue_interval == 0 && ctx.c2 > 0 {
            src.source.hue = src.source.hue.wrapping_add(1 + (ctx.c2 >> 4));
        }
        src.var = (ctx.c3 >> 2) as i8;
        let f = fft[j & 15] as u32;
        let emit_speed = (5 + ((f * (ctx.speed as u32 + 20)) >> 10)).min(127) as i32;
        let emit_angle = (j as u16).wrapping_mul(angle_offset).wrapping_add(ctx.state.aux0);

        let emit = if f > threshold {
            true
        } else if f > 0 {
            let restvolume = ((threshold.saturating_sub(f)) >> 2) + 2;
            (rand16(&mut ctx.state.rng) as u32) % restvolume == 0
        } else {
            false
        };
        if emit {
            ps.angle_emit(&mut src, emit_angle, emit_speed, &mut ctx.state.rng);
        }
        ps.sources[j] = src;
        j = (j + 1) % num_sprays;
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 321: PS Ghost Rider (`mode_particleghostrider`, ID 200).
fn mode_particleghostrider(ctx: &mut SegFxCtx<'_>) {
    const MAX_ANGLE_STEP: i32 = 2200;
    let mut ghost_settings = PsSettings2D::from_byte(0b0000_0011); // wrap_x | wrap_y

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, false, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.sources[0].max_life = 260;
            ps.sources[0].min_life = 250;
            let max_x_lim = ps.max_x.clamp(0, u16::MAX as i32) as u16;
            let max_y_lim = ps.max_y.clamp(0, u16::MAX as i32) as u16;
            ps.sources[0].source.x =
                (rand16_lim(&mut ctx.state.rng, max_x_lim) as i32).min(i16::MAX as i32) as i16;
            ps.sources[0].source.y =
                (rand16_lim(&mut ctx.state.rng, max_y_lim) as i32).min(i16::MAX as i32) as i16;
        }
        let init_step =
            rand16_lim(&mut ctx.state.rng, MAX_ANGLE_STEP as u16) as i32 - (MAX_ANGLE_STEP >> 1);
        ctx.state.step = init_step as u32;
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    if ctx.intensity > 0 {
        let mut st = ctx.state.step as i32;
        if ctx.state.aux1 != 0 {
            st = st.wrapping_add((ctx.intensity >> 3) as i32);
            if st > MAX_ANGLE_STEP {
                ctx.state.aux1 = 0;
            }
        } else {
            st = st.wrapping_sub((ctx.intensity >> 3) as i32);
            if st < -MAX_ANGLE_STEP {
                ctx.state.aux1 = 1;
            }
        }
        ctx.state.step = st as u32;
    }

    ps.update_system(ctx.width, ctx.height);
    ps.set_motion_blur(ctx.c1);
    ps.sources[0].var = (ctx.c3 >> 1) as i8;

    let used = ps.used_particles.min(ps.particles.len());
    if ctx.o1 {
        let base_hue = ps.sources[0].source.hue;
        for i in 0..used {
            ps.particles[i].hue = base_hue.wrapping_add((ps.particles[i].ttl << 2) as u8);
        }
    }

    ghost_settings.bounce_x = ctx.o2;
    ghost_settings.bounce_y = ctx.o2;

    ctx.state.aux0 = ctx.state.aux0.wrapping_add(ctx.state.step as i32 as u16);
    let emit_angle = ctx.state.aux0.wrapping_add(32767);
    let speed = map_i32(ctx.speed as i32, 0, 255, 12, 64);

    let mut src = ps.sources[0];
    src.source.vx = ((cos16_t(ctx.state.aux0) as i32 * speed) / 32767).clamp(-127, 127) as i8;
    src.source.vy = ((sin16_t(ctx.state.aux0) as i32 * speed) / 32767).clamp(-127, 127) as i8;
    src.source.ttl = 500;
    ps.particle_move_update(
        &mut src.source,
        &mut src.source_flags,
        Some(ghost_settings),
        None,
        &mut ctx.state.rng,
    );

    if used > 0 {
        let last = used - 1;
        ps.particles[last].x = src.source.x;
        ps.particles[last].y = src.source.y;
        ps.particles[last].ttl = 255;
        ps.particles[last].sat = 0;
    }

    ps.angle_emit(&mut src, emit_angle, speed, &mut ctx.state.rng);
    ps.angle_emit(&mut src, emit_angle, speed, &mut ctx.state.rng);

    let hue_interval = 11u32.saturating_sub((ctx.c2 / 25) as u32).max(1);
    if ctx.state.call % hue_interval == 0 {
        src.source.hue = src.source.hue.wrapping_add(1);
    }
    if ctx.c2 > 190 {
        src.source.hue = src.source.hue.wrapping_add((ctx.c2 - 190) >> 2);
    }
    ps.sources[0] = src;

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 322: PS Blobs (`mode_particleblobs`, ID 201).
fn mode_particleblobs(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, true, true) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.set_bounce_x(true);
            ps.set_bounce_y(true);
            ps.set_wall_hardness(255);
            ps.set_wall_roughness(255);
            ps.set_collision_hardness(255);
            ps.per_particle_size = true;
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_used_particles(map_i32(ctx.intensity as i32, 0, 255, 25, 128) as u8);
    ps.enable_particle_collisions(ctx.o2, 255);

    let used = ps.used_particles.min(ps.particles.len());
    let max_x_u = ps.max_x.max(0) as u32;
    let max_y_lim = ps.max_y.clamp(0, u16::MAX as i32) as u16;
    let speed_changed = ctx.state.aux0 != ctx.speed as u16;
    let size_changed = ctx.state.aux1 != ctx.c1 as u16;
    let spd_half = (ctx.speed >> 1) as u16;
    let spd_qtr = (ctx.speed >> 2) as i32;
    let life_lim = ((ctx.c2 as u16) << 3).saturating_add(100);

    for i in 0..used {
        let dead = ps.particles[i].ttl == 0;
        if speed_changed || dead {
            ps.particles[i].vx =
                (rand16_lim(&mut ctx.state.rng, spd_half) as i32 - spd_qtr).clamp(-127, 127) as i8;
            ps.particles[i].vy =
                (rand16_lim(&mut ctx.state.rng, spd_half) as i32 - spd_qtr).clamp(-127, 127) as i8;
        }
        if size_changed || dead {
            let maxsz = (60u32
                + (ctx.c1 as u32 >> 1)
                + rand16_lim(&mut ctx.state.rng, (ctx.c1 >> 2) as u16) as u32)
                .min(255) as u8;
            if let Some(adv_sz) = ps.adv_part_size.as_mut() {
                if i < adv_sz.len() {
                    adv_sz[i].maxsize = maxsz;
                }
            }
        }
        if dead {
            ps.particles[i].ttl = rand16_lim(&mut ctx.state.rng, life_lim).saturating_add(300);
            ps.particles[i].x =
                rand32_lim(&mut ctx.state.rng, max_x_u).min(i16::MAX as u32) as i16;
            ps.particles[i].y =
                (rand16_lim(&mut ctx.state.rng, max_y_lim) as i32).min(i16::MAX as i32) as i16;
            ps.particles[i].hue = rand8(&mut ctx.state.rng);
            ps.particle_flags[i].collide = true;
            if let Some(adv) = ps.adv_part_props.as_mut() {
                if i < adv.len() {
                    adv[i].size = 0;
                }
            }
            if let Some(adv_sz) = ps.adv_part_size.as_mut() {
                if i < adv_sz.len() {
                    adv_sz[i].asymmetry = rand16_lim(&mut ctx.state.rng, 220) as u8;
                    adv_sz[i].asymdir = rand16_lim(&mut ctx.state.rng, 255) as u8;
                    adv_sz[i].grow = true;
                    adv_sz[i].growspeed = 1 + rand16_lim(&mut ctx.state.rng, 9) as u8;
                    adv_sz[i].shrinkspeed = 1 + rand16_lim(&mut ctx.state.rng, 9) as u8;
                    adv_sz[i].wobblespeed = 1 + rand16_lim(&mut ctx.state.rng, 3) as u8;
                }
            }
        }
        if let Some(adv_sz) = ps.adv_part_size.as_mut() {
            if i < adv_sz.len() {
                adv_sz[i].pulsate = ctx.o3;
                adv_sz[i].wobble = ctx.o1;
            }
        }
    }

    ctx.state.aux0 = ctx.speed as u16;
    ctx.state.aux1 = ctx.c1 as u16;

    if ctx.audio.is_active() && ctx.o3 {
        let vol_smth = ctx.audio.volume_smth;
        if let (Some(adv), Some(adv_sz)) = (ps.adv_part_props.as_mut(), ps.adv_part_size.as_mut()) {
            let count = used.min(adv.len()).min(adv_sz.len());
            for i in 0..count {
                if ps.particles[i].ttl == 0 {
                    continue;
                }
                let scaled = ((adv_sz[i].maxsize as u16 * vol_smth as u16) / 255) as u8;
                let next_size = scaled.max(1);
                adv[i].size = next_size;
                // Avoid killing active shrinking blobs when volume drops near silence.
                if adv_sz[i].shrink && next_size <= 16 {
                    adv_sz[i].shrink = false;
                    adv_sz[i].grow = true;
                }
            }
        }
    }

    ps.set_motion_blur(ctx.c3.wrapping_shl(3).wrapping_add(7));

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

/// 338: PS Galaxy (`mode_particlegalaxy`, ID 217).
fn mode_particlegalaxy(ctx: &mut SegFxCtx<'_>) {
    let source_settings = PsSettings2D::from_byte(0b0000_1100); // bounce_x | bounce_y

    if ctx.state.call == 0 {
        if !init_ps2d(ctx, 1, true, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps2d.as_mut() {
            ps.sources[0].source.vx = -4;
            ps.sources[0].source.x = (ps.max_x >> 1).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            ps.sources[0].source.y = (ps.max_y >> 1).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            ps.sources[0].source_flags.perpetual = true;
            ps.sources[0].max_life = 4000;
            ps.sources[0].min_life = 800;
            ps.sources[0].source.hue = rand8(&mut ctx.state.rng);
            ps.set_wall_hardness(255);
            ps.set_wall_roughness(200);
        }
    }

    let Some(mut ps) = ctx.state.ps2d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.width, ctx.height);
    ps.set_particle_size(ctx.c1);
    ps.set_motion_blur(if ctx.o3 { 250 } else { 0 });

    let hue_interval = ((33i32 - ctx.c3 as i32) >> 1).max(1) as u32;
    if ctx.state.call % hue_interval == 0 {
        ps.sources[0].source.hue = ps.sources[0].source.hue.wrapping_add(2);
    }

    if rand8(&mut ctx.state.rng) < 10u8.saturating_add(ctx.intensity >> 1) {
        let src = ps.sources[0];
        ps.spray_emit(src, &mut ctx.state.rng);
    }

    if (ctx.state.call & 0x03) == 0 {
        let mut src = ps.sources[0];
        ps.particle_move_update(
            &mut src.source,
            &mut src.source_flags,
            Some(source_settings),
            None,
            &mut ctx.state.rng,
        );
        ps.sources[0] = src;
    }

    let center_x = ps.max_x >> 1;
    let center_y = ps.max_y >> 1;
    if ctx.o2 {
        ps.set_kill_out_of_bounds(true);
        ps.sources[0].var = 7;
        ps.sources[0].source.x = center_x.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        ps.sources[0].source.y = center_y.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    } else {
        ps.set_kill_out_of_bounds(false);
        ps.sources[0].var = 1;
    }

    let dist_map_max = ((ps.max_x.saturating_add(ps.max_y)) >> 2).max(21);
    let used = ps.used_particles.min(ps.particles.len());
    for i in 0..used {
        if ps.particles[i].ttl == 0 {
            continue;
        }
        let dx = center_x - ps.particles[i].x as i32;
        let dy = center_y - ps.particles[i].y as i32;
        let dist_sq = ((dx as i64 * dx as i64) + (dy as i64 * dy as i64)).min(u32::MAX as i64) as u32;
        let distance = (sqrt32_bw(dist_sq) as i32).max(20);

        if ctx.o2 {
            let speed_factor = 1i64 + (1i64 + (ctx.speed as i64 >> 1)) * distance as i64;
            let nx = ps.particles[i].x as i32
                + ((-speed_factor * dx as i64) / 400_000) as i32
                - (dy >> 6);
            let ny = ps.particles[i].y as i32
                + ((-speed_factor * dy as i64) / 400_000) as i32
                + (dx >> 6);
            ps.particles[i].x = nx.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            ps.particles[i].y = ny.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        } else {
            let speed_factor = 2i64 + (((50i64 + ctx.speed as i64) << 6) / distance as i64);
            let temp_vx = -speed_factor * dy as i64;
            let temp_vy = speed_factor * dx as i64;
            let denom = (distance - 19).max(1) as i64;
            let vxc = ((dx as i64) << 9) / denom;
            let vyc = ((dy as i64) << 9) / denom;
            let nx = ps.particles[i].x as i32 + ((temp_vx + vxc) / 1024) as i32;
            let ny = ps.particles[i].y as i32 + ((temp_vy + vyc) / 1024) as i32;
            ps.particles[i].x = nx.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            ps.particles[i].y = ny.clamp(i16::MIN as i32, i16::MAX as i32) as i16;

            if distance < 128 {
                if ps.particles[i].ttl > 3 {
                    ps.particles[i].ttl -= 4;
                }
                ps.particles[i].sat = (distance << 1).min(255) as u8;
            }
        }

        if ctx.c3 == 31 {
            ps.particles[i].hue = (ps.particles[i].ttl >> 2) as u8;
        } else if ctx.c3 == 0 {
            ps.particles[i].hue = map_i32(distance, 20, dist_map_max, 0, 180).clamp(0, 255) as u8;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps2d = Some(ps);
}

// ============================================================================
// 1D Particle System Effects (323..=337)
// ============================================================================

/// 323: PS DripDrop (`mode_particleDrip`, ID 202).
fn mode_particle_drip(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 4, 255, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.sources[0].source.hue = rand8(&mut ctx.state.rng);
        }
        ctx.state.aux1 = 0xFFFF;
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_bounce(true);
    ps.set_wall_hardness(50);
    ps.set_motion_blur(ctx.c2);
    ps.set_gravity((ctx.c3 >> 1) as i8);
    ps.set_particle_size(if ctx.o3 { 1 } else { 0 });
    ps.enable_particle_collisions(ctx.o2, 255);

    ps.sources[0].source_flags.collide = false;
    if ctx.o1 {
        if ctx.c1 == 0 {
            ps.set_bounce(false);
        }
        ps.sources[0].var = 5;
        ps.sources[0].v = -((8 + (ctx.speed >> 2)) as i8);
        ps.sources[0].min_life = 30;
        ps.sources[0].max_life = 200;
        ps.sources[0].source.x = rand32_lim(&mut ctx.state.rng, ps.max_x.max(0) as u32) as i32;
    } else {
        ps.sources[0].var = 0;
        ps.sources[0].v = -((ctx.speed >> 1) as i8);
        ps.sources[0].min_life = 3000;
        ps.sources[0].max_life = 3000;
        ps.sources[0].source.x = ps.max_x.saturating_sub(PS_P_RADIUS_1D);
    }

    if ctx.state.data.len() < 4 {
        ctx.state.allocate_data(4);
    }
    if ctx.state.call == 0 || ctx.state.aux1 != ctx.intensity as u16 {
        write_u32(&mut ctx.state.data, 0, ctx.state.call);
    }
    ctx.state.aux1 = ctx.intensity as u16;

    let next_call = read_u32(&ctx.state.data, 0);
    if (ctx.state.call.wrapping_sub(next_call) as i32) >= 0 {
        let interval = 300u32 / (ctx.intensity as u32 + 1);
        let delay = interval
            .saturating_add(rand32_lim(&mut ctx.state.rng, interval + 5))
            .clamp(1, u16::MAX as u32);
        write_u32(&mut ctx.state.data, 0, ctx.state.call.wrapping_add(delay));
        ps.sources[0].source.hue = rand8(&mut ctx.state.rng);
        let src = ps.sources[0];
        ps.spray_emit(src, &mut ctx.state.rng);
    }

    let used = ps.used_particles.min(ps.particles.len());
    let fast_mode = ctx.speed > 200;
    for i in 0..used {
        if ps.particles[i].ttl > 0 {
            if !ps.particle_flags[i].collide {
                if ps.particles[i].x < (PS_P_RADIUS_1D << 1) {
                    if ps.particles[i].ttl > 120 {
                        ps.particles[i].ttl = 120;
                    }
                    if ctx.c1 > 0 {
                        let drop_hue = ps.particles[i].hue;
                        ps.particles[i].ttl = 0;
                        let mut src = ps.sources[0];
                        src.max_life = 160;
                        src.min_life = 40;
                        src.var = (10 + (ctx.c1 >> 3)) as i8;
                        src.v = 0;
                        src.source.hue = drop_hue;
                        src.source.x = PS_P_RADIUS_1D;
                        src.source_flags.collide = true;
                        ps.sources[0] = src;
                        let splash_count = 2 + (ctx.c1 as u32 >> 2);
                        for _ in 0..splash_count {
                            ps.spray_emit(src, &mut ctx.state.rng);
                        }
                    }
                }
            } else {
                ps.particles[i].ttl -= 1;
            }
        }
        if ctx.o1 && ps.particles[i].hue < 245 {
            ps.particles[i].hue = ps.particles[i].hue.saturating_add(8);
        }
        if fast_mode {
            let mut part = ps.particles[i];
            let mut flags = ps.particle_flags[i];
            ps.particle_move_update(&mut part, &mut flags, None, None);
            ps.particles[i] = part;
            ps.particle_flags[i] = flags;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 324: PS Pinball (`mode_particlePinball`, ID 203).
fn mode_particle_pinball(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 128, true) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.sources[0].source_flags.collide = true;
            ps.sources[0].source.x = -1000;
        }
        ctx.state.aux0 = 1;
        ctx.state.aux1 = 5000;
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_gravity(map_i32(ctx.c3.min(31) as i32, 0, 31, 0, 8) as i8);
    ps.set_bounce(true);
    ps.set_motion_blur(ctx.c2);
    ps.enable_particle_collisions(ctx.o1, 255);
    ps.set_color_by_position(ctx.o3);

    let div = 1 + if ctx.o2 { ctx.c1 as i32 >> 5 } else { 0 };
    let mut max_particles = 20i32.max(ctx.intensity as i32 / div);
    if ctx.c1 < 255 {
        ps.set_particle_size(ctx.c1);
    } else {
        ps.per_particle_size = true;
        max_particles = max_particles.saturating_mul(2);
    }
    ps.set_used_particles(max_particles.clamp(1, 255) as u8);

    let used = ps.used_particles.min(ps.particles.len()).max(1);
    let settings_sum = hash_settings_u16(&[
        ctx.speed as u16,
        ctx.intensity as u16,
        ctx.o2 as u16,
        ctx.c1 as u16,
        ctx.c3 as u16,
        used as u16,
    ]);
    let update_balls = ctx.state.call == 0 || ctx.state.aux1 != settings_sum;
    if update_balls {
        ctx.state.step = ctx.state.call;
        ps.sources[0].max_life = if ctx.c3 != 0 { 1000 } else { 0xFFFF };
        ps.sources[0].min_life = ps.sources[0].max_life >> 1;
    }

    if ctx.o2 {
        ps.set_gravity(0);
        ps.set_wall_hardness(255);
        let max_x_lim = ps.max_x.clamp(0, u16::MAX as i32) as u16;
        let mut speed_sum = 0i32;
        for i in 0..used {
            ps.particles[i].ttl = 500;
            if update_balls {
                ps.particle_flags[i].collide = true;
                if ps.particles[i].x == 0 {
                    ps.particles[i].x = rand16_lim(&mut ctx.state.rng, max_x_lim) as i32;
                    ps.particles[i].vx = if (rand16(&mut ctx.state.rng) & 1) != 0 {
                        1
                    } else {
                        -1
                    };
                }
                ps.particles[i].hue = rand8(&mut ctx.state.rng);
                if let Some(adv) = ps.adv_part_props.as_mut() {
                    if i < adv.len() {
                        adv[i].sat = 255;
                        adv[i].size = rand8(&mut ctx.state.rng);
                    }
                }
            }
            speed_sum += (ps.particles[i].vx as i32).abs();
        }
        let avg_speed = speed_sum / used as i32;
        let set_speed = 2 + (ctx.speed as i32 >> 2);
        if avg_speed < set_speed {
            for _ in 0..(set_speed - avg_speed) {
                let idx = rand16_lim(&mut ctx.state.rng, used.min(u16::MAX as usize) as u16) as usize;
                let vx = ps.particles[idx].vx as i32;
                if vx.abs() < PS_P_MAXSPEED {
                    ps.particles[idx].vx = (vx + if vx >= 0 { 1 } else { -1 }).clamp(-127, 127) as i8;
                }
            }
        } else if avg_speed > set_speed + 8 {
            ps.apply_friction_all(1);
        }
    } else {
        ps.set_wall_hardness(220);
        ps.sources[0].var = (ctx.speed >> 3) as i8;
        let newspeed = (2 + (ctx.speed as i32 >> 1) - (ctx.speed as i32 >> 3)).clamp(-127, 127) as i8;
        ps.sources[0].v = newspeed;

        let ground_thresh = PS_P_RADIUS_1D + ctx.c1 as i32;
        for i in 0..used {
            if ps.particles[i].ttl < 50 {
                ps.particles[i].ttl = 0;
            } else if ps.particles[i].vx == 0 && ps.particles[i].x < ground_thresh {
                ps.particles[i].ttl = ps.particles[i].ttl.saturating_sub(50);
            }
            if update_balls && ctx.c3 == 0 {
                ps.particles[i].vx = if ps.particles[i].vx > 0 {
                    newspeed
                } else {
                    newspeed.wrapping_neg()
                };
            }
        }

        if ctx.state.call > ctx.state.step {
            let interval = (260i32 - ctx.intensity as i32).max(1) as u32;
            let jitter = rand16_lim(&mut ctx.state.rng, interval.min(u16::MAX as u32) as u16) as u32;
            ctx.state.step = ctx.state.step.wrapping_add(interval.saturating_add(jitter));
            ps.sources[0].source.hue = rand8(&mut ctx.state.rng);
            ps.sources[0].sat = 255;
            ps.sources[0].size = rand8(&mut ctx.state.rng);
            let src = ps.sources[0];
            ps.spray_emit(src, &mut ctx.state.rng);
        }
    }

    ctx.state.aux1 = settings_sum;

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 325: PS Dancing Shadows (`mode_particleDancingShadows`, ID 204).
fn mode_particle_dancing_shadows(ctx: &mut SegFxCtx<'_>) {
    const SPOT_TYPE_SOLID: u16 = 0;
    const SPOT_TYPE_GRADIENT: u16 = 1;
    const SPOT_TYPE_2X_GRADIENT: u16 = 2;
    const SPOT_TYPE_2X_DOT: u16 = 3;
    const SPOT_TYPE_3X_DOT: u16 = 4;
    const SPOT_TYPE_4X_DOT: u16 = 5;
    const SPOT_TYPES_COUNT: u16 = 6;

    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 255, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.sources[0].max_life = 1000;
            ps.sources[0].min_life = 1000;
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_motion_blur(ctx.c1);
    ps.set_smear_blur(if ctx.o1 { 120 } else { 0 });
    ps.set_particle_size(if ctx.o3 { 1 } else { 0 });
    ps.set_color_by_position(ctx.o2);
    ps.set_used_particles(map_i32(ctx.intensity as i32, 0, 255, 10, 255) as u8);

    let used = ps.used_particles.min(ps.particles.len());
    let hue_interval = (32u32 / (1 + (ctx.c2 as u32 >> 3))).max(1);
    let hue_step = 2 + (ctx.c2 >> 5);
    let speed_changed = ctx.state.aux0 != ctx.speed as u16;
    let new_vx = (ctx.speed >> 3) as i8;
    let mut dead_particles = 0u32;

    for i in 0..used {
        if (ctx.state.call & 0x07) == 0 && ps.particle_flags[i].outofbounds {
            if (ps.particles[i].vx as i64 * ps.particles[i].x as i64) > 0 {
                ps.particles[i].ttl = 0;
            }
        }
        ps.particle_flags[i].perpetual = true;
        if ctx.state.call % hue_interval == 0 {
            ps.particles[i].hue = ps.particles[i].hue.wrapping_add(hue_step);
        }
        if speed_changed {
            ps.particles[i].vx = if ps.particles[i].vx > 0 {
                new_vx
            } else {
                new_vx.wrapping_neg()
            };
        }
        if ps.particles[i].ttl == 0 {
            dead_particles += 1;
        }
    }
    ctx.state.aux0 = ctx.speed as u16;

    let min_dead = 5.min(used.saturating_sub(1)) as u32;
    if (dead_particles > min_dead || (used == 1 && dead_particles > 0))
        && (ctx.state.call & 0x03) == 0
    {
        let spot_type = rand16_lim(&mut ctx.state.rng, SPOT_TYPES_COUNT);
        let mut speed = (2
            + rand16_lim(&mut ctx.state.rng, 2 + (ctx.speed >> 1) as u16) as i32
            + (ctx.speed >> 4) as i32)
            .min(127) as i8;
        let width = rand16_range(&mut ctx.state.rng, 1, 10) as i32;
        let mut position = if (next_hw_rand(&mut ctx.state.rng) & 1) != 0 {
            speed = speed.wrapping_neg();
            ps.max_x_pixel
        } else {
            -width
        };

        ps.sources[0].v = speed;
        ps.sources[0].source.hue = rand8(&mut ctx.state.rng);

        let mut i = 0i32;
        while i < width {
            let mut ttl: u16 = 300;
            if width > 1 {
                match spot_type {
                    SPOT_TYPE_SOLID => {}
                    SPOT_TYPE_GRADIENT => {
                        let w = cubicwave8(map_i32(i, 0, width - 1, 0, 255) as u8) as u16;
                        ttl = (w * w) >> 8;
                    }
                    SPOT_TYPE_2X_GRADIENT => {
                        let w = cubicwave8((2 * map_i32(i, 0, width - 1, 0, 255)) as u8) as u16;
                        ttl = (w * w) >> 8;
                    }
                    SPOT_TYPE_2X_DOT => {
                        if i > 0 {
                            position += 1;
                        }
                        i += 1;
                    }
                    SPOT_TYPE_3X_DOT => {
                        if i > 0 {
                            position += 2;
                        }
                        i += 2;
                    }
                    SPOT_TYPE_4X_DOT => {
                        if i > 0 {
                            position += 3;
                        }
                        i += 3;
                    }
                    _ => {}
                }
            }
            ps.sources[0].source.x = position.saturating_mul(PS_P_RADIUS_1D);
            let src = ps.sources[0];
            let part_idx = ps.spray_emit(src, &mut ctx.state.rng);
            if part_idx >= 0 {
                ps.particles[part_idx as usize].ttl = ttl;
            }
            position += 1;
            i += 1;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 326: PS Fireworks 1D (`mode_particleFireworks1D`, ID 205).
fn mode_particle_fireworks_1d(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 4, 150, true) {
            fallback_static(ctx);
            return;
        }
        ctx.state.allocate_data(4);
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.sources[0].source_flags.custom1 = true;
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    if ctx.state.data.len() < 4 {
        ctx.state.allocate_data(4);
    }
    let mut force_counter = ctx.state.data[0];

    ps.update_system(ctx.len);
    ps.set_motion_blur(ctx.c2);
    let gravity = 1 + (ctx.speed as i32 >> 3);
    ps.set_gravity(if ctx.speed != 0 { gravity as i8 } else { 0 });
    if ctx.o3 {
        ps.per_particle_size = true;
    } else {
        ps.set_particle_size(0);
    }

    let mut src = ps.sources[0];
    if src.source_flags.custom1 {
        src.source.ttl = src.source.ttl.wrapping_sub(1);
        if src.source.ttl == 0 {
            ctx.state.aux0 = if rand8(&mut ctx.state.rng) < ctx.c1 { 1 } else { 0 };
            src.source_flags.custom1 = false;
            src.source.hue = rand8(&mut ctx.state.rng);
            src.var = if ctx.o2 { 10 } else { 0 };
            src.v = if ctx.o2 { -10 } else { 0 };
            src.min_life = 180;
            src.max_life = if ctx.o2 { 700 } else { 240 };
            src.source.x = (ctx.state.aux0 as i32).saturating_mul(ps.max_x);
            let half_max = (ps.max_x >> 1).max(0) as u32;
            let dist = (ps.max_x >> 2).max(0) as u32 + rand32_lim(&mut ctx.state.rng, half_max);
            let speed_term = ((gravity as u32).saturating_mul(dist)) >> 4;
            let speed = (speed_term as f32).sqrt().min(127.0) as i8;
            src.source.vx = speed;
            src.source.ttl = 4000;
            src.sat = 30;
            src.source_flags.reversegrav = false;

            if ctx.state.aux0 != 0 {
                src.source_flags.reversegrav = true;
                src.source.vx = src.source.vx.wrapping_neg();
                src.v = src.v.wrapping_neg();
            }
        }
    } else {
        let (rocket_gravity, current_speed) = if ctx.state.aux0 != 0 {
            (gravity, -(src.source.vx as i32))
        } else {
            (-gravity, src.source.vx as i32)
        };
        ps.apply_force_part(&mut src.source, rocket_gravity as i8, &mut force_counter);
        ps.particle_move_update(&mut src.source, &mut src.source_flags, None, None);
        ps.particle_move_update(&mut src.source, &mut src.source_flags, None, None);
        let rocket_height = if ctx.state.aux0 != 0 {
            (ps.max_x - src.source.x).max(0)
        } else {
            src.source.x.max(0)
        };

        if current_speed < 0 && src.source.ttl > 50 {
            src.source.ttl = (50 - gravity).max(1) as u16;
        }
        if src.source.ttl < 2 {
            src.source_flags.custom1 = true;
            let denom = (ps.max_x.max(1) as i64) << 2;
            let num = ((ps.max_x >> 1) as i64 + rocket_height as i64)
                * (20 + ((ctx.intensity as i64) << 1));
            src.var = (5 + num / denom).clamp(0, 127) as i8;
            src.min_life = 1200;
            src.max_life = 2600;
            let wait_lim = 64u16.saturating_sub((ctx.speed >> 2) as u16);
            src.source.ttl = 100 + rand16_lim(&mut ctx.state.rng, wait_lim);
            src.sat = if ctx.c3 < 16 {
                10 + (ctx.c3 << 4)
            } else {
                255
            };
            src.size = if ctx.o3 {
                rand16_lim(&mut ctx.state.rng, ctx.intensity as u16) as u8
            } else {
                0
            };
            let mut explosion_size = (8
                + (ps.max_x_pixel.max(0) >> 2)
                + (src.source.x.max(0) >> (PS_P_RADIUS_SHIFT_1D - 1))) as u32;
            let bonus_lim = ((explosion_size.saturating_mul(ctx.intensity as u32)) >> 8)
                .min(u16::MAX as u32) as u16;
            explosion_size = explosion_size.saturating_add(rand16_lim(&mut ctx.state.rng, bonus_lim) as u32);
            ps.set_color_by_age(false);
            ps.set_color_by_position(false);
            for _ in 0..explosion_size {
                let idx = ps.spray_emit(src, &mut ctx.state.rng);
                if idx < 0 {
                    break;
                }
                let ui = idx as usize;
                if ctx.c3 > 23 {
                    if ctx.c3 == 31 {
                        ps.set_color_by_age(ctx.o1);
                        ps.set_color_by_position(!ctx.o1);
                    } else {
                        let span = 16 + rand16_lim(&mut ctx.state.rng, 200) as i32;
                        let h = map_i32(
                            (ps.particles[ui].vx as i32).abs(),
                            0,
                            (src.var as i32).max(1),
                            0,
                            span,
                        ) as u8;
                        ps.particles[ui].hue = h.wrapping_add(src.source.hue);
                    }
                } else if ctx.o1 {
                    src.source.hue = rand8(&mut ctx.state.rng);
                }
            }
        }
    }
    ps.sources[0] = src;
    ctx.state.data[0] = force_counter;

    if (ctx.state.call & 0x01) == 0 && !ps.sources[0].source_flags.custom1 {
        let s = ps.sources[0];
        ps.spray_emit(s, &mut ctx.state.rng);
    }
    if (ctx.state.call & 0x03) == 0 {
        ps.apply_friction_all(1);
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }

    let used = ps.used_particles.min(ps.particles.len());
    for i in 0..used {
        ps.particles[i].ttl = ps.particles[i].ttl.saturating_sub(20);
    }
    ctx.state.ps1d = Some(ps);
}

/// 327: PS Sparkler (`mode_particleSparkler`, ID 206).
fn mode_particle_sparkler(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 16, 128, true) {
            fallback_static(ctx);
            return;
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    let sparkler_settings = PsSettings1D {
        wrap: !ctx.o2,
        bounce: ctx.o2,
        ..Default::default()
    };

    let total_sources = ps.num_sources.min(ps.sources.len()).max(1);
    ps.set_motion_blur(ctx.c2);
    ps.set_particle_size(if ctx.o3 { 60 } else { 0 });

    let max_x_u = ps.max_x.max(0) as u32;
    let spd = (ctx.speed >> 1) as i8;
    for i in 0..total_sources {
        let mut src = ps.sources[i];
        src.source.hue = rand8(&mut ctx.state.rng);
        src.var = if ctx.o1 {
            (ctx.intensity >> 3) as i8
        } else {
            0
        };
        src.min_life = 150 + ctx.intensity as u16;
        src.max_life = 250 + ((ctx.intensity as u16) << 1);
        src.source.vx = if src.source.vx > 0 {
            spd
        } else {
            spd.wrapping_neg()
        };
        src.source.ttl = 400;
        src.sat = ctx.c1;
        if ctx.speed == 255 {
            src.source.x = rand32_lim(&mut ctx.state.rng, max_x_u) as i32;
        } else {
            ps.particle_move_update(
                &mut src.source,
                &mut src.source_flags,
                Some(sparkler_settings),
                None,
            );
        }
        ps.sources[i] = src;
    }

    let num_sparklers = total_sources.min(1 + (ctx.c3 as usize >> 1)).max(1);
    if ctx.state.aux0 != ctx.c3 as u16 {
        let span = ps.max_x.max(1);
        let base_x = ps.sources[0].source.x;
        let step = span / num_sparklers as i32;
        for i in 1..num_sparklers {
            ps.sources[i].source.x =
                base_x.saturating_add(step.saturating_mul(i as i32)).rem_euclid(span);
        }
    }
    ctx.state.aux0 = ctx.c3 as u16;

    let prob = (271u32.saturating_sub(ctx.intensity as u32) >> 4).max(1);
    for i in 0..num_sparklers {
        if (next_hw_rand(&mut ctx.state.rng) % prob) == 0 {
            let src = ps.sources[i];
            ps.spray_emit(src, &mut ctx.state.rng);
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }

    let decay = 64u16.saturating_sub((ctx.intensity >> 2) as u16);
    let used = ps.used_particles.min(ps.particles.len());
    for i in 0..used {
        ps.particles[i].ttl = ps.particles[i].ttl.saturating_sub(decay);
    }
    ctx.state.ps1d = Some(ps);
}

/// 328: PS Hourglass (`mode_particleHourglass`, ID 207).
fn mode_particle_hourglass(ctx: &mut SegFxCtx<'_>) {
    const POSITION_OFFSET: i32 = PS_P_RADIUS_1D / 2;

    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 255, false) {
            fallback_static(ctx);
            return;
        }
        ctx.state.allocate_data(8);
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_bounce(true);
            ps.set_wall_hardness(100);
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    if ctx.state.data.len() < 8 {
        ctx.state.allocate_data(8);
    }

    ps.update_system(ctx.len);
    let mut setting_tracker = read_u32(&ctx.state.data, 0);
    let mut direction = ctx.state.data[4] != 0;

    let fill_mode = ctx.intensity == 0;
    let used_pct = if fill_mode {
        255
    } else {
        (1 + ((ctx.intensity as u32 * 255) >> 8)).min(255) as u8
    };
    ps.set_used_particles(used_pct);
    ps.set_motion_blur(ctx.c2);
    ps.set_gravity(map_i32(ctx.c3.min(31) as i32, 0, 31, 1, 30) as i8);
    ps.enable_particle_collisions(true, 64);

    let used = ps.used_particles.min(ps.particles.len()).max(1);
    let colormode = ctx.c1 >> 5;

    if ctx.state.call == 0 || (ctx.intensity as u32) != setting_tracker {
        setting_tracker = ctx.intensity as u32;
        direction = false;
        ctx.state.aux1 = 1;
        for i in 0..used {
            ps.particle_flags[i].reversegrav = true;
        }
        ctx.state.aux0 = used.saturating_sub(1) as u16;
    }

    for i in 0..used.saturating_sub(1) {
        if ps.particles[i].x < ps.particles[i + 1].x
            && !ps.particle_flags[i].fixed
            && !ps.particle_flags[i + 1].fixed
        {
            let tmp = ps.particles[i].x;
            ps.particles[i].x = ps.particles[i + 1].x;
            ps.particles[i + 1].x = tmp;
        }
    }

    let max_x = ps.max_x;
    let calc_target = |i: usize, rev: bool| -> i32 {
        if rev {
            max_x - (i as i32) * PS_P_RADIUS_1D - POSITION_OFFSET
        } else {
            ((used - i) as i32) * PS_P_RADIUS_1D - POSITION_OFFSET
        }
    };

    ps.set_color_by_position(colormode == 7);
    let basehue = (ctx.c1 & 0x1F) << 3;
    let basehue_sm = (ctx.c1 & 0x1F) << 1;

    for i in 0..used {
        let rev = ps.particle_flags[i].reversegrav;
        if !ps.particle_flags[i].fixed && (ps.particles[i].vx as i32).abs() < 5 {
            let target = calc_target(i, rev);
            let below = if rev {
                ps.particles[i].x > target
            } else {
                ps.particles[i].x < target
            };
            let close = target.saturating_sub(ps.particles[i].x).abs() < PS_P_RADIUS_1D;
            if below || close {
                ps.particles[i].x = target;
                ps.particle_flags[i].fixed = true;
            }
        }
        if colormode != 7 {
            let h = match colormode {
                0 => 120,
                1 => basehue,
                2 | 3 => basehue_sm.wrapping_add(((i % 3) * 74) as u8),
                4 => basehue.wrapping_add(((i * 255) / used) as u8),
                5 => basehue.wrapping_add(((i * 1024) / used) as u8),
                6 => (i as u32).wrapping_add(ctx.now_ms >> 3) as u8,
                _ => ps.particles[i].hue,
            };
            ps.particles[i].hue = h;
        }
        if ctx.o1 && !rev {
            ps.particles[i].hue = ps.particles[i].hue.wrapping_add(120);
        }
    }

    if ctx.state.aux1 == 1 {
        for i in 0..used {
            ps.particle_flags[i].collide = true;
            ps.particle_flags[i].perpetual = true;
            ps.particles[i].ttl = 260;
            ps.particles[i].x = if fill_mode {
                max_x.saturating_mul(4)
            } else {
                calc_target(i, ps.particle_flags[i].reversegrav)
            };
            ps.particle_flags[i].fixed = true;
        }
    }

    if ctx.state.aux1 == 0 {
        let remaining = ctx.state.step.wrapping_sub(ctx.now_ms);
        if remaining == 0 || remaining > 25_500 {
            let delay = if ctx.o3 && direction {
                100
            } else {
                (ctx.speed as u32 * 100).max(100)
            };
            ctx.state.step = ctx.now_ms.wrapping_add(delay);
            let idx = ctx.state.aux0 as usize;
            if idx < used {
                ps.particle_flags[idx].reversegrav = direction;
                ps.particle_flags[idx].fixed = false;
                if fill_mode {
                    ps.particles[idx].x = if direction {
                        -5 * PS_P_RADIUS_1D
                    } else {
                        max_x.saturating_add(5 * PS_P_RADIUS_1D)
                    };
                }
            } else {
                direction = !direction;
                let auto_delay = if ctx.o2 { ctx.len as u16 } else { 0 };
                ctx.state.aux1 = auto_delay.saturating_add(100);
            }
            if !direction {
                ctx.state.aux0 = ctx.state.aux0.wrapping_sub(1);
            } else {
                ctx.state.aux0 = ctx.state.aux0.wrapping_add(1);
            }
        }
    } else if ctx.o2 {
        ctx.state.aux1 = ctx.state.aux1.saturating_sub(1);
    }

    write_u32(&mut ctx.state.data, 0, setting_tracker);
    ctx.state.data[4] = direction as u8;

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 329: PS Spray 1D (`mode_particle1Dspray`, ID 208).
fn mode_particle_1d_spray(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 255, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.set_wall_hardness(150);
            ps.set_particle_size(1);
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_bounce(ctx.o2);
    ps.set_motion_blur(ctx.c2);
    let gravity = -(ctx.c3 as i32 - 16);
    ps.set_gravity(gravity.abs().clamp(0, 127) as i8);

    let mut src = ps.sources[0];
    src.source.hue = ctx.state.aux0 as u8;
    src.var = 20;
    src.min_life = 200;
    src.max_life = 400;
    src.source.x = map_i32(ctx.c1 as i32, 0, 255, 0, ps.max_x);
    src.v = map_i32(
        ctx.speed as i32,
        0,
        255,
        -127 + src.var as i32,
        127 - src.var as i32,
    ) as i8;
    src.source_flags.reversegrav = gravity < 0;
    ps.sources[0] = src;

    let prob = 1 + ((255 - ctx.intensity as u32) >> 3);
    if (next_hw_rand(&mut ctx.state.rng) % prob) == 0 {
        ps.spray_emit(src, &mut ctx.state.rng);
        ctx.state.aux0 = ctx.state.aux0.wrapping_add(1);
    }

    ps.set_color_by_age(ctx.o1);
    ps.set_color_by_position(ctx.o3);
    let rev = src.source_flags.reversegrav;
    let used = ps.used_particles.min(ps.particles.len());
    for i in 0..used {
        ps.particle_flags[i].reversegrav = rev;
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 330: PS 1D Balance (`mode_particleBalance`, ID 209).
fn mode_particle_balance(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 128, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_particle_size(1);
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_motion_blur(ctx.c2);
    ps.set_bounce(!ctx.o2);
    ps.set_wrap(ctx.o2);
    let hardness = if ctx.c1 > 0 {
        map_i32(ctx.c1 as i32, 0, 255, 50, 250) as u8
    } else {
        200
    };
    ps.enable_particle_collisions(ctx.c1 > 0, hardness);
    ps.set_wall_hardness(200);
    ps.set_used_particles(map_i32(ctx.intensity as i32, 0, 255, 10, 255) as u8);

    let used = ps.used_particles.min(ps.particles.len()).max(1);
    if used > ctx.state.aux1 as usize {
        for i in 0..used {
            ps.particles[i].x = (i as i32).saturating_mul(PS_P_RADIUS_1D);
            ps.particles[i].ttl = 300;
            ps.particle_flags[i].perpetual = true;
            ps.particle_flags[i].collide = true;
        }
    }
    ctx.state.aux1 = used as u16;

    for i in 0..used.saturating_sub(1) {
        if ps.particles[i].x > ps.particles[i + 1].x {
            if ctx.o2 && ps.particles[i].x.saturating_sub(ps.particles[i + 1].x) > 3 * PS_P_RADIUS_1D
            {
                continue;
            }
            let tmp = ps.particles[i].x;
            ps.particles[i].x = ps.particles[i + 1].x;
            ps.particles[i + 1].x = tmp;
        }
    }

    let force_interval = ((255 - ctx.speed as u32) >> 6) + 1;
    if ctx.state.call % force_interval == 0 {
        ctx.state.aux0 = ctx.state.aux0.wrapping_add((ctx.speed as u16 >> 6) + 1);
        let raw_g = if ctx.o3 {
            perlin8_1d(ctx.state.aux0) as i32 - 128
        } else {
            cos8_t(ctx.state.aux0 as u8) as i32 - 128
        };
        let xg = ((raw_g * ((ctx.c3 as i32 + 1) << 2)) / 128).clamp(-127, 127) as i8;
        ps.apply_force_all(xg);
    }

    let ridx = rand16_lim(&mut ctx.state.rng, used.min(u16::MAX as usize) as u16) as usize;
    ps.particles[ridx].vx = ((ps.particles[ridx].vx as i32 * 200) / 255) as i8;

    if (ctx.state.call & 0x0F) == 0 && ctx.c3 > 4 {
        ps.apply_friction_all(1);
    }

    ps.set_color_by_position(ctx.o1);
    if !ctx.o1 {
        for i in 0..used {
            ps.particles[i].hue = ((1024 * i) / used) as u8;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 331: PS Chase (`mode_particleChase`, ID 210).
fn mode_particle_chase(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 191, true) {
            fallback_static(ctx);
            return;
        }
        ctx.state.allocate_data(2);
        ctx.state.data[0] = 1;
        ctx.state.data[1] = 1;
        ctx.state.aux0 = 0xFFFF;
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    if ctx.state.data.len() < 2 {
        ctx.state.allocate_data(2);
    }

    ps.update_system(ctx.len);
    ps.set_color_by_position(ctx.o3);
    ps.set_motion_blur(7u8.wrapping_add(ctx.c3.wrapping_shl(3)));

    let used = ps.used_particles.min(ps.particles.len()).max(1);
    let max_num = used / (1 + (ctx.c1 as usize >> 5));
    let num_particles = (1 + map_i32(ctx.intensity as i32, 0, 255, 0, max_num as i32))
        .clamp(1, used as i32) as usize;
    let mut hue_step = 1 + ((((ctx.c2 as u32) << 19) / num_particles as u32) >> 16) as i32;

    let settings_sum = hash_settings_u16(&[
        ctx.speed as u16,
        ctx.intensity as u16,
        ctx.c1 as u16,
        ctx.c2 as u16,
        ctx.o1 as u16,
        ctx.o2 as u16,
        ctx.o3 as u16,
    ]);

    if ctx.state.call == 0 || ctx.state.aux0 != settings_sum {
        let adv0_size = ps
            .adv_part_props
            .as_ref()
            .and_then(|v| v.first())
            .map(|a| a.size as i32)
            .unwrap_or(0);
        let step_i = if ctx.o1 {
            (adv0_size / 2) + (ps.max_x / num_particles as i32)
        } else {
            let raw = (ps.max_x.saturating_add(PS_P_RADIUS_1D << 6)) / num_particles as i32;
            (raw / PS_P_RADIUS_1D) * PS_P_RADIUS_1D
        };
        ctx.state.step = step_i.max(0) as u32;
        let step_s = ctx.state.step as i32;
        for i in 0..used {
            if let Some(adv) = ps.adv_part_props.as_mut() {
                if i < adv.len() {
                    adv[i].sat = 255;
                    adv[i].size = ctx.c1;
                }
            }
            ps.particles[i].x = (i as i32 - 1).saturating_mul(step_s);
            ps.particles[i].vx = (ctx.speed >> 2) as i8;
            ps.particles[i].hue = if ctx.c2 < 255 {
                (i as i32).wrapping_mul(hue_step) as u8
            } else {
                rand8(&mut ctx.state.rng)
            };
        }
        ctx.state.aux0 = settings_sum;
    }

    if ctx.o1 {
        let wave = sin16_t(ctx.now_ms.wrapping_mul(3) as u16) as i32 + 32767;
        hue_step = 1 + ((hue_step.max(3).wrapping_mul(wave)) >> 15);
    }

    for i in (0..used).rev() {
        let sz = ps
            .adv_part_props
            .as_ref()
            .and_then(|v| v.get(i))
            .map(|a| a.size as i32)
            .unwrap_or(0);
        let limit = ps.max_x.saturating_add(PS_P_RADIUS_1D).saturating_add(sz);
        if ps.particles[i].x > limit {
            let next_idx = (i + 1) % used;
            ps.particles[i].x = ps.particles[next_idx].x.saturating_sub(ctx.state.step as i32);
            if ctx.o1 {
                let s = (sin16_t(ctx.now_ms.wrapping_shl(1) as u16) as i32 + 32767) >> 8;
                let new_sz = (1 + (ctx.c1 as i32 >> 1)).max(s).clamp(0, 255) as u8;
                if let Some(adv) = ps.adv_part_props.as_mut() {
                    if i < adv.len() {
                        adv[i].size = new_sz;
                    }
                }
            }
            ps.particles[i].hue = if ctx.c2 < 255 {
                ps.particles[next_idx].hue.wrapping_sub(hue_step as u8)
            } else {
                rand8(&mut ctx.state.rng)
            };
        }
        ps.particles[i].ttl = 300;
    }

    if ctx.o1 {
        let mut huedir = ctx.state.data[0] as i8;
        let mut stepdir = ctx.state.data[1] as i8;
        if stepdir == 0 {
            stepdir = 1;
        }
        if huedir == 0 {
            huedir = 1;
        }
        let adv0_size = ps
            .adv_part_props
            .as_ref()
            .and_then(|v| v.first())
            .map(|a| a.size as u32)
            .unwrap_or(0);
        let base_spacing = (ps.max_x.max(0) as u32) / num_particles as u32;
        let hi_step = adv0_size + (PS_P_RADIUS_1D as u32 * 4) + base_spacing;
        let lo_step = (adv0_size >> 1) + base_spacing;
        if ctx.state.step >= hi_step {
            stepdir = -1;
        } else if ctx.state.step <= lo_step {
            stepdir = 1;
        }
        if ctx.state.aux1 > 512 {
            huedir = -1;
        } else if ctx.state.aux1 < 50 {
            huedir = 1;
        }
        let hue_mod = (1024u32 / (1 + (ctx.speed as u32 >> 2))).max(1);
        if ctx.state.call % hue_mod == 0 {
            ctx.state.aux1 = (ctx.state.aux1 as i32).wrapping_add(huedir as i32) as u16;
        }
        let g_mod = (1 + ((sin16_t(ctx.now_ms as u16) as i32 + 32767) >> 12)).max(1) as u32;
        let global_hue_step = if ctx.state.call % g_mod == 0 { 2u8 } else { 0u8 };
        if (ctx.state.call & 0x1F) == 0 {
            ctx.state.step = (ctx.state.step as i32).wrapping_add(stepdir as i32).max(0) as u32;
        }
        let spd_qtr = (ctx.speed as i32) >> 2;
        let wave_vx = 1 + spd_qtr + (((sin16_t((ctx.now_ms >> 1) as u16) as i32 + 32767) * spd_qtr) >> 16);
        let vx = wave_vx.clamp(-127, 127) as i8;
        for i in 0..used {
            ps.particles[i].hue = ps.particles[i].hue.wrapping_sub(global_hue_step);
            ps.particles[i].vx = vx;
        }
        ctx.state.data[0] = huedir as u8;
        ctx.state.data[1] = stepdir as u8;
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 332: PS Starburst (`mode_particleStarburst`, ID 211).
fn mode_particle_starburst(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 200, true) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.enable_particle_collisions(true, 200);
            ps.sources[0].source.ttl = 1;
            ps.sources[0].sat = 0;
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_motion_blur(ctx.c2);
    ps.set_gravity(if ctx.o1 { 8 } else { 0 });

    let prev_ttl = ps.sources[0].source.ttl;
    ps.sources[0].source.ttl = prev_ttl.wrapping_sub(1);
    if prev_ttl == 0 {
        let mut src = ps.sources[0];
        let explosion_size = 4u32 + rand16_lim(&mut ctx.state.rng, (ctx.intensity >> 2) as u16) as u32;
        src.source.hue = rand8(&mut ctx.state.rng);
        src.var = (10 + (explosion_size << 1)).min(127) as i8;
        src.min_life = 150;
        src.max_life = 300;
        src.source.x = rand32_lim(&mut ctx.state.rng, ps.max_x.max(0) as u32) as i32;
        src.source.ttl = 10 + rand16_lim(&mut ctx.state.rng, (255 - ctx.speed) as u16);
        src.size = ctx.c1;
        src.source_flags.collide = ctx.o3;
        for _ in 0..explosion_size {
            if ctx.o2 {
                src.source.hue = rand8(&mut ctx.state.rng);
            }
            ps.spray_emit(src, &mut ctx.state.rng);
        }
        ps.sources[0] = src;
    }

    let used = ps.used_particles.min(ps.particles.len());
    let sat_step = 2u8.saturating_add(ctx.c3 >> 3);
    if let Some(adv) = ps.adv_part_props.as_mut() {
        let count = used.min(adv.len());
        for a in &mut adv[..count] {
            a.size = a.size.saturating_sub(1);
            if a.sat < 250 {
                a.sat = a.sat.saturating_add(sat_step);
            }
        }
    }

    if ctx.state.call % 5 == 0 {
        ps.apply_friction_all(1);
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 333: PS GEQ 1D (`mode_particle1DGEQ`, ID 212).
fn mode_particle_1d_geq(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 16, 255, true) {
            fallback_static(ctx);
            return;
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    let num_sources = ps.num_sources.min(ps.sources.len()).min(16).max(1);
    ps.set_motion_blur(ctx.c2);

    let spacing = (ps.max_x.max(0) as u32) / num_sources as u32;
    for i in 0..num_sources {
        ps.sources[i].source.hue = (i * 16) as u8;
        ps.sources[i].var = (ctx.speed >> 2) as i8;
        ps.sources[i].min_life = 180 + (ctx.intensity as u16 >> 1);
        ps.sources[i].max_life = 240 + ctx.intensity as u16;
        ps.sources[i].sat = 255;
        ps.sources[i].size = ctx.c1;
        ps.sources[i].source.x = ((spacing >> 1).saturating_add(spacing.saturating_mul(i as u32))) as i32;
    }

    let used = ps.used_particles.min(ps.particles.len());
    for i in 0..used {
        ps.particles[i].ttl = ps.particles[i].ttl.saturating_sub(20);
    }

    let (_vol, _peak, _major_peak, fft) = ctx.audio_data();
    let mut bin = rand16_lim(&mut ctx.state.rng, num_sources as u16) as usize;
    let threshold = 300u32.saturating_sub(ctx.intensity as u32);

    for _ in 0..num_sources {
        bin = (bin + 1) % num_sources;
        let f = fft[bin & 15] as u32;
        let emit = if f > threshold {
            true
        } else if f > 0 {
            let restvolume = ((threshold.saturating_sub(f)) >> 2) + 2;
            (next_hw_rand(&mut ctx.state.rng) % restvolume) == 0
        } else {
            false
        };
        if emit {
            let src = ps.sources[bin];
            ps.spray_emit(src, &mut ctx.state.rng);
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 334: PS Fire 1D (`mode_particleFire1D`, ID 213).
fn mode_particle_fire_1d(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 5, 255, false) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.set_particle_size(1);
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_motion_blur(128u8.saturating_add(ctx.c2 >> 1));
    ps.set_color_by_age(true);

    let num_sources = ps.num_sources.min(ps.sources.len()).max(1);
    for i in 0..3.min(num_sources) {
        if ps.sources[i].source.ttl > 50 {
            ps.sources[i].source.ttl -= 10;
        } else {
            ps.sources[i].source.ttl = 100 + rand16_lim(&mut ctx.state.rng, 200);
        }
    }

    let mut emit_particles = 1i32;
    let mut j = rand16(&mut ctx.state.rng) as usize;
    for _ in 0..num_sources {
        j = (j + 1) % num_sources;
        let mut src = ps.sources[j];
        src.source.x = 0;
        src.var = (2 + (ctx.speed >> 4)) as i8;
        if j > 2 {
            src.min_life = 150u16
                .saturating_add(ctx.intensity as u16)
                .saturating_add((j as u16) << 2);
            src.max_life = 200u16
                .saturating_add(ctx.intensity as u16)
                .saturating_add((j as u16) << 3);
            let sh = (j.saturating_sub(2)).min(6);
            src.v = ((ctx.speed as u32) >> sh).max(1) as i8;
            ps.sources[j] = src;
            if emit_particles > 0 {
                emit_particles -= 1;
                ps.spray_emit(src, &mut ctx.state.rng);
            }
        } else {
            src.min_life = src.source.ttl.saturating_add(ctx.intensity as u16);
            src.max_life = src.min_life.saturating_add(50);
            src.v = (ctx.speed >> 2) as i8;
            ps.sources[j] = src;
            if (ctx.state.call & 0x01) != 0 {
                ps.spray_emit(src, &mut ctx.state.rng);
            }
        }
    }

    let used = ps.used_particles.min(ps.particles.len());
    let cool_thresh = 3 + ((255 - ctx.c1) >> 1) as u16;
    let cool_step = map_i32(ctx.c1 as i32, 0, 255, 1, 3).max(0) as u16;
    for i in 0..used {
        ps.particles[i].x = ps.particles[i].x.saturating_add((ps.particles[i].ttl >> 7) as i32);
        if ps.particles[i].ttl > cool_thresh {
            ps.particles[i].ttl = ps.particles[i].ttl.saturating_sub(cool_step);
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 335: PS Sonic Stream (`mode_particle1DsonicStream`, ID 214).
fn mode_particle_1d_sonic_stream(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 255, true) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_kill_out_of_bounds(true);
            ps.sources[0].source.x = 0;
            ps.sources[0].var = 0;
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_motion_blur(20u8.saturating_add(ctx.c2 >> 1));
    ps.set_smear_blur(200);
    ps.sources[0].v = (5 + (ctx.speed >> 2)) as i8;

    let (_vol, _peak, _major_peak, fft) = ctx.audio_data();
    let base_bin = ((ctx.c3 >> 1) as usize).min(15);
    let mut loudness = fft[base_bin] as u32;
    let mids = if ctx.o1 {
        let sum = fft[5] as u32
            + fft[6] as u32
            + fft[7] as u32
            + fft[8] as u32
            + fft[9] as u32
            + fft[10] as u32;
        sqrt32_bw(sum) as i32
    } else {
        0
    };
    if base_bin > 12 {
        loudness <<= 2;
    }

    let mut threshold = 140u32.saturating_sub((ctx.intensity >> 1) as u32);
    if ctx.o2 {
        ctx.state.step = ctx
            .state
            .step
            .saturating_mul(31_500)
            .saturating_add(loudness.saturating_mul(32_768 - 31_500))
            >> 15;
        threshold = 20 + (threshold >> 1) + ctx.state.step;
    }

    let hue_inc = (ctx.c1 >> 3) as u16;
    ps.sources[0].sat = if ctx.c1 > 0 { 255 } else { 0 };
    ps.set_color_by_position(ctx.c1 == 255);

    let used = ps.used_particles.min(ps.particles.len()).max(1);
    let perpetual = ps.sources[0].source_flags.perpetual;
    let step_noise = ctx.state.step.wrapping_shl(2) as u16;
    for i in 0..used {
        if !perpetual {
            ps.particles[i].ttl = ps.particles[i].ttl.saturating_sub(2);
        }
        if ctx.o1 {
            let n = perlin8_2d(ps.particles[i].x.wrapping_shl(2) as u16, step_noise) as i32;
            ps.particles[i].hue = ps.particles[i].hue.wrapping_add(((mids * n) >> 9) as u8);
        }
    }

    if loudness > threshold {
        ctx.state.aux0 = ctx.state.aux0.wrapping_add(hue_inc);
        let life = 100u32
            .saturating_add(
                (ctx.intensity as u32)
                    .saturating_mul(loudness)
                    .saturating_mul(loudness)
                    >> 13,
            )
            .min(u16::MAX as u32) as u16;
        ps.sources[0].min_life = life;
        ps.sources[0].max_life = life;
        ps.sources[0].source.hue = ctx.state.aux0 as u8;
        ps.sources[0].size = ctx.speed;

        let last_idx = (ctx.state.aux1 as usize).min(ps.particles.len() - 1);
        if ps.particles[last_idx].x > 3 * PS_P_RADIUS_1D || ps.particles[last_idx].ttl == 0 {
            let src = ps.sources[0];
            let part_idx = ps.spray_emit(src, &mut ctx.state.rng);
            if part_idx >= 0 {
                ctx.state.aux1 = part_idx as u16;
            }
        }
    } else {
        loudness = 0;
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }

    if ctx.o3 {
        ps.sources[0].source_flags.perpetual = true;
        ps.apply_friction_all(1);
        let movestep = (((ctx.speed as u32 + 2).saturating_mul(loudness)) >> 10) as i32;
        if movestep != 0 {
            let push_vx = (10 + (ctx.speed >> 4)) as i8;
            for i in 0..used {
                if ps.particles[i].ttl > 0 {
                    ps.particles[i].x = ps.particles[i].x.saturating_add(movestep);
                    ps.particles[i].vx = push_vx;
                }
            }
        }
    } else {
        ps.sources[0].source_flags.perpetual = false;
        let default_v = ps.sources[0].v;
        for i in 0..used {
            if ps.particles[i].vx == 0 {
                ps.particles[i].vx = default_v;
            }
            let mut part = ps.particles[i];
            let mut flags = ps.particle_flags[i];
            let adv = ps.adv_part_props.as_ref().and_then(|v| v.get(i).copied());
            ps.particle_move_update(&mut part, &mut flags, None, adv.as_ref());
            ps.particles[i] = part;
            ps.particle_flags[i] = flags;
        }
    }
    ctx.state.ps1d = Some(ps);
}

/// 336: PS Sonic Boom (`mode_particle1DsonicBoom`, ID 215).
fn mode_particle_1d_sonic_boom(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 255, true) {
            fallback_static(ctx);
            return;
        }
        if let Some(ps) = ctx.state.ps1d.as_mut() {
            ps.set_kill_out_of_bounds(true);
        }
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_motion_blur(if ctx.o3 { 180 } else { 0 });
    ps.set_smear_blur(if ctx.o3 { 64 } else { 0 });
    ps.sources[0].var = map_i32(ctx.speed as i32, 0, 255, 10, 127) as i8;

    let (_vol, _peak, _major_peak, fft) = ctx.audio_data();
    let base_bin = ((ctx.c3 >> 1) as usize).min(15);
    let mut loudness = fft[base_bin] as u32;
    let mids = if ctx.o1 {
        let sum = fft[5] as u32
            + fft[6] as u32
            + fft[7] as u32
            + fft[8] as u32
            + fft[9] as u32
            + fft[10] as u32;
        sqrt32_bw(sum) as i32
    } else {
        0
    };
    if base_bin > 12 {
        loudness <<= 2;
    }

    let mut threshold = 150u32.saturating_sub((ctx.intensity >> 1) as u32);
    if ctx.o2 {
        ctx.state.step = ctx
            .state
            .step
            .saturating_mul(31_500)
            .saturating_add(loudness.saturating_mul(32_768 - 31_500))
            >> 15;
        threshold = 20 + (threshold >> 1) + ctx.state.step;
    }

    let used = ps.used_particles.min(ps.particles.len());
    let step_noise = ctx.state.step.wrapping_shl(2) as u16;
    for i in 0..used {
        if ctx.o1 {
            let n = perlin8_2d(ps.particles[i].x.wrapping_shl(2) as u16, step_noise) as i32;
            ps.particles[i].hue = ps.particles[i].hue.wrapping_add(((mids * n) >> 9) as u8);
        }
        if ps.particles[i].ttl > 16 {
            ps.particles[i].ttl -= 16;
        }
    }

    if loudness > threshold {
        if ctx.state.aux1 == 0 {
            if ctx.c2 < 128 {
                ps.sources[0].source.x = map_i32(ctx.c2 as i32, 0, 127, 0, ps.max_x);
            } else if ctx.c2 < 255 {
                let div = ((270i32 - ctx.c2 as i32) >> 3).max(1);
                let step = (ps.max_x / div).max(1);
                let max_x = ps.max_x.max(1);
                let mut nx = ps.sources[0].source.x.saturating_add(step) % max_x;
                if nx < step {
                    nx = step >> 1;
                }
                ps.sources[0].source.x = nx;
            } else {
                ps.sources[0].source.x =
                    rand32_lim(&mut ctx.state.rng, ps.max_x.max(0) as u32) as i32;
            }

            ps.sources[0].sat = if ctx.c1 > 0 { 255 } else { 0 };
            if ctx.c1 == 255 {
                ctx.state.aux0 = map_i32(ps.sources[0].source.x, 0, ps.max_x, 0, 255) as u16;
            } else if ctx.c1 > 0 {
                ctx.state.aux0 = ctx.state.aux0.wrapping_add((ctx.c1 >> 1) as u16);
            }
        }
        ctx.state.aux1 = 1;

        ps.sources[0].min_life = 200;
        ps.sources[0].max_life = 200u32
            .saturating_add(
                (ctx.intensity as u32)
                    .saturating_mul(loudness)
                    .saturating_mul(loudness)
                    >> 13,
            )
            .min(u16::MAX as u32) as u16;
        ps.sources[0].source.hue = ctx.state.aux0 as u8;

        let base_exp = (4 + (ps.max_x_pixel.max(0) >> 2)) as u32;
        let exp_lim = ((base_exp.saturating_mul(loudness)) >> 10).min(u16::MAX as u32) as u16;
        let explosion_size = rand16_lim(&mut ctx.state.rng, exp_lim) as u32;
        let src = ps.sources[0];
        for _ in 0..explosion_size {
            ps.spray_emit(src, &mut ctx.state.rng);
        }
    } else {
        ctx.state.aux1 = 0;
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}

/// 337: PS Springy (`mode_particleSpringy`, ID 216).
fn mode_particle_springy(ctx: &mut SegFxCtx<'_>) {
    if ctx.state.call == 0 {
        if !init_ps1d(ctx, 1, 128, true) {
            fallback_static(ctx);
            return;
        }
        ctx.state.aux0 = 0xFFFF;
        ctx.state.aux1 = 0xFFFF;
    }

    let Some(mut ps) = ctx.state.ps1d.take() else {
        fallback_static(ctx);
        return;
    };

    ps.update_system(ctx.len);
    ps.set_motion_blur(if ctx.o1 { 220 } else { 0 });
    ps.set_smear_blur(50);
    let lo_pct = 30i32 >> (ctx.o2 as i32);
    let hi_pct = 255i32 >> ((ctx.o2 as i32) * 2);
    ps.set_used_particles(map_i32(ctx.c1 as i32, 0, 255, lo_pct, hi_pct).clamp(1, 255) as u8);

    let used = ps.used_particles.min(ps.particles.len()).max(1);
    let spring_length = ps.max_x / used as i32;
    let spring_k = map_i32(ctx.speed as i32, 0, 255, 5, 35);
    let settings_sum = hash_settings_u16(&[ctx.c1 as u16, ctx.o2 as u16]);
    ps.set_particle_size(if ctx.o2 { 120 } else { 1 });

    if ctx.state.call == 0 || ctx.state.aux0 != settings_sum {
        for i in 0..used {
            if let Some(adv) = ps.adv_part_props.as_mut() {
                if i < adv.len() {
                    adv[i].sat = 255;
                }
            }
            ps.particles[i].x = (i as i32 + 1).saturating_mul(spring_length);
        }
        ctx.state.aux0 = settings_sum;
    }

    let dx_limit = (2 + ((255 - ctx.speed as i32) >> 5)).saturating_mul(spring_length);

    // Zero per-frame allocation: reuse ctx.state.data as an i32 spring-force buffer.
    let needed_bytes = used.saturating_mul(4);
    if ctx.state.data.len() != needed_bytes {
        ctx.state.allocate_data(needed_bytes);
    } else {
        ctx.state.data.fill(0);
    }

    if ps.particles[0].x < -spring_length {
        ps.particles[0].x = -spring_length;
    } else if ps.particles[0].x > dx_limit {
        ps.particles[0].x = dx_limit;
    }
    let f0 = ((spring_length >> 1).saturating_sub(ps.particles[0].x)).saturating_mul(spring_k);
    let prev0 = read_i32(&ctx.state.data, 0);
    write_i32(&mut ctx.state.data, 0, prev0.saturating_add(f0));

    for i in 1..used {
        if ps.particles[i].x < ps.particles[i - 1].x {
            let tmp = ps.particles[i].x;
            ps.particles[i].x = ps.particles[i - 1].x;
            ps.particles[i - 1].x = tmp;
        }
        let mut dx = ps.particles[i].x.saturating_sub(ps.particles[i - 1].x);
        if dx > dx_limit {
            ps.particles[i].x = ps.particles[i - 1].x.saturating_add(dx_limit);
            dx = dx_limit;
        }
        let dx_left = spring_length.saturating_sub(dx);
        let force = dx_left.saturating_mul(spring_k);
        let fi = read_i32(&ctx.state.data, i * 4).saturating_add(force);
        write_i32(&mut ctx.state.data, i * 4, fi);
        let fp = read_i32(&ctx.state.data, (i - 1) * 4).saturating_sub(force);
        write_i32(&mut ctx.state.data, (i - 1) * 4, fp);
    }

    let last = used - 1;
    let max_bound = ps.max_x.saturating_add(spring_length);
    if ps.particles[last].x >= max_bound {
        ps.particles[last].x = max_bound;
    }
    let dx_right = (spring_length >> 1).saturating_sub(ps.max_x.saturating_sub(ps.particles[last].x));
    let fr = read_i32(&ctx.state.data, last * 4).saturating_sub(dx_right.saturating_mul(spring_k));
    write_i32(&mut ctx.state.data, last * 4, fr);

    let dampen_interval = (9i32 - (ctx.speed as i32 >> 5)).max(1) as u32;
    let dampen = (ctx.state.call % dampen_interval) == 0;
    let k_qtr = spring_k >> 2;
    for i in 0..used {
        let sf = (read_i32(&ctx.state.data, i * 4) / 64).clamp(-120, 120);
        let mut fc = ps
            .adv_part_props
            .as_ref()
            .and_then(|v| v.get(i))
            .map(|a| a.forcecounter)
            .unwrap_or(0);
        let mut part = ps.particles[i];
        ps.apply_force_part(&mut part, sf as i8, &mut fc);
        if dampen && (part.vx as i32).abs() < 3 && sf.abs() < k_qtr {
            part.vx = ((part.vx as i32 * 254) / 256) as i8;
        }
        part.ttl = 300;
        ps.particles[i] = part;
        if let Some(adv) = ps.adv_part_props.as_mut() {
            if i < adv.len() {
                adv[i].forcecounter = fc;
            }
        }
    }

    let fric_interval = (65i32 - ((ctx.intensity as i32 * (1 + (ctx.speed as i32 >> 3))) >> 7)).max(1) as u32;
    if ctx.state.call % fric_interval == 0 {
        ps.apply_friction_all((ctx.intensity >> 2) as i32);
    }

    for i in 1..used.saturating_sub(1) {
        let rest_pos = (spring_length >> 1).saturating_add((i as i32).saturating_mul(spring_length));
        let dx = rest_pos.saturating_sub(ps.particles[i].x);
        let f = if dx > 0 {
            1i8
        } else if dx < 0 {
            -1i8
        } else {
            0i8
        };
        let mut fc = ps
            .adv_part_props
            .as_ref()
            .and_then(|v| v.get(i))
            .map(|a| a.forcecounter)
            .unwrap_or(0);
        let mut part = ps.particles[i];
        ps.apply_force_part(&mut part, f, &mut fc);
        ps.particles[i] = part;
        if let Some(adv) = ps.adv_part_props.as_mut() {
            if i < adv.len() {
                adv[i].forcecounter = fc;
            }
        }
    }

    if ctx.o3 {
        let (_vol, _peak, _major_peak, fft) = ctx.audio_data();
        let base_bin = map_i32(ctx.c3.min(31) as i32, 0, 31, 0, 14).clamp(0, 14) as usize;
        let loudness = fft[base_bin] as u32 + fft[base_bin + 1] as u32;
        if loudness > 80 {
            let mid = used >> 1;
            let offset = (ps.max_x >> 1).saturating_sub(ps.particles[mid].x);
            if offset.abs() < (ps.max_x >> 5) {
                let sign = if ps.particles[mid].vx > 0 { 1i32 } else { -1i32 };
                ps.particles[mid].vx = (sign * (loudness >> 3) as i32).clamp(-127, 127) as i8;
            }
        }
    } else if ctx.c3 <= 10 {
        let spd = if ctx.c3 > 5 { ctx.c3 - 6 } else { ctx.c3 };
        let interval = 7500u32.saturating_sub(((ctx.speed as u32) << 3) + ((spd as u32) << 10));
        if ctx.now_ms.wrapping_sub(ctx.state.step) >= interval {
            ctx.state.step = ctx.now_ms;
            let amplitude = 40 + (ctx.c1 as i32 >> 2);
            let idx = if ctx.c3 > 5 { used / 2 } else { 0 };
            ps.particles[idx].vx = (ps.particles[idx].vx as i32 + amplitude).clamp(-127, 127) as i8;
        }
    } else if ctx.c3 <= 30 {
        let idx = if ctx.c3 > 20 { used / 2 } else { 0 };
        let rest_pos = if idx > 0 { ps.max_x >> 1 } else { 0 };
        let mut amplitude = 5 + (ctx.c1 as i32 >> 2);
        let spd = (ctx.c3 as i32 - 10 - if idx > 0 { 10 } else { 0 }).max(0) as u32;
        let phase = ctx
            .now_ms
            .wrapping_mul((1 + (ctx.speed as u32 >> 4)).wrapping_mul(spd)) as u16;
        if ctx.o2 {
            amplitude <<= 1;
        }
        ps.particles[idx].x = rest_pos.saturating_add((sin16_t(phase) as i32 * amplitude) >> 12);
    } else if rand16(&mut ctx.state.rng) < 656 {
        let mut amplitude = 60i32;
        if ctx.o2 {
            amplitude <<= 1;
        }
        let mid = used >> 1;
        let dv = rand16_lim(&mut ctx.state.rng, (amplitude << 1) as u16) as i32 - amplitude;
        ps.particles[mid].vx = (ps.particles[mid].vx as i32 + dv).clamp(-127, 127) as i8;
    }

    for i in 0..used {
        if ctx.c2 == 255 {
            let speed_clr = (((ps.particles[i].vx.unsigned_abs() as u32) >> 2) << 4).min(240) as u8;
            ps.particles[i].hue = speed_clr;
        } else if ctx.c2 > 0 {
            ps.particles[i].hue = (i as u32).wrapping_mul((ctx.c2 >> 2) as u32) as u8;
        } else {
            let deviation = if i == 0 {
                (spring_length / 2).saturating_sub(ps.particles[i].x)
            } else if i == used - 1 {
                (spring_length / 2).saturating_sub(ps.max_x.saturating_sub(ps.particles[i].x))
            } else {
                let left_dx = ps.particles[i].x.saturating_sub(ps.particles[i - 1].x);
                let right_dx = ps.particles[i + 1].x.saturating_sub(ps.particles[i].x);
                let avg_dist = ((left_dx.saturating_add(right_dx)) >> 1).max(0);
                spring_length.saturating_sub(avg_dist)
            };
            ps.particles[i].hue = (127 + deviation.clamp(-127, 112)) as u8;
        }
    }

    {
        let mut env = PsEnv::from_ctx(ctx);
        ps.update(&mut env);
    }
    ctx.state.ps1d = Some(ps);
}
