use super::super::*;
use super::super::viewport::{f32_array_eq, viewports_eq};

#[test]
fn f32_array_eq_is_bitwise_exact() {
    assert!(f32_array_eq(&[0.0, 1.0, -0.0, 2.5], &[0.0, 1.0, -0.0, 2.5]));
    assert!(!f32_array_eq(&[0.0, 1.0], &[-0.0, 1.0]));
    assert!(f32_array_eq(&[f32::NAN], &[f32::NAN]));
}

#[test]
fn viewports_eq_checks_length_and_all_fields() {
    let vp = D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: 3840.0,
        Height: 2160.0,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    assert!(viewports_eq(&[vp], &[vp]));
    assert!(!viewports_eq(&[vp], &[vp, vp]));
    let mut neg_zero = vp;
    neg_zero.TopLeftX = -0.0;
    assert!(!viewports_eq(&[vp], &[neg_zero]));
    let mut diff_depth = vp;
    diff_depth.MaxDepth = 0.5;
    assert!(!viewports_eq(&[vp], &[diff_depth]));
}

#[test]
fn empty_viewport_and_scissor_updates_are_never_suppressed() {
    let mut state = State::default();
    let vp = D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: 1920.0,
        Height: 1080.0,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    let rect = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    // Empty cache + empty update must always emit (not suppressed).
    assert!(state.cache_viewports(&[]));
    assert!(state.cache_viewports(&[]));
    assert!(state.cache_scissors(&[]));
    assert!(state.cache_scissors(&[]));

    // Non-empty update emits once, then deduplicates.
    assert!(state.cache_viewports(&[vp]));
    assert!(!state.cache_viewports(&[vp]));
    assert!(state.cache_scissors(&[rect]));
    assert!(!state.cache_scissors(&[rect]));

    // Bitwise difference (-0.0 vs +0.0) must emit.
    let mut neg_vp = vp;
    neg_vp.TopLeftX = -0.0;
    assert!(state.cache_viewports(&[neg_vp]));
    assert!(!state.cache_viewports(&[neg_vp]));

    // Explicit empty update after non-empty must emit, clear cache, and let next non-empty emit.
    assert!(state.cache_viewports(&[]));
    assert!(state.cache_viewports(&[]));
    assert!(state.cache_viewports(&[vp]));

    assert!(state.cache_scissors(&[]));
    assert!(state.cache_scissors(&[]));
    assert!(state.cache_scissors(&[rect]));
}

#[test]
fn pipeline_switch_and_clear_preserve_and_reset_cached_fixed_state() {
    let mut state = State::default();
    let vp = D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: 2560.0,
        Height: 1440.0,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    let rect = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let blend = [1.0, 0.5, 0.25, 1.0];

    assert!(state.cache_topology(4));
    assert!(state.cache_viewports(&[vp]));
    assert!(state.cache_scissors(&[rect]));
    assert!(state.cache_blend_factor(Some(&blend)));
    assert!(state.cache_stencil_ref(0x7F));
    assert!(state.cache_depth_bounds(0.1, 0.9));

    // Pipeline switch keeps fixed-function cache intact for subsequent deduplication.
    state.set_pipeline(0xDEAD_BEEF as crate::object::This);
    assert!(!state.cache_topology(4));
    assert!(!state.cache_viewports(&[vp]));
    assert!(!state.cache_scissors(&[rect]));
    assert!(!state.cache_blend_factor(Some(&blend)));
    assert!(!state.cache_stencil_ref(0x7F));
    assert!(!state.cache_depth_bounds(0.1, 0.9));

    // State::clear() (on list reset) invalidates every fixed-function cache entry.
    state.clear();
    assert!(state.cache_topology(4));
    assert!(state.cache_viewports(&[vp]));
    assert!(state.cache_scissors(&[rect]));
    assert!(state.cache_blend_factor(Some(&blend)));
    assert!(state.cache_stencil_ref(0x7F));
    assert!(state.cache_depth_bounds(0.1, 0.9));
}

#[test]
#[ignore = "benchmark"]
fn benchmark_fixed_state_cache_and_qi() {
    use std::hint::black_box;
    use std::time::Instant;

    const CALLS: usize = 12_000;
    let mut state = State::default();
    let vp_a = D3D12_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: 2560.0,
        Height: 1440.0,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    };
    let vp_b = D3D12_VIEWPORT {
        Width: 1280.0,
        Height: 720.0,
        ..vp_a
    };
    let rect_a = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    let rect_b = RECT {
        left: 0,
        top: 0,
        right: 1280,
        bottom: 720,
    };

    let t0 = Instant::now();
    let mut emitted = 0usize;
    for i in 0..CALLS {
        // ~22% unique changes (every ~9th call), ~78% duplicates matching observed frame traffic.
        let changed = i % 9 == 0;
        let vp = if changed && (i / 9) % 2 == 1 {
            vp_b
        } else {
            vp_a
        };
        let rect = if changed && (i / 9) % 2 == 1 {
            rect_b
        } else {
            rect_a
        };
        emitted +=
            usize::from(state.cache_topology(if changed && (i / 9) % 2 == 1 { 3 } else { 4 }));
        emitted += usize::from(state.cache_viewports(black_box(&[vp])));
        emitted += usize::from(state.cache_scissors(black_box(&[rect])));
        emitted += usize::from(state.cache_stencil_ref(if changed && (i / 9) % 2 == 1 {
            1
        } else {
            0
        }));
        emitted += usize::from(state.cache_depth_bounds(
            0.0,
            if changed && (i / 9) % 2 == 1 {
                0.5
            } else {
                1.0
            },
        ));
    }
    let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
    println!(
        "fixed_state_cache ({} setter checks across 5 states = {} total): {us:.1} us ({:.2} ns/check), emitted={emitted}",
        CALLS,
        CALLS * 5,
        (us * 1000.0) / (CALLS * 5) as f64
    );
}
