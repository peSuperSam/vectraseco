use super::super::State;
use super::super::roots::constant_span;

#[test]
fn root_changes_and_list_reset_invalidate_cached_words() {
    let mut state = State::default();
    let a = [1, 2, 3, 4];
    let b = [1, 9, 3, 4];
    // Stand in only for the D3D12 call. Use the real signature cache,
    // invalidation operations and range selection on both bind points.
    state.bind_root_if_changed(false, 1, || {});
    state.bind_root_if_changed(true, 1, || {});
    assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
    assert_eq!(state.sent.update_constants(false, 1, &a), 0..4);
    assert_eq!(state.sent.update_constants(true, 0, &a), 0..4);
    state.bind_root_if_changed(false, 1, || panic!("same signature rebound"));
    assert_eq!(state.sent.update_constants(false, 0, &b), 1..2);
    assert_eq!(state.sent.update_constants(false, 0, &b), 0..0);

    // An isolated word write invalidates just its parameter.
    state.sent.forget(false, 0);
    assert_eq!(state.sent.update_constants(false, 0, &b), 0..4);
    assert_eq!(state.sent.update_constants(false, 1, &a), 0..0);

    // A graphics signature change leaves the compute arguments intact.
    state.bind_root_if_changed(false, 2, || {});
    assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
    assert_eq!(state.sent.update_constants(false, 1, &a), 0..4);
    assert_eq!(state.sent.update_constants(true, 0, &b), 1..2);
    state.host_compute_lost();
    state.bind_root_if_changed(true, 1, || {});
    assert_eq!(state.sent.update_constants(true, 0, &b), 0..4);
    assert_eq!(state.sent.update_constants(false, 0, &a), 0..0);

    // Reset and reuse the same list, signatures and values.
    state.reset(std::ptr::null());
    state.bind_root_if_changed(false, 2, || {});
    state.bind_root_if_changed(true, 1, || {});
    assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
    assert_eq!(state.sent.update_constants(true, 0, &b), 0..4);
}

/// A new signature drops every parameter's argument, the first and the last
/// of the 64 a signature may have and one past them alike, and of its own bind
/// point alone; one it did not set again stays dropped under the next.
#[test]
fn a_new_signature_drops_every_parameter() {
    let mut state = State::default();
    let a = [1, 2];
    state.bind_root_if_changed(false, 1, || {});
    state.bind_root_if_changed(true, 1, || {});
    for param in [0, 1, 63, 64, 70] {
        for compute in [false, true] {
            assert_eq!(state.sent.update_constants(compute, param, &a), 0..2);
            assert_eq!(state.sent.update_constants(compute, param, &a), 0..0);
        }
    }
    state.bind_root_if_changed(false, 2, || {});
    assert_eq!(state.sent.update_constants(false, 63, &a), 0..2);
    state.bind_root_if_changed(false, 3, || {});
    for param in [0, 1, 63, 64, 70] {
        assert_eq!(state.sent.update_constants(false, param, &a), 0..2);
        assert_eq!(state.sent.update_constants(false, param, &a), 0..0);
        assert_eq!(state.sent.update_constants(true, param, &a), 0..0);
        state.sent.forget(false, param);
        assert_eq!(state.sent.update_constants(false, param, &a), 0..2);
    }
}

/// What dropping the arguments costs a new signature, and setting six.
#[test]
#[ignore = "a measurement"]
fn what_a_new_signature_costs() {
    const ROUNDS: u32 = 2_000_000;
    let mut state = State::default();
    for param in 0..24 {
        state.sent.update_constants(false, param, &[param; 4]);
    }
    // As it was before: every parameter's kind cleared.
    let mut had: Vec<(u8, u64, Vec<u32>)> = vec![(1, 0, vec![0; 4]); 24];
    let went = std::time::Instant::now();
    for _ in 0..ROUNDS {
        std::hint::black_box(&mut had)
            .iter_mut()
            .for_each(|h| h.0 = 0);
    }
    let ns = went.elapsed().as_nanos() as f64 / f64::from(ROUNDS);
    println!("each of 24 parameters cleared: {ns:.1} ns");
    for sets in [0u32, 6] {
        let went = std::time::Instant::now();
        for i in 0..ROUNDS {
            std::hint::black_box(&mut state).sent.begin(false);
            for param in 0..sets {
                std::hint::black_box(state.sent.update_constants(false, param, &[i; 4]));
            }
        }
        let ns = went.elapsed().as_nanos() as f64 / f64::from(ROUNDS);
        println!("a signature and {sets} parameters: {ns:.1} ns");
    }
}

#[test]
fn root_invalidation_and_constant_span() {
    let a = [1, 2, 3, 4, 5, 6];
    let b = [1, 7, 3, 8, 5, 6];
    assert_eq!(constant_span(None, &a), 0..6);
    assert_eq!(constant_span(Some(&a[..3]), &a), 0..6);
    assert_eq!(constant_span(Some(&a), &a), 0..0);
    assert_eq!(constant_span(Some(&a), &b), 1..4);
}
#[test]
fn changing_constants_reconstruct_every_word() {
    let mut seed = 23u64;
    for len in 1..=64 {
        let mut old = vec![0; len];
        for i in 0..500 {
            let mut new = old.clone();
            for _ in 0..i % 9 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                new[(seed >> 32) as usize % len] = seed as u32;
            }
            let r = constant_span((i % 13 != 0).then_some(old.as_slice()), &new);
            if i % 13 == 0 {
                assert_eq!(r, 0..len);
            }
            old[r.clone()].copy_from_slice(&new[r]);
            assert_eq!(old, new);
        }
    }
}
