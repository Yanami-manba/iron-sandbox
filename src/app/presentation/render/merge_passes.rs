//! Replay each retained Display layer without sorting by texture or depth.
//! Draws keep retained parent order wherever their pixels overlap; disjoint
//! draws of one transaction family share a stage ([`super::object_stages`]),
//! so Anim bodies, shadows, lights, Sparks and status do not split the
//! ordinary pass per parent.

use crate::render::batch::{BatchRenderer, PassBindCache, SpriteInstance};
use crate::render::overlay_atlas::OverlayAtlas;
use crate::render::palette_textures::PaletteSet;
use crate::render::sprite_atlas::SpriteAtlas;
use crate::render::terrain_draw::{
    DestinationEditCommand, IntervalDraw, PackedComposite, PackedCompositePiece, PackedSpriteKind,
    SurfaceLineBatch, TerrainBatchStats, TerrainDrawRenderer, TranslucentShpCommand,
    is_warp_instance, packed_joins_waves, translucent_shp_eligible,
};
use crate::render::unit_atlas::UnitAtlas;
use crate::render::unit_pose_cache::VxlPoseFrameCache;

use super::draw_plan_lowering::{ObjectDrawRun, ObjectLayerPass, ObjectTexture};
use super::object_stages::{ObjectStages, StageKind};
use crate::render::tactical_draw_plan::RenderZPolicy;

/// Native static trees6D97D0, background bases6D9920 and the subsequent
/// Display sweep6D8DB0 use the same sprite payload and GPU blitters at their
/// respective frame phases.
#[derive(Clone, Copy)]
pub(super) enum ObjectDrawPhase {
    StaticTree,
    BuildingBase,
    Display,
}

/// One planned draw. An ordinary item is one instance of `runs[run]`;
/// adjacent instances of one run re-coalesce into a single range at replay.
enum StageItem<'a> {
    Ordinary {
        run: usize,
        index: u32,
    },
    /// Fast mass-battle hardware alpha-blended SHP shadow drawn inside the
    /// unified ordinary pass (`MassBattleFastRender`).
    FastShadow {
        run: usize,
        index: u32,
    },
    Packed(PackedComposite<'a>),
    TranslucentShp(TranslucentShpCommand),
    Edit(DestinationEditCommand),
    /// A record of this frame's prepared combat-light renderer.
    Light(usize),
    Lines(SurfaceLineBatch),
    /// A status parent of `extras_runs` without a pulse marker: ordinary
    /// stores from the extras instance buffer.
    Status(usize),
}

/// Bucket key for `MassBattleFastRender` ordinary-pass draw-call batching.
/// Ordering by this key groups all sprites sharing a GPU pipeline, Z policy,
/// and atlas page into a single instanced draw call while preserving back-to-front
/// Display order within every bucket via stable sort.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FastTarget {
    TerrainShp,
    ShpPage(usize),
    UnitAtlasPage(usize),
    UnitPosePage(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct FastBucketKey {
    /// 0 = shadows (SHP FastShadow & voxel FX_SHADOW),
    /// 1 = ReadWrite opaque bodies (buildings/trees priming hardware Z),
    /// 2 = ReadOnly opaque bodies (units/infantry/aircraft Z-tested vs terrain+buildings),
    /// 3 = translucent / alpha / RenderZPolicy::None effects drawn on top.
    sub_phase: u8,
    is_shadow: bool,
    /// 0 = None, 1 = ReadOnly, 2 = ReadWrite | AlphaReadWrite.
    render_z: u8,
    /// Multi-part voxel stacking rank (0 = non-voxel / hull, 1 = turret, 2 = barrel)
    /// so turrets and barrels always paint over their own hulls even when parts
    /// live on different `UnitAtlasPage` or `UnitPosePage` textures.
    voxel_layer: u8,
    target: FastTarget,
}

struct FastOrdinaryDraw {
    key: FastBucketKey,
    start: u32,
    count: u32,
}

struct DeferredWarpPiece {
    target: ObjectTexture,
    ground_index: u32,
    out_index: u32,
}

struct DeferredWarpComposite {
    render_z: RenderZPolicy,
    pieces: Vec<DeferredWarpPiece>,
}

/// Pre-bucketed draw plan for one `MassBattleFastRender` object pass.
#[derive(Default)]
pub(super) struct FastOrdinaryPlan {
    draws: Vec<FastOrdinaryDraw>,
    status_runs: Vec<usize>,
    deferred_warps: Vec<DeferredWarpComposite>,
    deferred_lights: Vec<usize>,
    deferred_lines: Vec<SurfaceLineBatch>,
}

impl FastOrdinaryPlan {
    pub(super) fn has_draws(&self) -> bool {
        !self.draws.is_empty() || !self.deferred_warps.is_empty()
    }
}

fn rz_to_bucket(policy: RenderZPolicy) -> u8 {
    match policy {
        RenderZPolicy::None => 0,
        RenderZPolicy::ReadOnly => 1,
        RenderZPolicy::ReadWrite | RenderZPolicy::AlphaReadWrite => 2,
    }
}

fn rz_from_bucket(bucket: u8) -> RenderZPolicy {
    match bucket {
        0 => RenderZPolicy::None,
        1 => RenderZPolicy::ReadOnly,
        _ => RenderZPolicy::ReadWrite,
    }
}

fn target_to_fast(target: ObjectTexture) -> Option<FastTarget> {
    match target {
        ObjectTexture::TerrainShp(_) => Some(FastTarget::TerrainShp),
        ObjectTexture::ShpPage(page) | ObjectTexture::SpriteAtlasEdit(page, _) => {
            Some(FastTarget::ShpPage(page))
        }
        ObjectTexture::UnitAtlasPage(page) => Some(FastTarget::UnitAtlasPage(page)),
        ObjectTexture::UnitPosePage(page) => Some(FastTarget::UnitPosePage(page)),
        ObjectTexture::SurfaceLines(_)
        | ObjectTexture::CombatLight(_)
        | ObjectTexture::Status(_) => None,
    }
}

fn classify_body_sub_phase(render_z: RenderZPolicy, instance: &SpriteInstance) -> u8 {
    if render_z == RenderZPolicy::None
        || instance.alpha < 1.0
        || (instance.draw_state.native_selector_bits() & 6) != 0
    {
        3
    } else if matches!(
        render_z,
        RenderZPolicy::ReadWrite | RenderZPolicy::AlphaReadWrite
    ) {
        1
    } else {
        2
    }
}

/// Compact and bucket a `MassBattleFastRender` object pass by
/// `(sub_phase, shadow, render_z, target_page)` into `out_instances` so every
/// active atlas page + pipeline executes in a single instanced GPU draw call
/// instead of thousands of 1-instance runs, bypassing the 8x8 tile grid.
///
/// Returns `None` when `MassBattleFastRender` is off or when the layer holds
/// a warping composite that requires staged replay.
pub(super) fn build_fast_ordinary_plan(
    phase: ObjectDrawPhase,
    ground: &ObjectLayerPass,
    terrain: &TerrainDrawRenderer,
    tactical: [u32; 4],
    has_extras: bool,
    lights: Option<&crate::render::combat_light::CombatLightRenderer>,
    out_instances: &mut Vec<SpriteInstance>,
) -> Option<FastOrdinaryPlan> {
    #[cfg(test)]
    let fast_mass_battle =
        terrain.mass_battle_fast_render() && !super::object_stages::SERIAL.get();
    #[cfg(not(test))]
    let fast_mass_battle = terrain.mass_battle_fast_render();
    if !fast_mass_battle {
        return None;
    }
    let runs = match phase {
        ObjectDrawPhase::StaticTree => &ground.static_tree_runs,
        ObjectDrawPhase::BuildingBase => &ground.building_base_runs,
        ObjectDrawPhase::Display => &ground.runs,
    };
    out_instances.clear();
    if runs.is_empty() {
        return Some(FastOrdinaryPlan::default());
    }
    let capacity: usize = runs.iter().map(|r| r.count as usize).sum();
    let mut keyed: Vec<(FastBucketKey, u32)> = Vec::with_capacity(capacity);
    let mut status_runs = Vec::new();
    let mut deferred_warps_raw: Vec<(Option<u64>, RenderZPolicy, Vec<(ObjectTexture, u32)>)> =
        Vec::new();
    let mut deferred_lights = Vec::new();
    let mut deferred_lines = Vec::new();
    let mut last_voxel_group: Option<((u32, [u32; 2]), u8)> = None;

    for run in runs {
        match run.target {
            ObjectTexture::SurfaceLines(index) => {
                let lines = ground.line_batches[index];
                if terrain.surface_line_footprint(lines).is_some() {
                    deferred_lines.push(lines);
                }
                continue;
            }
            ObjectTexture::CombatLight(index) => {
                let lights = lights.expect("a System light has this frame's prepared renderer");
                let record = ground.light_record_base + index;
                if lights.footprint(record, tactical).is_some() {
                    deferred_lights.push(record);
                }
                continue;
            }
            ObjectTexture::Status(index) => {
                if has_extras
                    && super::object_extras::status_footprint(
                        terrain,
                        tactical,
                        &ground.extras_runs[index],
                        &ground.extras_instances,
                    )
                    .is_some()
                {
                    status_runs.push(index);
                }
                continue;
            }
            _ => {}
        }
        let Some(target) = target_to_fast(run.target) else {
            continue;
        };
        let render_z = rz_to_bucket(run.render_z);
        if run.packed_parent.is_some() {
            let is_shadow = matches!(
                run.target,
                ObjectTexture::SpriteAtlasEdit(_, crate::render::terrain_draw::TerrainPiece::Shadow)
            );
            let is_voxel = is_voxel_target(run.target);
            for index in run.start..run.start + run.count {
                let instance = &ground.instances[index as usize];
                if terrain.piece_footprint(instance, tactical).is_none() {
                    continue;
                }
                if is_warp_instance(instance, run.render_z) {
                    // Defer rare warping composites (e.g. Chrono Legionnaire / phasing
                    // unit) instead of aborting the fast ordinary pass for 3,500+ units.
                    if is_voxel
                        && let Some(last) = deferred_warps_raw.last_mut()
                        && last.0 == run.packed_parent
                        && last.1 == run.render_z
                    {
                        last.2.push((run.target, index));
                    } else {
                        deferred_warps_raw.push((
                            is_voxel.then_some(run.packed_parent).flatten(),
                            run.render_z,
                            vec![(run.target, index)],
                        ));
                    }
                    continue;
                }
                let sub_phase = if is_shadow { 0 } else { 3 };
                keyed.push((
                    FastBucketKey {
                        sub_phase,
                        is_shadow,
                        render_z,
                        voxel_layer: 0,
                        target,
                    },
                    index,
                ));
            }
            continue;
        }
        if let Some((piece, _)) = destination_edit(run.target) {
            let is_shadow = piece == crate::render::terrain_draw::TerrainPiece::Shadow;
            for index in run.start..run.start + run.count {
                let instance = &ground.instances[index as usize];
                if terrain.piece_footprint(instance, tactical).is_none() {
                    continue;
                }
                let sub_phase = if is_shadow {
                    0
                } else {
                    classify_body_sub_phase(run.render_z, instance)
                };
                keyed.push((
                    FastBucketKey {
                        sub_phase,
                        is_shadow,
                        render_z,
                        voxel_layer: 0,
                        target,
                    },
                    index,
                ));
            }
            continue;
        }
        let is_voxel = is_voxel_target(run.target);
        if !is_voxel {
            last_voxel_group = None;
        }
        for index in run.start..run.start + run.count {
            let instance = &ground.instances[index as usize];
            if terrain.piece_footprint(instance, tactical).is_none() {
                continue;
            }
            let is_voxel_shadow = is_voxel
                && (instance.draw_state.fx_flags & crate::render::draw_state::FX_SHADOW) != 0;
            let sub_phase = if is_voxel_shadow {
                0
            } else {
                classify_body_sub_phase(run.render_z, instance)
            };
            let voxel_layer = if is_voxel && !is_voxel_shadow {
                let group = (
                    instance.depth.to_bits(),
                    instance.zshape_origin.map(f32::to_bits),
                );
                match last_voxel_group {
                    Some((prev_group, rank)) if prev_group == group => {
                        let next_rank = rank.saturating_add(1);
                        last_voxel_group = Some((group, next_rank));
                        next_rank
                    }
                    _ => {
                        last_voxel_group = Some((group, 0));
                        0
                    }
                }
            } else {
                0
            };
            keyed.push((
                FastBucketKey {
                    sub_phase,
                    is_shadow: false,
                    render_z,
                    voxel_layer,
                    target,
                },
                index,
            ));
        }
    }

    // Stable sort preserves back-to-front Display order inside every bucket.
    keyed.sort_by_key(|&(key, _)| key);
    let warp_piece_count: usize = deferred_warps_raw.iter().map(|(_, _, p)| p.len()).sum();
    out_instances.reserve(keyed.len() + warp_piece_count);
    let mut draws: Vec<FastOrdinaryDraw> = Vec::new();
    for (key, index) in keyed {
        let start = out_instances.len() as u32;
        out_instances.push(ground.instances[index as usize]);
        if let Some(last) = draws.last_mut()
            && last.key == key
        {
            last.count += 1;
        } else {
            draws.push(FastOrdinaryDraw {
                key,
                start,
                count: 1,
            });
        }
    }
    let mut deferred_warps: Vec<DeferredWarpComposite> =
        Vec::with_capacity(deferred_warps_raw.len());
    for (_, render_z, raw_pieces) in deferred_warps_raw {
        let mut pieces = Vec::with_capacity(raw_pieces.len());
        for (target, ground_index) in raw_pieces {
            let out_index = out_instances.len() as u32;
            out_instances.push(ground.instances[ground_index as usize]);
            pieces.push(DeferredWarpPiece {
                target,
                ground_index,
                out_index,
            });
        }
        deferred_warps.push(DeferredWarpComposite { render_z, pieces });
    }
    Some(FastOrdinaryPlan {
        draws,
        status_runs,
        deferred_warps,
        deferred_lights,
        deferred_lines,
    })
}

/// Dispatch one pre-bucketed `FastOrdinaryPlan` in a single unified render pass
/// with state caching, returning `(stats, draw_calls)`.
pub(super) fn draw_fast_ordinary_plan<'a>(
    encoder: &mut wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    terrain: &mut TerrainDrawRenderer,
    tactical: [u32; 4],
    batch: &'a BatchRenderer,
    fast_buffer: Option<(&'a wgpu::Buffer, u32)>,
    ground: &ObjectLayerPass,
    plan: &FastOrdinaryPlan,
    overlay_atlas: Option<&'a OverlayAtlas>,
    unit_atlas: Option<&'a UnitAtlas>,
    pose_cache: Option<&'a VxlPoseFrameCache>,
    sprite_atlas: Option<&'a SpriteAtlas>,
    palette_set: Option<&'a PaletteSet>,
    zshape: &'a wgpu::BindGroup,
    extras: Option<(
        &'a crate::render::selection_overlay::SelectionOverlay,
        &'a wgpu::Buffer,
        Option<&'a crate::render::batch::BatchTexture>,
    )>,
    lights: Option<&mut crate::render::combat_light::CombatLightRenderer>,
) -> (TerrainBatchStats, usize) {
    let mut stats = TerrainBatchStats::default();
    let mut bind_cache = PassBindCache::new();
    if !plan.draws.is_empty() || (!plan.status_runs.is_empty() && extras.is_some()) {
        let mut pass = crate::app::presentation::sidebar_render::begin_main_load_pass(
            encoder, color, depth,
        );
        let [x, y, width, height] = tactical;
        pass.set_scissor_rect(x, y, width, height);
        if let Some((buffer, _)) = fast_buffer {
            for draw in &plan.draws {
                draw_fast_bucket_cached(
                    &mut pass,
                    &mut bind_cache,
                    batch,
                    draw.key,
                    buffer,
                    draw.start,
                    draw.count,
                    overlay_atlas,
                    unit_atlas,
                    pose_cache,
                    sprite_atlas,
                    palette_set,
                    zshape,
                );
            }
        }
        if let Some((overlay, extras_buffer, font)) = extras {
            for &status_idx in &plan.status_runs {
                super::object_extras::draw_status_run(
                    &mut pass,
                    batch,
                    overlay,
                    extras_buffer,
                    font,
                    &ground.extras_instances,
                    &ground.extras_runs[status_idx],
                    1,
                    true,
                );
                bind_cache.note_external_draws(1);
                bind_cache.reset();
            }
        }
        drop(pass);
        terrain.note_external_passes(encoder, 1);
    }
    if !plan.deferred_warps.is_empty()
        && let Some((buffer, _)) = fast_buffer
    {
        let packed_binding = |target| match target {
            ObjectTexture::UnitAtlasPage(page) => unit_atlas
                .and_then(|atlas| atlas.page_texture(page))
                .zip(palette_set)
                .map(|(texture, palette)| {
                    (
                        &texture.bind_group,
                        &palette.bind_group,
                        PackedSpriteKind::Voxel,
                    )
                }),
            ObjectTexture::UnitPosePage(page) => pose_cache
                .and_then(|cache| cache.page_texture(page))
                .zip(palette_set)
                .map(|(texture, palette)| {
                    (
                        &texture.bind_group,
                        &palette.bind_group,
                        PackedSpriteKind::Voxel,
                    )
                }),
            ObjectTexture::ShpPage(page) => sprite_atlas
                .and_then(|atlas| atlas.page(page))
                .map(|page| (&page.texture.bind_group, zshape, PackedSpriteKind::Shp)),
            ObjectTexture::SpriteAtlasEdit(
                page,
                crate::render::terrain_draw::TerrainPiece::Shadow,
            ) => sprite_atlas.and_then(|atlas| atlas.page(page)).map(|page| {
                (
                    &page.texture.bind_group,
                    zshape,
                    PackedSpriteKind::IndexMask,
                )
            }),
            ObjectTexture::TerrainShp(crate::render::terrain_draw::TerrainPiece::Body) => {
                overlay_atlas.map(|atlas| (&atlas.texture.bind_group, zshape, PackedSpriteKind::Shp))
            }
            _ => None,
        };
        let composites: Vec<PackedComposite<'_>> = plan
            .deferred_warps
            .iter()
            .filter_map(|dw| {
                let pieces: Vec<PackedCompositePiece<'_>> = dw
                    .pieces
                    .iter()
                    .filter_map(|piece| {
                        let (source, material, kind) = packed_binding(piece.target)?;
                        Some(PackedCompositePiece {
                            index: piece.out_index,
                            instance: &ground.instances[piece.ground_index as usize],
                            source,
                            material,
                            kind,
                        })
                    })
                    .collect();
                (!pieces.is_empty()).then_some(PackedComposite {
                    pieces,
                    render_z: dw.render_z,
                })
            })
            .collect();
        if !composites.is_empty() {
            let (span, span_tail) = terrain.draw_packed_span(
                encoder,
                color,
                depth,
                batch,
                buffer,
                &composites,
                tactical,
            );
            stats.accumulate(span);
            if let Some(tail) = span_tail {
                let atlas = |slot| {
                    if slot == 0 {
                        overlay_atlas.map(|atlas| &atlas.texture)
                    } else {
                        sprite_atlas
                            .and_then(|atlas| atlas.page(slot - 1))
                            .map(|page| &page.texture)
                    }
                };
                stats.passes +=
                    terrain.flush_tail(encoder, color, depth, tail, batch, &atlas, buffer);
            }
        }
    }
    if !plan.deferred_lights.is_empty()
        && let Some(lights) = lights
    {
        let passes = lights.draw_records(encoder, tactical, &plan.deferred_lights);
        terrain.note_external_passes(encoder, passes);
    }
    if !plan.deferred_lines.is_empty() {
        terrain.draw_surface_lines(encoder, color, &plan.deferred_lines);
    }
    (stats, bind_cache.draw_calls())
}

#[allow(clippy::too_many_arguments)]
fn draw_fast_bucket_cached<'pass>(
    pass: &mut wgpu::RenderPass<'pass>,
    cache: &mut PassBindCache,
    batch: &'pass BatchRenderer,
    key: FastBucketKey,
    buffer: &'pass wgpu::Buffer,
    start: u32,
    count: u32,
    overlay_atlas: Option<&'pass OverlayAtlas>,
    unit_atlas: Option<&'pass UnitAtlas>,
    pose_cache: Option<&'pass VxlPoseFrameCache>,
    sprite_atlas: Option<&'pass SpriteAtlas>,
    palette_set: Option<&'pass PaletteSet>,
    zshape: &'pass wgpu::BindGroup,
) {
    if key.is_shadow {
        let texture = match key.target {
            FastTarget::ShpPage(page) => {
                sprite_atlas.and_then(|atlas| atlas.page(page)).map(|p| &p.texture)
            }
            FastTarget::TerrainShp => overlay_atlas.map(|atlas| &atlas.texture),
            FastTarget::UnitAtlasPage(_) | FastTarget::UnitPosePage(_) => None,
        };
        let Some(texture) = texture else {
            return;
        };
        match key.render_z {
            0 => batch.draw_passthrough_shadow_range_cached(pass, cache, texture, buffer, start, count),
            1 => batch.draw_zsprite_shadow_range_cached(
                pass, cache, texture, zshape, buffer, start, count, false,
            ),
            _ => batch.draw_zsprite_shadow_range_cached(
                pass, cache, texture, zshape, buffer, start, count, true,
            ),
        }
        return;
    }
    match key.target {
        FastTarget::TerrainShp => {
            if let Some(atlas) = overlay_atlas {
                match key.render_z {
                    0 => batch.draw_passthrough_range_cached(
                        pass, cache, &atlas.texture, buffer, start, count,
                    ),
                    1 => batch.draw_zsprite_range_cached(
                        pass, cache, &atlas.texture, zshape, buffer, start, count, false,
                    ),
                    _ => batch.draw_zsprite_range_cached(
                        pass, cache, &atlas.texture, zshape, buffer, start, count, true,
                    ),
                }
            }
        }
        FastTarget::ShpPage(page) => {
            if let Some(page) = sprite_atlas.and_then(|atlas| atlas.page(page)) {
                match key.render_z {
                    0 => batch.draw_passthrough_range_cached(
                        pass, cache, &page.texture, buffer, start, count,
                    ),
                    1 => batch.draw_zsprite_range_cached(
                        pass, cache, &page.texture, zshape, buffer, start, count, false,
                    ),
                    _ => batch.draw_zsprite_range_cached(
                        pass, cache, &page.texture, zshape, buffer, start, count, true,
                    ),
                }
            }
        }
        FastTarget::UnitAtlasPage(page) => {
            if let (Some(palette), Some(texture)) = (
                palette_set,
                unit_atlas.and_then(|atlas| atlas.page_texture(page)),
            ) {
                batch.draw_voxel_sprites_range_cached(
                    pass,
                    cache,
                    texture,
                    &palette.bind_group,
                    buffer,
                    start,
                    count,
                    rz_from_bucket(key.render_z),
                );
            }
        }
        FastTarget::UnitPosePage(page) => {
            if let (Some(texture), Some(palette)) = (
                pose_cache.and_then(|cache| cache.page_texture(page)),
                palette_set,
            ) {
                batch.draw_voxel_sprites_range_cached(
                    pass,
                    cache,
                    texture,
                    &palette.bind_group,
                    buffer,
                    start,
                    count,
                    rz_from_bucket(key.render_z),
                );
            }
        }
    }
}

/// Dispatch the already-lowered native Display sequence without re-sorting it.
///
/// Every run is a contiguous slice of one flat instance buffer. Texture page,
/// atlas family, and `SpriteInstance.depth` select only GPU state; none can
/// change the retained Display parent order carried by `TacticalDrawPlan`
/// for any pixel. Only a status run with a pulse marker is a barrier:
/// everything planned before it replays first.
pub(super) fn draw_native_object_pass<'a>(
    encoder: &mut wgpu::CommandEncoder,
    phase: ObjectDrawPhase,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    terrain: &mut TerrainDrawRenderer,
    tactical: [u32; 4],
    batch: &'a BatchRenderer,
    buffer: Option<(&'a wgpu::Buffer, u32)>,
    ground: &ObjectLayerPass,
    overlay_atlas: Option<&'a OverlayAtlas>,
    unit_atlas: Option<&'a UnitAtlas>,
    pose_cache: Option<&'a VxlPoseFrameCache>,
    sprite_atlas: Option<&'a SpriteAtlas>,
    palette_set: Option<&'a PaletteSet>,
    zshape: &'a wgpu::BindGroup,
    extras: Option<(
        &'a crate::render::selection_overlay::SelectionOverlay,
        &'a wgpu::Buffer,
        Option<&'a crate::render::batch::BatchTexture>,
    )>,
    lights: Option<&mut crate::render::combat_light::CombatLightRenderer>,
) -> TerrainBatchStats {
    draw_native_object_pass_counted(
        encoder,
        phase,
        color,
        depth,
        terrain,
        tactical,
        batch,
        buffer,
        ground,
        overlay_atlas,
        unit_atlas,
        pose_cache,
        sprite_atlas,
        palette_set,
        zshape,
        extras,
        lights,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_native_object_pass_counted<'a>(
    encoder: &mut wgpu::CommandEncoder,
    phase: ObjectDrawPhase,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    terrain: &mut TerrainDrawRenderer,
    tactical: [u32; 4],
    batch: &'a BatchRenderer,
    buffer: Option<(&'a wgpu::Buffer, u32)>,
    ground: &ObjectLayerPass,
    overlay_atlas: Option<&'a OverlayAtlas>,
    unit_atlas: Option<&'a UnitAtlas>,
    pose_cache: Option<&'a VxlPoseFrameCache>,
    sprite_atlas: Option<&'a SpriteAtlas>,
    palette_set: Option<&'a PaletteSet>,
    zshape: &'a wgpu::BindGroup,
    extras: Option<(
        &'a crate::render::selection_overlay::SelectionOverlay,
        &'a wgpu::Buffer,
        Option<&'a crate::render::batch::BatchTexture>,
    )>,
    mut lights: Option<&mut crate::render::combat_light::CombatLightRenderer>,
) -> (TerrainBatchStats, usize) {
    let mut stats = TerrainBatchStats::default();
    let mut draw_calls = 0usize;
    assert_eq!(
        buffer.map_or(0, |(_, count)| count as usize),
        ground.instances.len()
    );
    let packed_binding = |target| match target {
        ObjectTexture::UnitAtlasPage(page) => unit_atlas
            .and_then(|atlas| atlas.page_texture(page))
            .zip(palette_set)
            .map(|(texture, palette)| {
                (
                    &texture.bind_group,
                    &palette.bind_group,
                    PackedSpriteKind::Voxel,
                )
            }),
        ObjectTexture::UnitPosePage(page) => pose_cache
            .and_then(|cache| cache.page_texture(page))
            .zip(palette_set)
            .map(|(texture, palette)| {
                (
                    &texture.bind_group,
                    &palette.bind_group,
                    PackedSpriteKind::Voxel,
                )
            }),
        ObjectTexture::ShpPage(page) => sprite_atlas
            .and_then(|atlas| atlas.page(page))
            .map(|page| (&page.texture.bind_group, zshape, PackedSpriteKind::Shp)),
        ObjectTexture::SpriteAtlasEdit(page, crate::render::terrain_draw::TerrainPiece::Shadow) => {
            sprite_atlas.and_then(|atlas| atlas.page(page)).map(|page| {
                (
                    &page.texture.bind_group,
                    zshape,
                    PackedSpriteKind::IndexMask,
                )
            })
        }
        ObjectTexture::TerrainShp(crate::render::terrain_draw::TerrainPiece::Body) => {
            overlay_atlas.map(|atlas| (&atlas.texture.bind_group, zshape, PackedSpriteKind::Shp))
        }
        _ => {
            unreachable!("packed source classification is retained by lowering")
        }
    };
    let runs = match phase {
        ObjectDrawPhase::StaticTree => &ground.static_tree_runs,
        ObjectDrawPhase::BuildingBase => &ground.building_base_runs,
        ObjectDrawPhase::Display => &ground.runs,
    };
    let camera = batch.camera_uniform();
    #[cfg(test)]
    let intervals = terrain.depth_tested_edits() && !super::object_stages::SERIAL.get();
    #[cfg(not(test))]
    let intervals = terrain.depth_tested_edits();
    #[cfg(test)]
    let fast_mass_battle =
        terrain.mass_battle_fast_render() && !super::object_stages::SERIAL.get();
    #[cfg(not(test))]
    let fast_mass_battle = terrain.mass_battle_fast_render();
    let replay = StageReplay {
        color,
        depth,
        tactical,
        batch,
        buffer: buffer.map(|(buffer, _)| buffer),
        ground,
        runs,
        overlay_atlas,
        unit_atlas,
        pose_cache,
        sprite_atlas,
        palette_set,
        zshape,
        extras,
        fast_mass_battle,
    };
    let mut stages = ObjectStages::with_grid(
        [camera.screen_size[0] as u32, camera.screen_size[1] as u32],
        terrain.take_object_stages_grid(),
    );
    stages.set_fast_ordinary_only(fast_mass_battle);
    // In fast mass-battle mode, defer per-layer combat lights and surface lines
    // so they never split the unified Ordinary render pass mid-layer.
    let mut deferred_lights: Vec<usize> = Vec::new();
    let mut deferred_lines: Vec<SurfaceLineBatch> = Vec::new();
    let mut cursor = 0;
    while cursor < runs.len() {
        let run = &runs[cursor];
        match run.target {
            ObjectTexture::SurfaceLines(index) => {
                let lines = ground.line_batches[index];
                if let Some(rect) = terrain.surface_line_footprint(lines) {
                    if fast_mass_battle {
                        deferred_lines.push(lines);
                    } else {
                        stages.push(StageKind::Lines, rect, StageItem::Lines(lines));
                    }
                }
                cursor += 1;
                continue;
            }
            ObjectTexture::CombatLight(index) => {
                let lights = lights
                    .as_deref()
                    .expect("a System light has this frame's prepared renderer");
                let record = ground.light_record_base + index;
                if let Some(rect) = lights.footprint(record, tactical) {
                    if fast_mass_battle {
                        deferred_lights.push(record);
                    } else {
                        stages.push(StageKind::Light, rect, StageItem::Light(record));
                    }
                }
                cursor += 1;
                continue;
            }
            ObjectTexture::Status(index) => {
                let status = &ground.extras_runs[index];
                if extras.is_none() {
                    // Without an overlay or buffer no status store draws.
                } else if !fast_mass_battle
                    && super::object_extras::has_pulse_marker(status, &ground.extras_instances)
                {
                    let (drawn, calls) = replay.draw(
                        encoder,
                        terrain,
                        lights.as_deref_mut(),
                        stages.take(),
                    );
                    stats.accumulate(drawn);
                    draw_calls += calls;
                    super::object_extras::draw_status_runs(
                        encoder,
                        color,
                        depth,
                        terrain,
                        tactical,
                        batch,
                        extras.map(|(overlay, _, _)| overlay),
                        extras.map(|(_, buffer, _)| buffer),
                        &ground.extras_instances,
                        extras.and_then(|(_, _, font)| font),
                        &ground.extras_runs[index..index + 1],
                    );
                    draw_calls += 1;
                } else if let Some(rect) = super::object_extras::status_footprint(
                    terrain,
                    tactical,
                    status,
                    &ground.extras_instances,
                ) {
                    stages.push(StageKind::Ordinary, rect, StageItem::Status(index));
                }
                cursor += 1;
                continue;
            }
            _ => {}
        }
        if run.packed_parent.is_some() {
            // Unit73B140 shades the opaque source cache and composites once.
            // Native hull/turret/barrel source ownership survives atlas pages;
            // an ancillary SHP draw remains its own Convert490E50 operation.
            // See procedural_drawing_oracle/translucent_blitter_a.md.
            let start = cursor;
            cursor = packed_span_end(runs, cursor);
            if is_voxel_target(run.target) {
                if fast_mass_battle
                    && runs[start..cursor].iter().all(|r| {
                        (r.start..r.start + r.count)
                            .all(|idx| !is_warp_instance(&ground.instances[idx as usize], r.render_z))
                    })
                {
                    for (offset, r) in runs[start..cursor].iter().enumerate() {
                        let run_idx = start + offset;
                        for index in r.start..r.start + r.count {
                            if let Some(rect) =
                                terrain.piece_footprint(&ground.instances[index as usize], tactical)
                            {
                                stages.push(
                                    StageKind::Ordinary,
                                    rect,
                                    StageItem::Ordinary {
                                        run: run_idx,
                                        index,
                                    },
                                );
                            }
                        }
                    }
                    continue;
                }
                let pieces: Vec<_> = runs[start..cursor]
                    .iter()
                    .flat_map(|run| {
                        let binding = packed_binding(run.target);
                        (run.start..run.start + run.count).filter_map(move |index| {
                            let (source, material, kind) = binding?;
                            Some(PackedCompositePiece {
                                index,
                                instance: &ground.instances[index as usize],
                                source,
                                material,
                                kind,
                            })
                        })
                    })
                    .collect();
                plan_packed(
                    &mut stages,
                    terrain,
                    tactical,
                    PackedComposite {
                        pieces,
                        render_z: run.render_z,
                    },
                );
            } else if let Some((source, material, kind)) = packed_binding(run.target) {
                let translucent_slot = match run.target {
                    ObjectTexture::ShpPage(page) => Some(page + 1),
                    ObjectTexture::TerrainShp(crate::render::terrain_draw::TerrainPiece::Body) => {
                        Some(0)
                    }
                    _ => None,
                };
                #[cfg(test)]
                let fast_translucent = !super::object_stages::SERIAL.get();
                #[cfg(not(test))]
                let fast_translucent = true;
                // Every SHP instance remains its own original source blit.
                for index in run.start..run.start + run.count {
                    let instance = &ground.instances[index as usize];
                    if fast_mass_battle && !is_warp_instance(instance, run.render_z) {
                        if let Some(rect) = terrain.piece_footprint(instance, tactical) {
                            let item = match kind {
                                PackedSpriteKind::IndexMask => StageItem::FastShadow {
                                    run: start,
                                    index,
                                },
                                _ => StageItem::Ordinary { run: start, index },
                            };
                            stages.push(StageKind::Ordinary, rect, item);
                        }
                        continue;
                    }
                    if fast_translucent
                        && let Some(atlas_slot) = translucent_slot
                        && kind == PackedSpriteKind::Shp
                        && translucent_shp_eligible(instance, run.render_z)
                    {
                        if let Some(rect) = terrain.piece_footprint(instance, tactical) {
                            stages.push(
                                StageKind::TranslucentShp,
                                rect,
                                StageItem::TranslucentShp(TranslucentShpCommand {
                                    index,
                                    render_z: run.render_z,
                                    atlas_slot,
                                }),
                            );
                        }
                    } else {
                        let piece = PackedCompositePiece {
                            index,
                            instance,
                            source,
                            material,
                            kind,
                        };
                        plan_packed(
                            &mut stages,
                            terrain,
                            tactical,
                            PackedComposite {
                                pieces: vec![piece],
                                render_z: run.render_z,
                            },
                        );
                    }
                }
            }
            continue;
        }
        if let Some((piece, atlas_slot)) = destination_edit(run.target) {
            if fast_mass_battle {
                let is_shadow = piece == crate::render::terrain_draw::TerrainPiece::Shadow;
                for index in run.start..run.start + run.count {
                    if let Some(rect) =
                        terrain.piece_footprint(&ground.instances[index as usize], tactical)
                    {
                        let item = if is_shadow {
                            StageItem::FastShadow { run: cursor, index }
                        } else {
                            StageItem::Ordinary { run: cursor, index }
                        };
                        stages.push(StageKind::Ordinary, rect, item);
                    }
                }
                cursor += 1;
                continue;
            }
            // ReadOnly and ReadWrite edits each keep their order inside one
            // interval: waves, replays, or the live depth test
            // (`TerrainDrawRenderer::draw_span`).
            let kind = if intervals {
                StageKind::DepthTested
            } else if run.render_z == RenderZPolicy::ReadOnly {
                StageKind::EditReadOnly
            } else {
                StageKind::EditReadWrite
            };
            for index in run.start..run.start + run.count {
                if let Some(rect) =
                    terrain.piece_footprint(&ground.instances[index as usize], tactical)
                {
                    let command = DestinationEditCommand {
                        index,
                        piece,
                        render_z: run.render_z,
                        atlas_slot,
                    };
                    stages.push(kind, rect, StageItem::Edit(command));
                }
            }
            cursor += 1;
            continue;
        }
        for index in run.start..run.start + run.count {
            let instance = &ground.instances[index as usize];
            // Only an opaque body's unsafe signed candidates need manual
            // replay, one composite per instance: an ordinary run can coalesce
            // many Display parents, unlike native parent-grouped blend sources.
            if !fast_mass_battle
                && ((is_opaque_voxel_run(run) && voxel_needs_manual_depth(instance, camera))
                    || shp_needs_manual_depth(run, instance, camera))
            {
                if let Some((source, material, kind)) = packed_binding(run.target) {
                    let piece = PackedCompositePiece {
                        index,
                        instance,
                        source,
                        material,
                        kind,
                    };
                    let composite = PackedComposite {
                        pieces: vec![piece],
                        render_z: run.render_z,
                    };
                    plan_packed(&mut stages, terrain, tactical, composite);
                }
            } else if let Some(rect) = terrain.piece_footprint(instance, tactical) {
                let kind = if !fast_mass_battle && intervals && restarts_shadow_count(run, instance)
                {
                    StageKind::OpaqueBody
                } else {
                    StageKind::Ordinary
                };
                stages.push(kind, rect, StageItem::Ordinary { run: cursor, index });
            }
        }
        cursor += 1;
    }
    let final_stages = stages.take();
    terrain.return_object_stages_grid(stages.into_grid());
    let (drawn, calls) = replay.draw(encoder, terrain, lights.as_deref_mut(), final_stages);
    stats.accumulate(drawn);
    draw_calls += calls;
    if !deferred_lights.is_empty()
        && let Some(lights) = lights
    {
        let passes = lights.draw_records(encoder, tactical, &deferred_lights);
        terrain.note_external_passes(encoder, passes);
    }
    if !deferred_lines.is_empty() {
        terrain.draw_surface_lines(encoder, color, &deferred_lines);
    }
    (stats, draw_calls)
}

/// A composite with no visible pixels draws nothing and is not planned.
fn plan_packed<'a>(
    stages: &mut ObjectStages<StageItem<'a>>,
    terrain: &TerrainDrawRenderer,
    tactical: [u32; 4],
    composite: PackedComposite<'a>,
) {
    let Some(rect) = terrain.packed_footprint(&composite, tactical) else {
        return;
    };
    let kind = if packed_joins_waves(&composite) {
        StageKind::Packed
    } else {
        StageKind::PackedAlone
    };
    stages.push(kind, rect, StageItem::Packed(composite));
}

/// The frame state every stage replays against.
struct StageReplay<'a> {
    color: &'a wgpu::TextureView,
    depth: &'a wgpu::TextureView,
    tactical: [u32; 4],
    batch: &'a BatchRenderer,
    buffer: Option<&'a wgpu::Buffer>,
    ground: &'a ObjectLayerPass,
    runs: &'a [ObjectDrawRun],
    overlay_atlas: Option<&'a OverlayAtlas>,
    unit_atlas: Option<&'a UnitAtlas>,
    pose_cache: Option<&'a VxlPoseFrameCache>,
    sprite_atlas: Option<&'a SpriteAtlas>,
    palette_set: Option<&'a PaletteSet>,
    zshape: &'a wgpu::BindGroup,
    extras: Option<(
        &'a crate::render::selection_overlay::SelectionOverlay,
        &'a wgpu::Buffer,
        Option<&'a crate::render::batch::BatchTexture>,
    )>,
    fast_mass_battle: bool,
}

impl StageReplay<'_> {
    /// Replay `stages`; `lights` edits the light stages' records.
    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        terrain: &mut TerrainDrawRenderer,
        mut lights: Option<&mut crate::render::combat_light::CombatLightRenderer>,
        stages: Vec<(StageKind, Vec<StageItem<'_>>)>,
    ) -> (TerrainBatchStats, usize) {
        let mut stats = TerrainBatchStats::default();
        let mut draw_calls = 0usize;
        let buffer = || {
            self.buffer
                .expect("a sprite run has an uploaded instance buffer")
        };
        let (overlay_atlas, sprite_atlas) = (self.overlay_atlas, self.sprite_atlas);
        let atlas = |slot| {
            if slot == 0 {
                overlay_atlas.map(|atlas| &atlas.texture)
            } else {
                sprite_atlas
                    .and_then(|atlas| atlas.page(slot - 1))
                    .map(|page| &page.texture)
            }
        };
        // A destination edit's last pass only draws into the live colour and
        // depth, so the next ordinary pass records it first. The strict-order
        // test reference keeps it in a pass of its own.
        #[cfg(test)]
        let joins = !super::object_stages::SERIAL.get();
        #[cfg(not(test))]
        let joins = true;
        let mut tail = None;
        for (kind, items) in stages {
            if !(joins && matches!(kind, StageKind::Ordinary | StageKind::OpaqueBody))
                && let Some(tail) = tail.take()
            {
                stats.passes += terrain.flush_tail(
                    encoder,
                    self.color,
                    self.depth,
                    tail,
                    self.batch,
                    &atlas,
                    buffer(),
                );
            }
            match kind {
                StageKind::DepthTested if !one_edit_family(&items) => {
                    let (span, span_tail) =
                        self.draw_interval(encoder, terrain, &atlas, buffer(), items);
                    stats.accumulate(span);
                    tail = span_tail;
                }
                StageKind::Ordinary | StageKind::OpaqueBody => {
                    let mut pass = crate::app::presentation::sidebar_render::begin_main_load_pass(
                        encoder, self.color, self.depth,
                    );
                    if let Some(tail) = tail.take() {
                        terrain.record_tail(&mut pass, &tail, self.batch, &atlas, buffer());
                    }
                    let [x, y, width, height] = self.tactical;
                    pass.set_scissor_rect(x, y, width, height);
                    let mut bind_cache = PassBindCache::new();
                    let mut items = items.iter().peekable();
                    while let Some(item) = items.next() {
                        match *item {
                            StageItem::Ordinary { run, index: start } => {
                                let mut count = 1;
                                while items
                                    .next_if(|next| {
                                        matches!(next, StageItem::Ordinary { run: next_run, index }
                                            if *next_run == run && *index == start + count)
                                    })
                                    .is_some()
                                {
                                    count += 1;
                                }
                                self.draw_ordinary(
                                    &mut pass,
                                    &mut bind_cache,
                                    &self.runs[run],
                                    buffer(),
                                    start,
                                    count,
                                );
                            }
                            StageItem::FastShadow { run, index: start } => {
                                let mut count = 1;
                                while items
                                    .next_if(|next| {
                                        matches!(next, StageItem::FastShadow { run: next_run, index }
                                            if *next_run == run && *index == start + count)
                                    })
                                    .is_some()
                                {
                                    count += 1;
                                }
                                self.draw_fast_shadow(
                                    &mut pass,
                                    &mut bind_cache,
                                    &self.runs[run],
                                    buffer(),
                                    start,
                                    count,
                                );
                            }
                            StageItem::Status(index) => {
                                let (overlay, extras_buffer, font) =
                                    self.extras.expect("planned status has its overlay");
                                super::object_extras::draw_status_run(
                                    &mut pass,
                                    self.batch,
                                    overlay,
                                    extras_buffer,
                                    font,
                                    &self.ground.extras_instances,
                                    &self.ground.extras_runs[index],
                                    1,
                                    self.fast_mass_battle,
                                );
                                bind_cache.note_external_draws(1);
                                bind_cache.reset();
                            }
                            _ => unreachable!("an ordinary stage holds ordinary draws, fast shadows and status"),
                        }
                    }
                    draw_calls += bind_cache.draw_calls();
                    // Ordinary draws are submission boundaries as well as
                    // ordering fences. Many alternating Bullet/Anim parents must
                    // not fill Metal's native command-buffer pool before the
                    // frame reaches submission.
                    drop(pass);
                    terrain.note_external_passes(encoder, 1);
                }
                StageKind::Packed | StageKind::PackedAlone => {
                    let composites: Vec<_> = items
                        .into_iter()
                        .map(|item| match item {
                            StageItem::Packed(composite) => composite,
                            _ => unreachable!("a packed stage holds packed composites"),
                        })
                        .collect();
                    let (span, span_tail) = terrain.draw_packed_span(
                        encoder,
                        self.color,
                        self.depth,
                        self.batch,
                        buffer(),
                        &composites,
                        self.tactical,
                    );
                    stats.accumulate(span);
                    tail = span_tail;
                }
                StageKind::TranslucentShp => {
                    let commands: Vec<_> = items
                        .into_iter()
                        .map(|item| match item {
                            StageItem::TranslucentShp(command) => command,
                            _ => unreachable!("a translucent SHP stage holds translucent commands"),
                        })
                        .collect();
                    let (span, span_tail) = terrain.draw_translucent_span(
                        encoder,
                        self.color,
                        self.depth,
                        self.batch,
                        &atlas,
                        buffer(),
                        &self.ground.instances,
                        &commands,
                        self.tactical,
                    );
                    stats.accumulate(span);
                    tail = span_tail;
                }
                StageKind::EditReadOnly | StageKind::EditReadWrite | StageKind::DepthTested => {
                    let commands = items.into_iter().map(|item| match item {
                        StageItem::Edit(command) => command,
                        _ => unreachable!("an edit stage holds destination edits"),
                    });
                    let (span, span_tail) = terrain.draw_span_tail(
                        encoder,
                        self.color,
                        self.depth,
                        self.batch,
                        &atlas,
                        buffer(),
                        &self.ground.instances,
                        commands,
                        self.tactical,
                    );
                    stats.accumulate(span);
                    tail = span_tail;
                }
                StageKind::Light => {
                    let records: Vec<_> = items
                        .into_iter()
                        .map(|item| match item {
                            StageItem::Light(record) => record,
                            _ => unreachable!("a light stage holds light records"),
                        })
                        .collect();
                    let lights = lights
                        .as_deref_mut()
                        .expect("a planned light has its renderer");
                    let passes = lights.draw_records(encoder, self.tactical, &records);
                    terrain.note_external_passes(encoder, passes);
                }
                StageKind::Lines => {
                    let ranges: Vec<_> = items
                        .into_iter()
                        .map(|item| match item {
                            StageItem::Lines(range) => range,
                            _ => unreachable!("a line stage holds surface-line ranges"),
                        })
                        .collect();
                    terrain.draw_surface_lines(encoder, self.color, &ranges);
                }
            }
        }
        if let Some(tail) = tail {
            stats.passes += terrain.flush_tail(
                encoder,
                self.color,
                self.depth,
                tail,
                self.batch,
                &atlas,
                buffer(),
            );
        }
        (stats, draw_calls)
    }

    /// A mixed depth-tested stage: its edits and opaque bodies in parent
    /// order, adjacent instances of one run as one range.
    fn draw_interval<'a>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        terrain: &mut TerrainDrawRenderer,
        atlas: &impl Fn(usize) -> Option<&'a crate::render::batch::BatchTexture>,
        buffer: &wgpu::Buffer,
        items: Vec<StageItem<'_>>,
    ) -> (
        TerrainBatchStats,
        Option<crate::render::terrain_draw::LiveTail>,
    ) {
        let mut bodies: Vec<(usize, u32, u32)> = Vec::new();
        let mut draws = Vec::with_capacity(items.len());
        for item in items {
            match item {
                StageItem::Edit(command) => draws.push(IntervalDraw::Edit(command)),
                StageItem::Ordinary { run, index } => {
                    if let Some(IntervalDraw::Body(last)) = draws.last() {
                        let (last_run, start, count) = &mut bodies[*last as usize];
                        if *last_run == run && *start + *count == index {
                            *count += 1;
                            continue;
                        }
                    }
                    draws.push(IntervalDraw::Body(bodies.len() as u32));
                    bodies.push((run, index, 1));
                }
                _ => unreachable!("a depth-tested stage holds edits and opaque bodies"),
            }
        }
        let [x, y, width, height] = self.tactical;
        terrain.draw_interval_tail(
            encoder,
            self.color,
            self.depth,
            self.batch,
            atlas,
            buffer,
            &self.ground.instances,
            &draws,
            self.tactical,
            |pass, body| {
                let (run, start, count) = bodies[body as usize];
                let run = &self.runs[run];
                match run.target {
                    ObjectTexture::ShpPage(page) => {
                        if let Some(page) = self.sprite_atlas.and_then(|atlas| atlas.page(page)) {
                            pass.set_scissor_rect(x, y, width, height);
                            self.batch.draw_zsprite_counted_range(
                                pass,
                                &page.texture,
                                self.zshape,
                                buffer,
                                start,
                                count,
                                run.render_z == RenderZPolicy::ReadWrite,
                            );
                        }
                    }
                    ObjectTexture::UnitAtlasPage(page) => {
                        if let (Some(palette), Some(texture)) = (
                            self.palette_set,
                            self.unit_atlas.and_then(|atlas| atlas.page_texture(page)),
                        ) {
                            pass.set_scissor_rect(x, y, width, height);
                            self.batch.draw_voxel_counted_range(
                                pass,
                                texture,
                                &palette.bind_group,
                                buffer,
                                start,
                                count,
                            );
                        }
                    }
                    ObjectTexture::UnitPosePage(page) => {
                        if let (Some(palette), Some(texture)) = (
                            self.palette_set,
                            self.pose_cache.and_then(|cache| cache.page_texture(page)),
                        ) {
                            pass.set_scissor_rect(x, y, width, height);
                            self.batch.draw_voxel_counted_range(
                                pass,
                                texture,
                                &palette.bind_group,
                                buffer,
                                start,
                                count,
                            );
                        }
                    }
                    _ => unreachable!("only SHP and voxel pages hold opaque bodies"),
                }
            },
        )
    }

    fn draw_fast_shadow<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        cache: &mut PassBindCache,
        run: &ObjectDrawRun,
        buffer: &'pass wgpu::Buffer,
        start: u32,
        count: u32,
    ) {
        let texture = match run.target {
            ObjectTexture::SpriteAtlasEdit(page, _) | ObjectTexture::ShpPage(page) => self
                .sprite_atlas
                .and_then(|atlas| atlas.page(page))
                .map(|p| &p.texture),
            ObjectTexture::TerrainShp(_) => self.overlay_atlas.map(|atlas| &atlas.texture),
            _ => None,
        };
        let Some(texture) = texture else {
            return;
        };
        match run.render_z {
            RenderZPolicy::None => {
                self.batch
                    .draw_passthrough_shadow_range_cached(pass, cache, texture, buffer, start, count)
            }
            RenderZPolicy::ReadOnly => self.batch.draw_zsprite_shadow_range_cached(
                pass,
                cache,
                texture,
                self.zshape,
                buffer,
                start,
                count,
                false,
            ),
            RenderZPolicy::ReadWrite | RenderZPolicy::AlphaReadWrite => {
                self.batch.draw_zsprite_shadow_range_cached(
                    pass,
                    cache,
                    texture,
                    self.zshape,
                    buffer,
                    start,
                    count,
                    true,
                )
            }
        }
    }

    fn draw_ordinary<'pass>(
        &'pass self,
        pass: &mut wgpu::RenderPass<'pass>,
        cache: &mut PassBindCache,
        run: &ObjectDrawRun,
        buffer: &'pass wgpu::Buffer,
        start: u32,
        count: u32,
    ) {
        let batch = self.batch;
        match run.target {
            ObjectTexture::SurfaceLines(_)
            | ObjectTexture::CombatLight(_)
            | ObjectTexture::Status(_) => {
                unreachable!("surface commands replay before sprite dispatch")
            }
            ObjectTexture::TerrainShp(_) => {
                if let Some(atlas) = self.overlay_atlas {
                    match run.render_z {
                        RenderZPolicy::None => batch.draw_passthrough_range_cached(
                            pass,
                            cache,
                            &atlas.texture,
                            buffer,
                            start,
                            count,
                        ),
                        RenderZPolicy::ReadOnly => batch.draw_zsprite_range_cached(
                            pass,
                            cache,
                            &atlas.texture,
                            self.zshape,
                            buffer,
                            start,
                            count,
                            false,
                        ),
                        RenderZPolicy::ReadWrite | RenderZPolicy::AlphaReadWrite => batch
                            .draw_zsprite_range_cached(
                                pass,
                                cache,
                                &atlas.texture,
                                self.zshape,
                                buffer,
                                start,
                                count,
                                true,
                            ),
                    }
                }
            }
            ObjectTexture::SpriteAtlasEdit(page, _) => {
                if let Some(texture) = self.sprite_atlas.and_then(|atlas| atlas.page(page)) {
                    match run.render_z {
                        RenderZPolicy::None => batch.draw_passthrough_range_cached(
                            pass,
                            cache,
                            &texture.texture,
                            buffer,
                            start,
                            count,
                        ),
                        RenderZPolicy::ReadOnly => batch.draw_zsprite_range_cached(
                            pass,
                            cache,
                            &texture.texture,
                            self.zshape,
                            buffer,
                            start,
                            count,
                            false,
                        ),
                        RenderZPolicy::ReadWrite | RenderZPolicy::AlphaReadWrite => batch
                            .draw_zsprite_range_cached(
                                pass,
                                cache,
                                &texture.texture,
                                self.zshape,
                                buffer,
                                start,
                                count,
                                true,
                            ),
                    }
                }
            }
            ObjectTexture::UnitAtlasPage(page) => {
                if let (Some(palette), Some(texture)) = (
                    self.palette_set,
                    self.unit_atlas.and_then(|atlas| atlas.page_texture(page)),
                ) {
                    batch.draw_voxel_sprites_range_cached(
                        pass,
                        cache,
                        texture,
                        &palette.bind_group,
                        buffer,
                        start,
                        count,
                        run.render_z,
                    );
                }
            }
            ObjectTexture::UnitPosePage(page) => {
                if let (Some(texture), Some(palette)) = (
                    self.pose_cache.and_then(|cache| cache.page_texture(page)),
                    self.palette_set,
                ) {
                    batch.draw_voxel_sprites_range_cached(
                        pass,
                        cache,
                        texture,
                        &palette.bind_group,
                        buffer,
                        start,
                        count,
                        run.render_z,
                    );
                }
            }
            ObjectTexture::ShpPage(page) => {
                if let Some(texture) = self.sprite_atlas.and_then(|atlas| atlas.page(page)) {
                    // The plan's Z policy selects the native leaf family:
                    // buildings write (`0x6E00` -> `0x004990e0`), everything
                    // else tests only (`0x2E00` -> `0x00494b60`).
                    match run.render_z {
                        RenderZPolicy::None => batch.draw_passthrough_range_cached(
                            pass,
                            cache,
                            &texture.texture,
                            buffer,
                            start,
                            count,
                        ),
                        RenderZPolicy::ReadOnly => batch.draw_zsprite_range_cached(
                            pass,
                            cache,
                            &texture.texture,
                            self.zshape,
                            buffer,
                            start,
                            count,
                            false,
                        ),
                        RenderZPolicy::ReadWrite | RenderZPolicy::AlphaReadWrite => batch
                            .draw_zsprite_range_cached(
                                pass,
                                cache,
                                &texture.texture,
                                self.zshape,
                                buffer,
                                start,
                                count,
                                true,
                            ),
                    }
                }
            }
        }
    }
}

/// Whether a depth-tested stage is all edits of one Z policy, which
/// [`TerrainDrawRenderer::draw_span_tail`] schedules by itself.
fn one_edit_family(items: &[StageItem<'_>]) -> bool {
    let mut policy = None;
    items.iter().all(|item| match item {
        StageItem::Edit(command) => *policy.get_or_insert(command.render_z) == command.render_z,
        _ => false,
    })
}

/// Whether an ordinary draw can join a depth-tested interval: a Z-tested SHP
/// or opaque voxel body whose every drawn pixel replaces the destination. Such
/// a store leaves no trace of what it covered, so it restarts the pixel's shadow
/// count. The alpha these conditions rule out is exactly `opaque_palette`'s and
/// `apply_fx`'s (zsprite_shader.wgsl / sprite_voxel_shader.wgsl); `AlphaReadWrite`
/// may blend per pixel.
fn restarts_shadow_count(
    run: &ObjectDrawRun,
    instance: &crate::render::batch::SpriteInstance,
) -> bool {
    let shp_ok = matches!(run.target, ObjectTexture::ShpPage(_))
        && matches!(
            run.render_z,
            RenderZPolicy::ReadOnly | RenderZPolicy::ReadWrite
        )
        && instance.draw_state.fx_flags == 0;
    let voxel_ok = is_voxel_target(run.target)
        && run.render_z == RenderZPolicy::ReadOnly
        && instance.draw_state.fx_flags & !crate::render::draw_state::FX_SINKING_CLIP == 0;
    (shp_ok || voxel_ok)
        && instance.alpha == 1.0
        && instance.draw_state.native_selector_bits() == 0
        && instance.draw_state.fx_params[0] == 1.0
        && instance.palette_light.0[0] >> 24 != 0
}

/// Only fully opaque, native-paletted body stores have selector0 copy
/// semantics. Shadows/compatibility alpha and unsupported FX retain their
/// existing owners; sinking changes admission, already shared by both shaders.
fn is_opaque_voxel_run(run: &ObjectDrawRun) -> bool {
    run.packed_parent.is_none()
        && is_voxel_target(run.target)
        && run.render_z == RenderZPolicy::ReadOnly
}

/// Selector-0 copy semantics, which the packed replay reproduces.
fn copies_opaquely(instance: &crate::render::batch::SpriteInstance) -> bool {
    instance.draw_state.native_selector_bits() == 0
        && instance.alpha == 1.0
        && instance.draw_state.fx_params[0] == 1.0
        && instance.draw_state.fx_flags & !crate::render::draw_state::FX_SINKING_CLIP == 0
        && instance.palette_light.0[0] >> 24 != 0
}

/// Whether an opaque SHP body that writes Z (building bodies: leaves
/// 0x004958D0 / 0x004990E0) can reach a negative signed candidate. Native
/// always draws one; the depth test refuses it wherever its low 16 bits are
/// not below the stored word (zsprite_shader.wgsl `fs_write`), so such a body
/// replays through the packed path's signed compare.
///
/// RESIDUAL: in a depth-tested interval that replay leaves the pixels' shadow
/// count as it was, where the ordinary store restarts it
/// ([`restarts_shadow_count`]). Only bodies about 32K rows from the Z seed
/// replay this way.
fn shp_needs_manual_depth(
    run: &ObjectDrawRun,
    instance: &crate::render::batch::SpriteInstance,
    camera: crate::render::batch::CameraUniform,
) -> bool {
    let round = |value: f32| value.round_ties_even() as i32;
    run.packed_parent.is_none()
        && matches!(run.target, ObjectTexture::ShpPage(_))
        && run.render_z == RenderZPolicy::ReadWrite
        && copies_opaquely(instance)
        && crate::render::native_z::shp_candidate_may_be_negative(
            [round(instance.position[1]), round(instance.size[1]).max(1)],
            round(instance.z_adjust),
            camera.native_z_origin_row(),
        )
}

fn voxel_needs_manual_depth(
    instance: &crate::render::batch::SpriteInstance,
    camera: crate::render::batch::CameraUniform,
) -> bool {
    if !copies_opaquely(instance) {
        return false;
    }
    // GPU location13 aliases the CPU's zshape_origin as voxel z_rect.
    let rect = if instance.zshape_origin[1] > 0.0 {
        instance.zshape_origin
    } else {
        [instance.position[1], instance.size[1]]
    };
    let rect_top = rect[0].round() as i32;
    let rect_height = (rect[1].round() as i32).max(1);
    let mut clip = camera.view_rows(instance.draw_state.fx_params[3]);
    if instance.draw_state.fx_flags & crate::render::draw_state::FX_SINKING_CLIP != 0 {
        clip[1] = clip[1].min(instance.draw_state.sinking_row.round_ties_even() as i32);
    }
    if instance.z_gradient
        & (crate::render::native_z::Z_GRADIENT_VOXEL_VIEW_CLIP_FLAG
            | crate::render::native_z::Z_GRADIENT_VOXEL_BRIDGE_SPLIT_FLAG)
        != 0
        && (clip[1] <= clip[0] || clip[1] <= rect_top)
    {
        return false;
    }
    crate::render::native_z::voxel_depth_range(
        [rect_top, rect_height],
        instance.z_gradient,
        instance.z_adjust.round() as i32,
        camera.native_z_origin_row(),
        clip,
    )
    .is_none_or(|[min, max]| min < 0 || max > i32::from(u16::MAX))
}

fn is_voxel_target(target: ObjectTexture) -> bool {
    matches!(
        target,
        ObjectTexture::UnitAtlasPage(_) | ObjectTexture::UnitPosePage(_)
    )
}

/// Only consecutive voxel pieces owned by the same native source-cache draw
/// share the final destination operation. Ordinary, SHP and other parents fence it.
fn packed_span_end(runs: &[ObjectDrawRun], start: usize) -> usize {
    let first = &runs[start];
    let mut end = start + 1;
    if is_voxel_target(first.target) {
        while end < runs.len()
            && is_voxel_target(runs[end].target)
            && runs[end].packed_parent == first.packed_parent
            && runs[end].render_z == first.render_z
        {
            end += 1;
        }
    }
    end
}

fn destination_edit(
    target: ObjectTexture,
) -> Option<(crate::render::terrain_draw::TerrainPiece, usize)> {
    match target {
        ObjectTexture::TerrainShp(piece) => Some((piece, 0)),
        ObjectTexture::SpriteAtlasEdit(page, piece) => Some((piece, page + 1)),
        _ => None,
    }
}

#[cfg(all(test, tests_app_presentation_render))]
mod tests {
    use super::super::draw_plan_lowering::{
        NativeDisplayOrder, ObjectPieceInstance, OwnedPlannedObject, lower_ground_object_instances,
    };
    use super::*;
    use crate::render::batch::SpriteInstance;
    use crate::render::draw_state::DrawState;
    use crate::render::tactical_draw_plan::SpriteEncoding;

    #[test]
    fn opaque_voxel_manual_depth_preserves_effect_owners() {
        let camera = crate::render::terrain_draw_gpu_tests::camera([64, 96]);
        let mut safe = SpriteInstance {
            position: [27.0, 43.0],
            size: [18.0, 15.0],
            alpha: 1.0,
            tint: crate::map::lighting::DEFAULT_TINT,
            palette_light: crate::render::palette_light::PaletteLight::new(
                [1000; 3], 53, 1000, true,
            ),
            draw_state: DrawState::default(),
            z_adjust: -65.0,
            ..Default::default()
        };
        let mut unsafe_body = safe;
        // Supplied render boundary near signed zero, using the real shader axis.
        unsafe_body.position[1] = 32768.0;
        assert!(!voxel_needs_manual_depth(&safe, camera));
        assert!(voxel_needs_manual_depth(&unsafe_body, camera));
        for target in [
            ObjectTexture::UnitAtlasPage(0),
            ObjectTexture::UnitAtlasPage(1),
            ObjectTexture::UnitPosePage(0),
            ObjectTexture::UnitPosePage(3),
        ] {
            assert!(is_opaque_voxel_run(&ObjectDrawRun {
                target,
                render_z: RenderZPolicy::ReadOnly,
                packed_parent: None,
                start: 0,
                count: 5
            }));
        }
        unsafe_body.draw_state.fx_flags = crate::render::draw_state::FX_SHADOW;
        assert!(
            !voxel_needs_manual_depth(&unsafe_body, camera),
            "shadow must keep its source owner"
        );
        unsafe_body.draw_state.fx_flags = crate::render::draw_state::FX_SINKING_CLIP;
        assert!(voxel_needs_manual_depth(&unsafe_body, camera));
        unsafe_body.alpha = 0.5;
        assert!(
            !voxel_needs_manual_depth(&unsafe_body, camera),
            "compatibility alpha retains its own shading"
        );
        safe.zshape_origin = [32768.0, 15.0];
        assert!(
            voxel_needs_manual_depth(&safe, camera),
            "the shared composite rect owns row Z"
        );

        // Sinking waterline clip feeds the bottom-seeded Z walk: an unclipped
        // sunken bottom reaching negative Z stays safely non-negative once
        // clamped to its retained waterline.
        let mut sinking = SpriteInstance {
            position: [0.0, 20.0],
            size: [16.0, 40.0],
            alpha: 1.0,
            tint: crate::map::lighting::DEFAULT_TINT,
            palette_light: crate::render::palette_light::PaletteLight::new(
                [1000; 3], 53, 1000, true,
            ),
            draw_state: DrawState::default(),
            z_adjust: -32705.0,
            z_gradient: crate::render::native_z::pack_voxel_z_gradient(
                crate::render::native_z::ZGradient::Vertical,
                false,
            ),
            zshape_origin: [20.0, 40.0],
            ..Default::default()
        };
        assert!(
            voxel_needs_manual_depth(&sinking, camera),
            "unclipped bottom 60 reaches negative Z with z_adjust -32705"
        );
        crate::render::sinking::apply_waterline_clip(&mut sinking.draw_state, Some(45));
        assert!(
            !voxel_needs_manual_depth(&sinking, camera),
            "waterline clip at row 45 keeps bottom-seeded Z non-negative"
        );
        // Once fully submerged at or below the waterline, every fragment is
        // clipped away and does not need a manual-depth replay pass.
        crate::render::sinking::apply_waterline_clip(&mut sinking.draw_state, Some(20));
        assert!(
            !voxel_needs_manual_depth(&sinking, camera),
            "fully submerged sinking unit skips manual-depth replay"
        );
    }

    #[test]
    fn a_writing_shp_body_near_signed_zero_replays_manually() {
        let camera = crate::render::terrain_draw_gpu_tests::camera([64, 96]);
        let mut body = SpriteInstance {
            position: [27.0, 43.0],
            size: [18.0, 15.0],
            alpha: 1.0,
            tint: crate::map::lighting::DEFAULT_TINT,
            palette_light: crate::render::palette_light::PaletteLight::new(
                [1000; 3], 53, 1000, true,
            ),
            draw_state: DrawState::default(),
            z_adjust: -65.0,
            ..Default::default()
        };
        let mut run = ObjectDrawRun {
            target: ObjectTexture::ShpPage(0),
            render_z: RenderZPolicy::ReadWrite,
            packed_parent: None,
            start: 0,
            count: 1,
        };
        assert!(!shp_needs_manual_depth(&run, &body, camera));
        // Rows whose unstepped seed is about 100 above signed zero.
        body.position[1] = (camera.native_z_origin_row() + 32_668) as f32;
        assert!(shp_needs_manual_depth(&run, &body, camera));
        run.render_z = RenderZPolicy::ReadOnly;
        assert!(
            !shp_needs_manual_depth(&run, &body, camera),
            "a read-only body tests a negative candidate as 0 instead"
        );
    }

    /// A shimmered Unit can borrow the same terrain texture as an ordinary tree.
    /// Its packed Convert blit is a fence even though both are TerrainShp sources.
    fn destination_span_end(runs: &[ObjectDrawRun], start: usize) -> usize {
        let mut end = start;
        while end < runs.len()
            && runs[end].packed_parent.is_none()
            && destination_edit(runs[end].target).is_some()
        {
            end += 1;
        }
        end
    }

    #[test]
    fn tree_and_shadow_edits_do_not_absorb_a_following_mirage_blend() {
        use crate::render::terrain_draw::TerrainPiece;
        let order = NativeDisplayOrder::new(&[1, 2, 3]);
        let piece = |kind, bits| ObjectPieceInstance {
            target: ObjectTexture::TerrainShp(kind),
            render_z: RenderZPolicy::ReadOnly,
            instance: SpriteInstance {
                draw_state: DrawState {
                    fx_params: [1.0, bits as f32, 1.0, 0.0],
                    ..Default::default()
                },
                ..Default::default()
            },
        };
        let pass = lower_ground_object_instances(vec![
            OwnedPlannedObject::object(
                order.object_draw(1, SpriteEncoding::Terrain).unwrap(),
                vec![piece(TerrainPiece::Body, 0), piece(TerrainPiece::Shadow, 0)],
            ),
            OwnedPlannedObject::object(
                order.object_draw(2, SpriteEncoding::Plain).unwrap(),
                vec![piece(TerrainPiece::Body, 4), piece(TerrainPiece::Shadow, 0)],
            ),
            OwnedPlannedObject::object(
                order.object_draw(3, SpriteEncoding::Plain).unwrap(),
                vec![piece(TerrainPiece::Body, 0)],
            ),
        ]);
        assert_eq!(destination_span_end(&pass.runs, 0), 2);
        assert_eq!(pass.runs[2].packed_parent, Some(2));
        assert_eq!(packed_span_end(&pass.runs, 2), 3);
        assert_eq!(destination_span_end(&pass.runs, 3), pass.runs.len());
    }

    #[test]
    fn no_z_anim_shadow_fences_depth_edits_in_retained_parent_order() {
        use crate::render::terrain_draw::TerrainPiece;
        let order = NativeDisplayOrder::new(&[9, 3]);
        let piece = |page, render_z| ObjectPieceInstance {
            target: ObjectTexture::SpriteAtlasEdit(page, TerrainPiece::Shadow),
            render_z,
            instance: SpriteInstance {
                draw_state: DrawState::from_native_selector(0, 1),
                ..Default::default()
            },
        };
        let pass = lower_ground_object_instances(vec![
            OwnedPlannedObject::object(
                order.object_draw(3, SpriteEncoding::Plain).unwrap(),
                vec![piece(0, RenderZPolicy::ReadOnly)],
            ),
            OwnedPlannedObject::object(
                order.object_draw(9, SpriteEncoding::Plain).unwrap(),
                vec![
                    piece(1, RenderZPolicy::ReadOnly),
                    piece(0, RenderZPolicy::None),
                ],
            ),
        ]);
        assert_eq!(pass.owners, [9, 9, 3]);
        assert_eq!(destination_span_end(&pass.runs, 0), 1);
        assert_eq!(pass.runs[1].packed_parent, Some(9));
        assert_eq!(packed_span_end(&pass.runs, 1), 2);
        assert_eq!(destination_span_end(&pass.runs, 2), 3);
    }
}

#[cfg(all(test, tests_app_presentation_render))]
#[path = "terrain_ground_gpu_tests.rs"]
mod terrain_ground_gpu_tests;

#[cfg(all(test, tests_app_presentation_render))]
#[path = "naval_sinking_gpu_tests.rs"]
mod naval_sinking_gpu_tests;

#[cfg(all(test, tests_app_presentation_render))]
#[path = "projectile_shape_gpu_tests.rs"]
mod projectile_shape_gpu_tests;

#[cfg(all(test, tests_app_presentation_render))]
#[path = "projectile_submission_gpu_tests.rs"]
mod projectile_submission_gpu_tests;

#[cfg(all(test, tests_app_presentation_render))]
#[path = "packed_material_gpu_tests.rs"]
mod packed_material_gpu_tests;

#[cfg(all(test, tests_app_presentation_render))]
#[path = "infantry_berserk_gpu_tests.rs"]
mod infantry_berserk_gpu_tests;

#[cfg(all(test, tests_app_presentation_render))]
#[path = "projectile_voxel_gpu_tests.rs"]
mod projectile_voxel_gpu_tests;

#[cfg(all(test, tests_app_presentation_render))]
#[path = "welding_gpu_tests.rs"]
mod welding_gpu_tests;

#[cfg(all(test, tests_app_presentation_render))]
#[path = "anim_shadow_gpu_tests.rs"]
mod anim_shadow_gpu_tests;
