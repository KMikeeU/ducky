//! End-to-end smoke test: load the compiled `Ducky.clap` exactly like a CLAP host would,
//! inspect the factory/descriptor/params, then run audio through the plugin and verify
//! that the ducking envelope is actually applied to the output.
//!
//! Requires a prior packaged release build: `cargo clap`, which produces
//! `target/release/Ducky.clap`.

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::{
    clap_event_header, clap_event_transport, CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_TRANSPORT,
    CLAP_TRANSPORT_HAS_BEATS_TIMELINE, CLAP_TRANSPORT_HAS_TEMPO, CLAP_TRANSPORT_IS_PLAYING,
};
use clap_sys::ext::params::{clap_param_info, clap_plugin_params, CLAP_EXT_PARAMS};
use clap_sys::factory::plugin_factory::{clap_plugin_factory, CLAP_PLUGIN_FACTORY_ID};
use clap_sys::host::clap_host;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::process::{clap_process, CLAP_PROCESS_CONTINUE_IF_NOT_QUIET};
use clap_sys::version::CLAP_VERSION;
use std::ffi::{c_void, CStr};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(lpFileName: *const u16) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const std::ffi::c_char) -> *mut c_void;
}

fn cstr_to_string(ptr: *const std::ffi::c_char) -> String {
    unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string()
}

// nih-plug calls `get_extension` unconditionally (and `request_restart` on some paths),
// so the host must provide these even if they do nothing.
unsafe extern "C" fn host_get_extension(
    _host: *const clap_host,
    _id: *const std::ffi::c_char,
) -> *const c_void {
    std::ptr::null()
}
unsafe extern "C" fn host_request_restart(_host: *const clap_host) {}
unsafe extern "C" fn host_request_process(_host: *const clap_host) {}
unsafe extern "C" fn host_request_callback(_host: *const clap_host) {}

#[test]
fn clap_host_smoke_test() {
    let dll = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("release")
        .join("Ducky.clap");
    assert!(
        dll.exists(),
        "Ducky.clap not found at {}. Run `cargo clap` first.",
        dll.display()
    );

    unsafe {
        // Load the library and resolve the CLAP entry point.
        let wide: Vec<u16> = dll.as_os_str().encode_wide().chain(Some(0)).collect();
        let hmod = LoadLibraryW(wide.as_ptr());
        assert!(!hmod.is_null(), "LoadLibraryW failed");
        let entry_ptr = GetProcAddress(hmod, c"clap_entry".as_ptr()) as *const clap_plugin_entry;
        assert!(!entry_ptr.is_null(), "clap_entry export not found");
        let entry = &*entry_ptr;
        assert_eq!(entry.clap_version.major, CLAP_VERSION.major);
        assert_eq!(entry.clap_version.minor, CLAP_VERSION.minor);

        let path_c = std::ffi::CString::new(dll.to_str().unwrap()).unwrap();
        assert!((entry.init.unwrap())(path_c.as_ptr()));

        // Factory and descriptor.
        let get_factory = entry.get_factory.unwrap();
        let factory_ptr =
            get_factory(CLAP_PLUGIN_FACTORY_ID.as_ptr()) as *const clap_plugin_factory;
        assert!(!factory_ptr.is_null(), "clap.plugin-factory not found");
        let factory = &*factory_ptr;
        assert_eq!((factory.get_plugin_count.unwrap())(factory_ptr), 1);

        let desc_ptr = (factory.get_plugin_descriptor.unwrap())(factory_ptr, 0);
        assert!(!desc_ptr.is_null());
        let desc: &clap_plugin_descriptor = &*desc_ptr;
        assert_eq!(cstr_to_string(desc.id), "com.ducky-audio.ducky");
        assert_eq!(cstr_to_string(desc.name), "Ducky");
        assert_eq!(cstr_to_string(desc.version), env!("CARGO_PKG_VERSION"));

        let mut features = Vec::new();
        let mut i = 0;
        loop {
            let f = *desc.features.add(i);
            if f.is_null() {
                break;
            }
            features.push(cstr_to_string(f));
            i += 1;
        }
        assert!(features.iter().any(|f| f == "audio-effect"), "{features:?}");
        assert!(features.iter().any(|f| f == "stereo"), "{features:?}");
        assert!(features.iter().any(|f| f == "compressor"), "{features:?}");

        // Minimal host.
        let host = clap_host {
            clap_version: CLAP_VERSION,
            host_data: std::ptr::null_mut(),
            name: c"DuckySmokeHost".as_ptr(),
            vendor: c"Ducky Tests".as_ptr(),
            url: c"".as_ptr(),
            version: c"0.1".as_ptr(),
            get_extension: Some(host_get_extension),
            request_restart: Some(host_request_restart),
            request_process: Some(host_request_process),
            request_callback: Some(host_request_callback),
        };

        // Create and init the plugin instance.
        let plugin_ptr = (factory.create_plugin.unwrap())(factory_ptr, &host, desc.id);
        assert!(!plugin_ptr.is_null(), "create_plugin failed");
        let plugin: &clap_plugin = &*plugin_ptr;
        assert!((plugin.init.unwrap())(plugin_ptr));

        // Params: Attack [0,1] def 0.65, Mix [0,1] def 1.0, Rate [-3,3] def 0, Recovery [0,1] def 1.0,
        // Delay [0,1] def 0.16.
        let params_ptr = (plugin.get_extension.unwrap())(plugin_ptr, CLAP_EXT_PARAMS.as_ptr())
            as *const clap_plugin_params;
        assert!(!params_ptr.is_null(), "clap.params extension not found");
        let params = &*params_ptr;
        assert_eq!((params.count.unwrap())(plugin_ptr), 5);
        let mut names = Vec::new();
        let mut ranges = Vec::new();
        let mut defaults = Vec::new();
        for idx in 0..5 {
            let mut info: clap_param_info = std::mem::zeroed();
            assert!((params.get_info.unwrap())(plugin_ptr, idx, &mut info));
            names.push(cstr_to_string(info.name.as_ptr()));
            let mut value = 0.0f64;
            assert!((params.get_value.unwrap())(plugin_ptr, info.id, &mut value));
            ranges.push((info.min_value, info.max_value));
            defaults.push(value);
        }
        assert_eq!(
            names.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            ["Attack", "Mix", "Rate", "Recovery", "Delay"]
        );
        assert_eq!(ranges[0], (0.0, 1.0));
        assert_eq!(ranges[1], (0.0, 1.0));
        // nih-plug exposes stepped (int) params normalized to [0, step_count] = [0, 7),
        // so Rate's plain range -3..=3 shows up as 0..6 with the default at 3.
        assert_eq!(ranges[2], (0.0, 6.0));
        assert_eq!(ranges[3], (0.0, 1.0));
        assert_eq!(ranges[4], (0.0, 1.0));
        assert!((defaults[0] - 0.65).abs() < 1e-6, "attack default = {}", defaults[0]);
        assert!((defaults[1] - 1.0).abs() < 1e-6, "mix default = {}", defaults[1]);
        assert!((defaults[2] - 3.0).abs() < 1e-6, "rate default = {}", defaults[2]);
        assert!((defaults[3] - 1.0).abs() < 1e-6, "recovery default = {}", defaults[3]);
        assert!((defaults[4] - 0.16).abs() < 1e-6, "delay default = {}", defaults[4]);

        // Activate at 44.1 kHz with a large enough max block to cover a whole beat.
        let sample_rate = 44_100.0f64;
        let bpm = 120.0f64;
        let frames_per_beat = (sample_rate * 60.0 / bpm) as usize; // 22050
        assert!((plugin.activate.unwrap())(plugin_ptr, sample_rate, 32, frames_per_beat as u32));
        assert!((plugin.start_processing.unwrap())(plugin_ptr));

        // Process one full beat of stereo audio, input = constant 1.0, starting at beat 0.
        let frames = frames_per_beat;
        let mut ch0 = vec![1.0f32; frames];
        let mut ch1 = vec![1.0f32; frames];
        let mut out0 = vec![0.0f32; frames];
        let mut out1 = vec![0.0f32; frames];
        let in_channels = [ch0.as_mut_ptr(), ch1.as_mut_ptr()];
        let out_channels = [out0.as_mut_ptr(), out1.as_mut_ptr()];
        let audio_in = clap_audio_buffer {
            data32: in_channels.as_ptr() as *mut *mut f32,
            data64: std::ptr::null_mut(),
            channel_count: 2,
            latency: 0,
            constant_mask: 0,
        };
        let mut audio_out = clap_audio_buffer {
            data32: out_channels.as_ptr() as *mut *mut f32,
            data64: std::ptr::null_mut(),
            channel_count: 2,
            latency: 0,
            constant_mask: 0,
        };
        let transport = clap_event_transport {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_transport>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: CLAP_EVENT_TRANSPORT,
                flags: 0,
            },
            flags: CLAP_TRANSPORT_IS_PLAYING
                | CLAP_TRANSPORT_HAS_TEMPO
                | CLAP_TRANSPORT_HAS_BEATS_TIMELINE,
            song_pos_beats: 0, // exactly on a beat: the duck is at its peak
            song_pos_seconds: 0,
            tempo: bpm,
            tempo_inc: 0.0,
            loop_start_beats: 0,
            loop_end_beats: 0,
            loop_start_seconds: 0,
            loop_end_seconds: 0,
            bar_start: 0,
            bar_number: 0,
            tsig_num: 4,
            tsig_denom: 4,
        };
        let process = clap_process {
            steady_time: 0,
            frames_count: frames as u32,
            transport: &transport,
            audio_inputs: &audio_in,
            audio_outputs: &mut audio_out,
            audio_inputs_count: 1,
            audio_outputs_count: 1,
            in_events: std::ptr::null(),
            out_events: std::ptr::null(),
        };
        // Process two full beats. The gain smoother (~2 ms one-pole) settles during the
        // first block, so the second block starts at the duck peak with no ramp.
        let mut first_block_last = 0.0f32;
        for block in 0..2 {
            let status = (plugin.process.unwrap())(plugin_ptr, &process);
            // nih-plug maps ProcessStatus::Normal to CLAP_PROCESS_CONTINUE_IF_NOT_QUIET.
            assert_eq!(status, CLAP_PROCESS_CONTINUE_IF_NOT_QUIET);
            if block == 0 {
                first_block_last = out0[frames - 1];
            }
        }

        // The duck peaks at -24 dB (gain ~0.0631) during the hold at the cycle start.
        // The ~2 ms gain smoother plus the point-sampled envelope mean the very first
        // sample still lags slightly, so check the block minimum instead.
        let expected_peak = 10f32.powf(-24.0 / 20.0);
        let peak0 = out0.iter().cloned().fold(f32::INFINITY, f32::min);
        let peak1 = out1.iter().cloned().fold(f32::INFINITY, f32::min);
        assert!(
            (peak0 - expected_peak).abs() < 3e-3,
            "min out0 = {peak0}, expected ~{expected_peak}"
        );
        assert!(
            (peak1 - expected_peak).abs() < 3e-3,
            "min out1 = {peak1}, expected ~{expected_peak}"
        );
        // With recovery at max the end-of-cycle ramp is instantaneous (span 0), so the
        // ~2 ms gain smoother needs a few ms into the second beat to settle at the duck
        // peak; check a sample well inside the hold instead of the very first one.
        assert!(out0[512] < 0.09, "out0[512] = {}", out0[512]);
        // No pop at the cycle boundary: the envelope is periodic, so the last sample of
        // the previous block matches the first sample of this one.
        assert!(
            (out0[0] - first_block_last).abs() < 0.01,
            "boundary jump: last = {first_block_last}, first = {}",
            out0[0]
        );
        // Both channels are ducked identically.
        assert!(out0.iter().zip(out1.iter()).all(|(a, b)| (a - b).abs() < 1e-6));
        // Never amplified.
        assert!(out0.iter().all(|&s| s <= 1.0 + 1e-6));
        // By the end of the beat the envelope has recovered towards unity gain.
        let max_gain = out0.iter().cloned().fold(0.0f32, f32::max);
        assert!(max_gain > 0.9, "max gain over one beat = {max_gain}");
        // The duck is audible: a good part of the beat sits well below unity.
        let ducked = out0.iter().filter(|&&s| s < 0.5).count();
        assert!(ducked > frames / 5, "ducked samples: {ducked}/{frames}");

        (plugin.stop_processing.unwrap())(plugin_ptr);
        (plugin.deactivate.unwrap())(plugin_ptr);
        (plugin.destroy.unwrap())(plugin_ptr);
        (entry.deinit.unwrap())();
    }
}
