//! Example momsory DSP plugin (core-WASM ABI v1, with parameters).
//!
//! The host provides no imports: no WASI, no filesystem, no network. The guest
//! only sees two f32 buffers in its own linear memory.
//!
//! Parameters (declared in plugin.json, pushed via `set_param`):
//! - 0: drive (0.25..4.0, default 1.8) — saturation drive
//! - 1: mix   (0.0..1.0,  default 1.0) — dry/wet blend
//! Effect: soft saturation (tanh), small-signal gain compensated to stay ~unity.

#![allow(static_mut_refs)]

/// Scratch arena for host-requested buffers (in/out interleaved stereo).
const SCRATCH_LEN: usize = 64 * 1024;
static mut SCRATCH: [u8; SCRATCH_LEN] = [0; SCRATCH_LEN];
static mut SCRATCH_POS: usize = 0;
static mut DRIVE: f32 = 1.8;
static mut MIX: f32 = 1.0;

#[no_mangle]
pub extern "C" fn plugin_abi_version() -> i32 {
    1
}

/// Bump allocator for host buffers. Returns 0 on failure. 16-byte aligned.
#[no_mangle]
pub extern "C" fn alloc(size: i32) -> i32 {
    if size <= 0 {
        return 0;
    }
    unsafe {
        let base = core::ptr::addr_of_mut!(SCRATCH) as *mut u8;
        let pos = (SCRATCH_POS + 15) & !15usize;
        let Some(end) = pos.checked_add(size as usize) else {
            return 0;
        };
        if end > SCRATCH_LEN {
            return 0;
        }
        SCRATCH_POS = end;
        base.add(pos) as usize as i32
    }
}

#[no_mangle]
pub extern "C" fn reset() {
    unsafe {
        SCRATCH_POS = 0;
    }
}

/// Sets a parameter value. 0 = ok, 1 = unknown index, 2 = invalid value.
#[no_mangle]
pub extern "C" fn set_param(index: i32, value: f32) -> i32 {
    if !value.is_finite() {
        return 2;
    }
    unsafe {
        match index {
            0 => {
                DRIVE = value.clamp(0.25, 4.0);
                0
            }
            1 => {
                MIX = value.clamp(0.0, 1.0);
                0
            }
            _ => 1,
        }
    }
}

/// Processes `frames` interleaved f32 frames (input at `in_ptr`, output at `out_ptr`).
/// Returns 0 on success; non-zero is an error code (host bypasses the plugin).
#[no_mangle]
pub extern "C" fn process(
    in_ptr: i32,
    out_ptr: i32,
    frames: i32,
    channels: i32,
    _sample_rate: f64,
) -> i32 {
    if frames < 0 || channels <= 0 || in_ptr <= 0 || out_ptr <= 0 {
        return 1;
    }
    let samples = (frames as usize).saturating_mul(channels as usize);
    if samples == 0 {
        return 0;
    }
    if samples > SCRATCH_LEN / 4 {
        return 2;
    }
    unsafe {
        let input = core::slice::from_raw_parts(in_ptr as usize as *const f32, samples);
        let output = core::slice::from_raw_parts_mut(out_ptr as usize as *mut f32, samples);
        let drive = DRIVE;
        let mix = MIX;
        // Keep small-signal gain at the original 1.8-drive calibration so that
        // raising `drive` adds saturation without changing level.
        let scale = 0.62 * 1.8 / drive.max(0.01);
        let dry_gain = 1.0 - mix;
        for i in 0..samples {
            let dry = input[i];
            let wet = (dry * drive).tanh() * scale;
            output[i] = dry * dry_gain + wet * mix;
        }
    }
    0
}
