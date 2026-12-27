use super::super::*;

#[cfg(test)]
mod alt_enter_tests {
    use std::sync::atomic::{AtomicU8, Ordering};

    use super::{WINDOWED, WINDOWPLACEMENT, Windowed, report_key_switch};

    /// What the callback was last given: 0 nothing, 1 windowed, 2 borderless.
    static GIVEN: AtomicU8 = AtomicU8::new(0);

    fn record(borderless: bool) {
        GIVEN.store(if borderless { 2 } else { 1 }, Ordering::SeqCst);
    }

    fn set_windowed(was: Option<Windowed>) {
        *WINDOWED.lock().unwrap_or_else(|e| e.into_inner()) = was;
    }

    fn a_window_before() -> Windowed {
        Windowed {
            hwnd: 1,
            style: 0,
            ex_style: 0,
            placement: WINDOWPLACEMENT::default(),
            topmost: false,
        }
    }

    /// The callback gets the mode the window ended in: borderless after a
    /// switch to it, windowed after the way back, the unchanged mode after a
    /// switch that could not be made, and nothing is called without one.
    #[test]
    fn the_key_switch_reports_the_resulting_mode() {
        let switched: fn(bool) = record;
        // Windowed -> borderless succeeded: `WINDOWED` keeps how it was.
        set_windowed(Some(a_window_before()));
        report_key_switch(Some(&switched));
        let to_borderless = GIVEN.load(Ordering::SeqCst);
        // Borderless -> windowed succeeded: `WINDOWED` is empty again.
        set_windowed(None);
        report_key_switch(Some(&switched));
        let to_windowed = GIVEN.load(Ordering::SeqCst);
        // Windowed -> borderless failed (place or monitor unknown): still empty.
        GIVEN.store(0, Ordering::SeqCst);
        report_key_switch(Some(&switched));
        let after_failure = GIVEN.load(Ordering::SeqCst);
        // No callback registered: nothing to call.
        GIVEN.store(0, Ordering::SeqCst);
        report_key_switch(None);
        let unregistered = GIVEN.load(Ordering::SeqCst);
        set_windowed(None);
        assert_eq!(to_borderless, 2);
        assert_eq!(to_windowed, 1);
        assert_eq!(
            after_failure, 1,
            "a failed switch reports the unchanged (windowed) mode"
        );
        assert_eq!(unregistered, 0);
    }
}

#[cfg(test)]
mod presenter_window_proc_tests {
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    use super::{
        HWND, LPARAM, LRESULT, SC_KEYMENU, SC_RESTORE, SHOWN_IN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
        WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN, WPARAM, WindowMessageHandler,
        dispatch_presenter_message, handle_presenter_window_proc, on_presenter_message,
        window_proc,
    };

    static PRESENTER_TEST_LOCK: Mutex<()> = Mutex::new(());
    static RECORDED: Mutex<Vec<(usize, u32, usize, isize)>> = Mutex::new(Vec::new());

    fn test_handler(hwnd: *mut c_void, message: u32, wparam: usize, lparam: isize) -> bool {
        RECORDED.lock().unwrap_or_else(|e| e.into_inner()).push((
            hwnd as usize,
            message,
            wparam,
            lparam,
        ));
        message == WM_LBUTTONDOWN
    }

    struct RestoreGuard {
        prev_handler: Option<WindowMessageHandler>,
        prev_shown_in: usize,
    }

    impl Drop for RestoreGuard {
        fn drop(&mut self) {
            let _ = on_presenter_message(self.prev_handler);
            SHOWN_IN.store(self.prev_shown_in, Ordering::Release);
            RECORDED.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
    }

    #[test]
    fn presenter_window_proc_routes_messages_to_registered_handler() {
        let _lock = PRESENTER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev_shown_in = SHOWN_IN.load(Ordering::Acquire);
        let prev_handler = on_presenter_message(None);
        let _restore = RestoreGuard {
            prev_handler,
            prev_shown_in,
        };
        RECORDED.lock().unwrap_or_else(|e| e.into_inner()).clear();

        let fake_hwnd = 0x5050usize as *mut c_void;

        // With no handler installed, messages pass through unconsumed.
        assert!(!dispatch_presenter_message(fake_hwnd, WM_LBUTTONDOWN, 1, 2));
        assert!(!handle_presenter_window_proc(
            fake_hwnd,
            WM_LBUTTONDOWN,
            1,
            2
        ));

        // Install handler and verify previous was None.
        assert!(on_presenter_message(Some(test_handler)).is_none());

        // Consumed message returns true / LRESULT(0) without touching DefWindowProcW.
        assert!(dispatch_presenter_message(
            fake_hwnd,
            WM_LBUTTONDOWN,
            0x11,
            0x22
        ));
        assert_eq!(
            window_proc(HWND(fake_hwnd), WM_LBUTTONDOWN, WPARAM(0x33), LPARAM(0x44)),
            LRESULT(0)
        );

        // Unconsumed message passes through (returns false).
        assert!(!handle_presenter_window_proc(
            fake_hwnd,
            WM_MOUSEMOVE,
            0x55,
            0x66
        ));

        assert_eq!(
            *RECORDED.lock().unwrap_or_else(|e| e.into_inner()),
            vec![
                (0x5050, WM_LBUTTONDOWN, 0x11, 0x22),
                (0x5050, WM_LBUTTONDOWN, 0x33, 0x44),
                (0x5050, WM_MOUSEMOVE, 0x55, 0x66),
            ]
        );
        RECORDED.lock().unwrap_or_else(|e| e.into_inner()).clear();

        // SC_KEYMENU (including low-nibble modifiers) is suppressed before reaching the handler,
        // while other WM_SYSCOMMAND codes still reach the handler.
        assert_eq!(
            window_proc(
                HWND(fake_hwnd),
                WM_SYSCOMMAND,
                WPARAM(SC_KEYMENU as usize | 0x0003),
                LPARAM(0),
            ),
            LRESULT(0)
        );
        assert!(
            RECORDED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        );
        assert!(!handle_presenter_window_proc(
            fake_hwnd,
            WM_SYSCOMMAND,
            SC_RESTORE as usize,
            0,
        ));
        assert_eq!(
            *RECORDED.lock().unwrap_or_else(|e| e.into_inner()),
            vec![(0x5050, WM_SYSCOMMAND, SC_RESTORE as usize, 0)]
        );
        RECORDED.lock().unwrap_or_else(|e| e.into_inner()).clear();

        // Alt+Enter on SHOWN_IN takes precedence over the presenter handler,
        // while F10 (WM_SYSKEYDOWN VK_F10) falls through to the presenter handler.
        SHOWN_IN.store(fake_hwnd as usize, Ordering::Release);
        assert_eq!(
            window_proc(
                HWND(fake_hwnd),
                WM_SYSCHAR,
                WPARAM(usize::from(b'\r')),
                LPARAM(1 << 29),
            ),
            LRESULT(0)
        );
        assert!(
            RECORDED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        );

        assert!(!handle_presenter_window_proc(
            fake_hwnd,
            WM_SYSKEYDOWN,
            0x79,
            1 << 29,
        ));
        assert_eq!(
            *RECORDED.lock().unwrap_or_else(|e| e.into_inner()),
            vec![(0x5050, WM_SYSKEYDOWN, 0x79, 1 << 29)]
        );

        // Swapping back to None returns the installed handler and stops dispatch.
        let removed = on_presenter_message(None);
        assert!(
            removed.is_some_and(|f| std::ptr::fn_addr_eq(f, test_handler as WindowMessageHandler))
        );
        RECORDED.lock().unwrap_or_else(|e| e.into_inner()).clear();
        assert!(!dispatch_presenter_message(fake_hwnd, WM_LBUTTONDOWN, 1, 2));
        assert!(
            RECORDED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        );
    }
}

#[cfg(test)]
mod borderless_tests {
    use super::Borderless;

    fn short(exact: bool, composed: bool, wine: bool) -> bool {
        Borderless {
            exact,
            composed,
            wine,
        }
        .stays_short()
    }

    #[test]
    fn windows_keeps_a_pixel_off_only_for_composed_flip() {
        assert!(short(false, true, false));
        assert!(!short(false, false, false));
        assert!(!short(true, true, false));
    }

    #[test]
    fn wine_covers_its_monitor_exactly() {
        // winex11 sets _NET_WM_STATE_FULLSCREEN only for a window that
        // covers its whole monitor.
        assert!(!short(false, true, true));
        assert!(!short(false, false, true));
        assert!(!short(true, true, true));
    }
}

#[cfg(test)]
mod lazy_touch_and_submit_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn sparse_tile_mappings_wait_only_before_unmaps() {
        let operations = |unmaps| {
            let calls = std::cell::RefCell::new(Vec::new());
            let record = |name| calls.borrow_mut().push(name);
            Host::send_tile_mappings(
                unmaps,
                || record("wait for copies"),
                || record("order graphics after compute"),
                || record("mark graphics send"),
                || record("update tile mappings"),
            );
            calls.into_inner()
        };
        assert_eq!(
            operations(true),
            [
                "wait for copies",
                "order graphics after compute",
                "update tile mappings"
            ]
        );
        assert_eq!(
            operations(false),
            ["mark graphics send", "update tile mappings"]
        );
    }

    #[test]
    fn meet_orders_cross_queue_rt_writes_without_serializing_non_rt_work() {
        let none = Touch::default();
        let read = Touch {
            rt_read: true,
            ..Touch::default()
        };
        let write = Touch {
            rt_write: true,
            ..Touch::default()
        };
        let both = Touch {
            rt_read: true,
            rt_write: true,
            ..Touch::default()
        };

        // RT write meets RT read or RT write in either direction.
        assert!(meet(&write, &read).order);
        assert!(meet(&read, &write).order);
        assert!(meet(&write, &write).order);
        assert!(meet(&both, &read).order);
        assert!(meet(&read, &both).order);

        // Concurrent RT reads and non-RT compute still overlap freely.
        assert!(!meet(&read, &read).order);
        assert!(!meet(&write, &none).order);
        assert!(!meet(&none, &write).order);
        assert!(!meet(&read, &none).order);
        assert!(!meet(&none, &none).order);
    }

    fn linear_push_declared(
        out: &mut Vec<(usize, Vec<(usize, usize)>)>,
        key: usize,
        range: (usize, usize),
    ) {
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some((_, ranges)) => {
                if !ranges.contains(&range) {
                    ranges.push(range);
                }
            }
            None => out.push((key, vec![range])),
        }
    }

    #[test]
    fn declared_writes_dedup_matches_linear_reference() {
        let fixed = [
            (0x100usize, (0usize, 64usize)),
            (0x200, (128, 256)),
            (0x100, (0, 64)),
            (0x100, (0, 128)),
            (0x300, (64, 96)),
            (0x200, (128, 256)),
            (0x200, (512, 640)),
            (0x100, (256, 512)),
        ];
        let mut fast: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
        let mut by_key: FastMap<usize, usize> = FastMap::default();
        let mut linear: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
        for &(key, range) in &fixed {
            push_declared_range(&mut fast, &mut by_key, key, || key, range);
            linear_push_declared(&mut linear, key, range);
        }
        assert_eq!(fast, linear);

        // Deterministic fuzz over interleaved keys and partially repeated ranges.
        let mut seed: u64 = 0x5EED_CAFE_BABE_1234;
        let mut next = || -> usize {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        let mut fast_fuzz: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
        let mut by_key_fuzz: FastMap<usize, usize> = FastMap::default();
        let mut linear_fuzz: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
        for _ in 0..300 {
            let key = 0x1000 + (next() % 17) * 8;
            let addr = (next() % 12) * 64;
            let len = ((next() % 4) + 1) * 64;
            let range = (addr, addr + len);
            push_declared_range(&mut fast_fuzz, &mut by_key_fuzz, key, || key, range);
            linear_push_declared(&mut linear_fuzz, key, range);
        }
        assert_eq!(fast_fuzz, linear_fuzz);
    }

    #[test]
    fn flight_touch_pending_materializes_lazily_and_caches() {
        let touch = FlightTouch::Pending {
            noted: PreludeNotes {
                moves: vec![11, 22],
                read: vec![33, 44],
            },
            from: 42,
            built: std::sync::OnceLock::new(),
        };
        match &touch {
            FlightTouch::Pending { built, .. } => assert!(built.get().is_none()),
            FlightTouch::Ready(_) => panic!("expected Pending"),
        }
        let calls = AtomicUsize::new(0);
        let first = touch.get_or_build(|noted, from| {
            calls.fetch_add(1, Ordering::Relaxed);
            Touch::of(&[], None, noted, from)
        });
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(first.from, 42);
        assert!(
            first
                .textures
                .get(&11)
                .is_some_and(|u| u.bracket && !u.write)
        );
        assert!(
            first
                .textures
                .get(&22)
                .is_some_and(|u| u.bracket && !u.write)
        );
        assert!(first.fills.contains(&33));
        assert!(first.fills.contains(&44));

        let second = touch.get_or_build(|_, _| panic!("builder must not run twice"));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(std::ptr::eq(first, second));
    }

    #[test]
    fn flight_touch_ready_returns_without_invoking_builder() {
        let touch = FlightTouch::Ready(Box::new(Touch {
            from: 99,
            ..Touch::default()
        }));
        let got = touch.get_or_build(|_, _| panic!("Ready touch must not invoke builder"));
        assert_eq!(got.from, 99);
    }

    #[test]
    fn clone_step_shadow_returns_none_for_out_of_bounds() {
        assert!(clone_step_shadow(&[], 0, 0).is_none());
    }
}

#[cfg(test)]
mod switch_tests {
    /// Set in the process [`child`] starts, to what that process expects
    /// the switches to read as: `on` or `off`.
    const EXPECT: &str = "VSECO_SWITCH_TEST_EXPECT";

    /// The switches under test: read once per process, so each value is
    /// tried in a process of its own.
    const SWITCHES: [&str; 2] = ["VSECO_D3D12_DRED", "VSECO_NAME_OBJECTS"];

    /// Starts this test binary again for this test, with every switch set to
    /// `value`, and returns what it printed if it passed.
    fn child(value: &str, expect: &str) -> Result<(), String> {
        let mut command =
            std::process::Command::new(std::env::current_exe().expect("this test binary"));
        command
            .args([
                "--exact",
                "host::tests::tail::switch_tests::set_switches_read_by_their_words",
                "--test-threads=1",
            ])
            .env(EXPECT, expect);
        for name in SWITCHES {
            command.env(name, value);
        }
        let out = command.output().expect("the test binary started again");
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        // One test run: a name that matches none passes with 0.
        if out.status.success() && said.contains("1 passed;") {
            Ok(())
        } else {
            Err(said)
        }
    }

    /// `=0`, `off`, `false`, `no` and an empty value leave the switches
    /// off, as unset does, where they once turned them on for any value;
    /// `=1` and `on` turn them on.
    #[test]
    fn set_switches_read_by_their_words() {
        match std::env::var(EXPECT).as_deref() {
            Ok("on") => {
                assert!(super::dred_on(), "VSECO_D3D12_DRED");
                assert!(super::names_on(), "VSECO_NAME_OBJECTS");
            }
            Ok("off") => {
                assert!(!super::dred_on(), "VSECO_D3D12_DRED");
                assert!(!super::names_on(), "VSECO_NAME_OBJECTS");
            }
            Ok(other) => panic!("{EXPECT} is {other:?}"),
            Err(_) => {
                for value in ["0", "off", "false", "no", ""] {
                    child(value, "off")
                        .unwrap_or_else(|said| panic!("{value:?} did not read as off:\n{said}"));
                }
                for value in ["1", "on"] {
                    child(value, "on")
                        .unwrap_or_else(|said| panic!("{value:?} did not read as on:\n{said}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod timing_switch_tests {
    /// Set in the process [`child`] starts, to what that process expects
    /// `VSECO_GPU_TIMING` to read as: `on` or `off`.
    const EXPECT: &str = "VSECO_SWITCH_TEST_EXPECT";

    /// Starts this test binary again for this test, with `VSECO_GPU_TIMING`
    /// set to `value` (the switch is read once per process, so each value is
    /// tried in a process of its own), and returns what it printed if it
    /// did not pass.
    fn child(value: &str, expect: &str) -> Result<(), String> {
        let out = std::process::Command::new(std::env::current_exe().expect("this test binary"))
            .args([
                "--exact",
                "host::tests::tail::timing_switch_tests::timing_reads_its_words",
                "--test-threads=1",
            ])
            .env(EXPECT, expect)
            .env("VSECO_GPU_TIMING", value)
            .output()
            .expect("the test binary started again");
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        // One test run: a name that matches none passes with 0.
        if out.status.success() && said.contains("1 passed;") {
            Ok(())
        } else {
            Err(said)
        }
    }

    /// `VSECO_GPU_TIMING=0`, `off`, `false`, `no` and an empty value leave
    /// late submission on, as unset does, where they once turned it off in
    /// every build; `1` and `on` turn it off.
    #[test]
    fn timing_reads_its_words() {
        match std::env::var(EXPECT).as_deref() {
            Ok("on") => {
                assert!(super::timing_on(), "timing_on");
                assert!(!super::late(), "late");
            }
            Ok("off") => {
                assert!(!super::timing_on(), "timing_on");
                assert!(super::late(), "late");
            }
            Ok(other) => panic!("{EXPECT} is {other:?}"),
            Err(_) => {
                for value in ["0", "off", "false", "no", ""] {
                    child(value, "off")
                        .unwrap_or_else(|said| panic!("{value:?} did not read as off:\n{said}"));
                }
                for value in ["1", "on"] {
                    child(value, "on")
                        .unwrap_or_else(|said| panic!("{value:?} did not read as on:\n{said}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod initialized_host_tests {
    use super::initialized;
    use std::sync::OnceLock;

    #[test]
    fn optional_lookup_does_not_initialize_the_cell() {
        let cell = OnceLock::<Option<u8>>::new();
        assert_eq!(initialized(&cell), None);
        assert!(cell.get().is_none());
        cell.set(Some(7)).expect("set test host");
        assert_eq!(initialized(&cell), Some(&7));
    }
}

#[cfg(test)]
mod amd_adapter_tests {
    use super::amd_adapter;

    #[test]
    fn an_amd_card_is_amd() {
        assert!(amd_adapter(0x1002, "AMD Radeon RX 5700 XT"));
    }

    #[test]
    fn an_nvidia_card_dxvk_reports_with_amds_vendor_id_is_not_amd() {
        assert!(!amd_adapter(0x1002, "NVIDIA GeForce GTX 1080 Ti"));
        assert!(!amd_adapter(0x1002, "NVIDIA GeForce RTX 4070"));
    }

    #[test]
    fn other_vendors_are_not_amd() {
        assert!(!amd_adapter(0x10de, "NVIDIA GeForce RTX 4070"));
        assert!(!amd_adapter(0x8086, "Intel(R) Arc(TM) A770 Graphics"));
    }
}

#[cfg(test)]
mod nvidia_driver_version_tests {
    use super::Host;

    #[test]
    fn decodes_the_public_version_from_the_umd_build_components() {
        // UMD 32.0.15.7628 is NVIDIA public driver version 576.28.
        assert_eq!(
            Host::nvidia_driver_version_from_umd(0x0020_0000_000f_1dcc),
            57_628
        );
        // UMD 31.0.15.4617 is NVIDIA public driver version 546.17.
        assert_eq!(
            Host::nvidia_driver_version_from_umd(0x001f_0000_000f_1209),
            54_617
        );
        // UMD 32.0.16.1664 is NVIDIA public driver version 616.64 (pins the build digit).
        assert_eq!(
            Host::nvidia_driver_version_from_umd(0x0020_0000_0010_0680),
            61_664
        );
    }
}

#[cfg(test)]
mod fault_address_tests {
    use super::*;

    #[test]
    fn a_fault_cut_to_48_bits_reads_as_the_sign_extended_address() {
        // The B580 report in #2246: DRED lists the allocation at the full
        // address and gives the fault without its top 16 bits.
        assert_eq!(
            sign_extended_fault(0xb802_1004_0000),
            Some(0xffff_b802_1004_0000)
        );
        assert_eq!(
            sign_extended_fault(0x8000_0000_0000),
            Some(0xffff_8000_0000_0000)
        );
        assert_eq!(sign_extended_fault(0xffff_ffff_ffff), Some(u64::MAX));
    }

    #[test]
    fn other_faults_are_taken_as_they_are() {
        // Below bit 47 (NVIDIA, AMD), already sign-extended, or past
        // 48 bits without the extension: nothing to undo.
        for va in [
            0x1_2345_6000,
            0x7fff_ffff_ffff,
            0xffff_b802_1004_0000,
            0x1_8000_0000_0000,
        ] {
            assert_eq!(sign_extended_fault(va), None, "{va:#x}");
        }
    }

    #[test]
    fn the_extended_fault_lands_inside_the_source_it_was_cut_from() {
        let source = (0xffff_b802_1000_0000, 0x10_0000);
        let raw = 0xb802_1004_0000;
        assert!(fault_in(raw, source).ends_with("below its source)"));
        let va = sign_extended_fault(raw).unwrap_or(raw);
        assert_eq!(fault_in(va, source), " (fault at source +0x40000)");
    }
}

#[cfg(test)]
mod mips_retire_batch_tests {
    use super::dedup_buffers_by_key;

    #[test]
    fn deduplicates_upload_buffers_and_counts_unique_bytes_once() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct Buf {
            ptr: usize,
            bytes: usize,
        }

        let arena_a = Buf {
            ptr: 0x1000,
            bytes: 32 << 20,
        };
        let own_b = Buf {
            ptr: 0x2000,
            bytes: 12 << 20,
        };
        let arena_c = Buf {
            ptr: 0x3000,
            bytes: 32 << 20,
        };

        let input = [arena_a, arena_a, own_b, arena_a, arena_c, own_b];
        let (unique, total_bytes) = dedup_buffers_by_key(input, |b| b.ptr, |b| b.bytes);

        assert_eq!(unique, vec![arena_a, own_b, arena_c]);
        assert_eq!(total_bytes, (32 + 12 + 32) << 20);

        let (empty, empty_bytes) = dedup_buffers_by_key(Vec::<Buf>::new(), |b| b.ptr, |b| b.bytes);
        assert!(empty.is_empty());
        assert_eq!(empty_bytes, 0);
    }
}

#[cfg(test)]
mod layouts_for_read_copy_tests {
    use super::resolve_layouts_for_read_copy;
    use crate::barriers::{LAYOUT_COMMON, LAYOUT_COPY_SOURCE, LAYOUT_SHADER_RESOURCE, WHOLE};

    const LAYOUT_GENERIC_READ: u32 = 1;
    const LAYOUT_RENDER_TARGET: u32 = 2;
    const LAYOUT_DIRECT_GENERIC_READ: u32 = 19;

    #[test]
    fn empty_in_list_uses_submitted_only_when_all_layouts_are_read() {
        // Submitted read layouts are preserved verbatim (no unnecessary transitions).
        let submitted = vec![(WHOLE, LAYOUT_DIRECT_GENERIC_READ)];
        assert_eq!(
            resolve_layouts_for_read_copy([1, 1, 1], &submitted, &[], LAYOUT_SHADER_RESOURCE),
            vec![(WHOLE, LAYOUT_DIRECT_GENERIC_READ)],
        );

        let per_sub = vec![
            ([0, 0, 0, 0, 0, 0], LAYOUT_GENERIC_READ),
            ([1, 0, 0, 0, 0, 0], LAYOUT_SHADER_RESOURCE),
        ];
        assert_eq!(
            resolve_layouts_for_read_copy([2, 1, 1], &per_sub, &[], LAYOUT_COMMON),
            per_sub,
        );

        // Stale write layout in submitted (concurrent unsubmitted list transitioned to read)
        // falls back cleanly to fallback_layout instead of emitting a write-layout bracket.
        let stale_write = vec![(WHOLE, LAYOUT_RENDER_TARGET)];
        assert_eq!(
            resolve_layouts_for_read_copy([1, 1, 1], &stale_write, &[], LAYOUT_SHADER_RESOURCE),
            vec![(WHOLE, LAYOUT_SHADER_RESOURCE)],
        );
        let mixed_write = vec![
            ([0, 0, 0, 0, 0, 0], LAYOUT_RENDER_TARGET),
            ([1, 0, 0, 0, 0, 0], LAYOUT_GENERIC_READ),
        ];
        assert_eq!(
            resolve_layouts_for_read_copy([2, 1, 1], &mixed_write, &[], LAYOUT_SHADER_RESOURCE),
            vec![(WHOLE, LAYOUT_SHADER_RESOURCE)],
        );
    }

    #[test]
    fn in_list_replay_guards_stale_writes_and_tracks_subresource_ranges() {
        // WHOLE in-list transition wins regardless of submitted write layout.
        assert_eq!(
            resolve_layouts_for_read_copy(
                [2, 1, 1],
                &[(WHOLE, LAYOUT_RENDER_TARGET)],
                &[(WHOLE, LAYOUT_SHADER_RESOURCE)],
                LAYOUT_COMMON,
            ),
            vec![(WHOLE, LAYOUT_SHADER_RESOURCE)],
        );

        // Partial subresource in-list entry seeds non-read submitted subresources with
        // fallback_layout while preserving read submitted subresources.
        let submitted = vec![
            ([0, 0, 0, 0, 0, 0], LAYOUT_RENDER_TARGET),
            ([1, 0, 0, 0, 0, 0], LAYOUT_GENERIC_READ),
            ([2, 0, 0, 0, 0, 0], LAYOUT_RENDER_TARGET),
        ];
        let in_list = vec![([0, 0, 0, 0, 0, 0], LAYOUT_COPY_SOURCE)];
        assert_eq!(
            resolve_layouts_for_read_copy([3, 1, 1], &submitted, &in_list, LAYOUT_SHADER_RESOURCE),
            vec![
                ([0, 0, 0, 0, 0, 0], LAYOUT_COPY_SOURCE),
                ([1, 0, 0, 0, 0, 0], LAYOUT_GENERIC_READ),
                ([2, 0, 0, 0, 0, 0], LAYOUT_SHADER_RESOURCE),
            ],
        );

        // Range entry [mip=1, mips=1, slice=0, slices=2, plane=0, planes=1]
        // on a 2-mip x 2-slice texture updates subresources 1 and 3.
        let range = [1, 1, 0, 2, 0, 1];
        assert_eq!(
            resolve_layouts_for_read_copy(
                [2, 2, 1],
                &[(WHOLE, LAYOUT_RENDER_TARGET)],
                &[(range, LAYOUT_GENERIC_READ)],
                LAYOUT_SHADER_RESOURCE,
            ),
            vec![
                ([0, 0, 0, 0, 0, 0], LAYOUT_SHADER_RESOURCE),
                ([1, 0, 0, 0, 0, 0], LAYOUT_GENERIC_READ),
                ([2, 0, 0, 0, 0, 0], LAYOUT_SHADER_RESOURCE),
                ([3, 0, 0, 0, 0, 0], LAYOUT_GENERIC_READ),
            ],
        );
    }
}

#[cfg(test)]
mod layout_to_copy_from_tests {
    use super::resolve_layout_to_copy_from;
    use crate::barriers::{LAYOUT_SHADER_RESOURCE, WHOLE};

    const TARGET_STATE: u32 = 0x4;
    const LAYOUT_RENDER_TARGET: u32 = 2;
    const LAYOUT_GENERIC_READ: u32 = 1;

    fn of(
        shape: [u32; 3],
        subresource: u32,
        in_list: &[([u32; 6], u32)],
        last: u32,
        submitted: u32,
    ) -> Option<u32> {
        let submitted = [(WHOLE, submitted)];
        resolve_layout_to_copy_from(
            shape,
            subresource,
            in_list.iter().copied(),
            last,
            &submitted,
        )
    }

    #[test]
    fn a_target_drawn_in_the_list_is_in_the_targets_layout_with_no_entry_there() {
        // The phone's photo: its first use is stated in a list of its own.
        let made = LAYOUT_SHADER_RESOURCE;
        let found = of([1, 1, 1], 0, &[], TARGET_STATE, made);
        assert_eq!(found, Some(LAYOUT_RENDER_TARGET));
    }

    #[test]
    fn the_lists_last_entry_goes_before_its_last_write() {
        let entries = [
            (WHOLE, LAYOUT_RENDER_TARGET),
            (WHOLE, LAYOUT_SHADER_RESOURCE),
        ];
        let found = of([1, 1, 1], 0, &entries, TARGET_STATE, LAYOUT_RENDER_TARGET);
        assert_eq!(found, Some(LAYOUT_SHADER_RESOURCE));
    }

    #[test]
    fn only_an_entry_over_the_subresource_says_its_layout() {
        // Two levels, two slices: level 1 of both slices, then subresource 0.
        let entries = [
            ([1, 1, 0, 2, 0, 1], LAYOUT_GENERIC_READ),
            ([0, 0, 0, 0, 0, 0], LAYOUT_RENDER_TARGET),
        ];
        let at = |sub| of([2, 2, 1], sub, &entries, 0, LAYOUT_SHADER_RESOURCE);
        assert_eq!(at(0), Some(LAYOUT_RENDER_TARGET));
        assert_eq!(at(1), Some(LAYOUT_GENERIC_READ));
        assert_eq!(at(2), Some(LAYOUT_SHADER_RESOURCE));
        assert_eq!(at(3), Some(LAYOUT_GENERIC_READ));
    }

    #[test]
    fn a_submitted_write_layout_alone_says_nothing() {
        assert_eq!(of([1, 1, 1], 0, &[], 0, LAYOUT_RENDER_TARGET), None);
    }
}
