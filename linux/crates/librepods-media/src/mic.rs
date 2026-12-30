use librepods_core::protocol_types::MicrophoneFrame;
use log::{debug, error, info, warn};
use std::io::Write;
use std::os::raw::{c_int, c_uchar, c_uint};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;

/// AudioSpecificConfig for AirPods AAC-ELD microphone stream:
/// AOT=39 (ER AAC-ELD), sf_idx=3 (48,000 Hz), ch=1 (mono), frameLengthFlag=1 (480 samples / 10 ms).
const AAC_ELD_ASC: [u8; 4] = [0xF8, 0xE6, 0x30, 0x00];
const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u32 = 1;
const MAX_PCM_SAMPLES: usize = 2048;

const TT_MP4_RAW: c_int = 0;
const AAC_DEC_OK: c_int = 0;

const SINK_NAME: &str = "librepods_mic_sink";
const SOURCE_NAME: &str = "librepods_mic";

#[repr(C)]
struct AacDecoder {
    _private: [u8; 0],
}

#[repr(C)]
struct CStreamInfo {
    sample_rate: c_int,
    frame_size: c_int,
    num_channels: c_int,
}

unsafe extern "C" {
    fn aacDecoder_Open(transport_fmt: c_int, nr_of_layers: c_uint) -> *mut AacDecoder;
    fn aacDecoder_ConfigRaw(
        self_: *mut AacDecoder,
        conf: *mut *mut c_uchar,
        length: *const c_uint,
    ) -> c_int;
    fn aacDecoder_Fill(
        self_: *mut AacDecoder,
        p_buffer: *mut *mut c_uchar,
        buffer_size: *const c_uint,
        bytes_valid: *mut c_uint,
    ) -> c_int;
    fn aacDecoder_DecodeFrame(
        self_: *mut AacDecoder,
        p_time_data: *mut i16,
        time_data_size: c_int,
        flags: c_uint,
    ) -> c_int;
    fn aacDecoder_GetStreamInfo(self_: *mut AacDecoder) -> *mut CStreamInfo;
    fn aacDecoder_Close(self_: *mut AacDecoder);
}

/// Decodes raw AirPods AAC-ELD access units (48 kHz mono) into signed 16-bit PCM samples.
pub struct EldDecoder {
    handle: *mut AacDecoder,
    pcm_buf: Vec<i16>,
}

// `HANDLE_AACDECODER` is owned exclusively by `EldDecoder` and never aliased.
unsafe impl Send for EldDecoder {}

impl EldDecoder {
    pub fn new() -> Result<Self, String> {
        // SAFETY: Opening a raw single-layer AAC decoder via libfdk-aac.
        let handle = unsafe { aacDecoder_Open(TT_MP4_RAW, 1) };
        if handle.is_null() {
            return Err("Failed to open libfdk-aac decoder".to_string());
        }

        let mut asc = AAC_ELD_ASC;
        let mut conf_ptr: *mut c_uchar = asc.as_mut_ptr();
        let conf_len: c_uint = asc.len() as c_uint;
        // SAFETY: `handle` is non-null and `conf_ptr`/`conf_len` point to `asc` for this call.
        let err = unsafe { aacDecoder_ConfigRaw(handle, &mut conf_ptr, &conf_len) };
        if err != AAC_DEC_OK {
            // SAFETY: Cleaning up valid decoder handle on init failure.
            unsafe { aacDecoder_Close(handle) };
            return Err(format!("aacDecoder_ConfigRaw failed with code {err:#x}"));
        }

        Ok(Self {
            handle,
            pcm_buf: vec![0i16; MAX_PCM_SAMPLES],
        })
    }

    /// Decodes a single raw AAC-ELD access unit and appends `i16` PCM samples to `out`.
    pub fn decode(&mut self, access_unit: &[u8], out: &mut Vec<i16>) -> Result<(), c_int> {
        if access_unit.is_empty() {
            return Ok(());
        }
        let mut input = access_unit.to_vec();
        let mut buf_ptr: *mut c_uchar = input.as_mut_ptr();
        let buf_size: c_uint = input.len() as c_uint;
        let mut bytes_valid: c_uint = buf_size;

        // SAFETY: `self.handle` is valid and `buf_ptr` stays live for `aacDecoder_Fill`.
        let fill_err =
            unsafe { aacDecoder_Fill(self.handle, &mut buf_ptr, &buf_size, &mut bytes_valid) };
        if fill_err != AAC_DEC_OK {
            return Err(fill_err);
        }

        // SAFETY: `self.pcm_buf` has `MAX_PCM_SAMPLES` capacity.
        let dec_err = unsafe {
            aacDecoder_DecodeFrame(
                self.handle,
                self.pcm_buf.as_mut_ptr(),
                self.pcm_buf.len() as c_int,
                0,
            )
        };
        if dec_err != AAC_DEC_OK {
            return Err(dec_err);
        }

        // SAFETY: Returns pointer owned by `self.handle` valid until next call/close.
        let info = unsafe { aacDecoder_GetStreamInfo(self.handle) };
        if info.is_null() {
            return Ok(());
        }
        // SAFETY: `info` was checked for non-null above and stays valid until the next decoder call or close.
        let (frame_size, num_channels) = unsafe { ((*info).frame_size, (*info).num_channels) };
        let sample_count = (frame_size.max(0) as usize)
            .saturating_mul(num_channels.max(0) as usize)
            .min(self.pcm_buf.len());
        out.extend_from_slice(&self.pcm_buf[..sample_count]);
        Ok(())
    }
}

impl Drop for EldDecoder {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: Closing the handle exactly once on drop.
            unsafe { aacDecoder_Close(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

/// Manages a PulseAudio/PipeWire-Pulse virtual microphone source fed via `pacat`.
pub struct VirtualMic {
    sink_module_id: Option<String>,
    source_module_id: Option<String>,
    pacat: Option<Child>,
    stdin: Option<ChildStdin>,
    pcm_bytes: Vec<u8>,
}

impl VirtualMic {
    pub fn start() -> Result<Self, String> {
        let sink_out = Command::new("pactl")
            .args([
                "load-module",
                "module-null-sink",
                &format!("sink_name={SINK_NAME}"),
                "sink_properties=device.description=LibrePods_AirPods_Mic_Sink",
                &format!("rate={SAMPLE_RATE}"),
                &format!("channels={CHANNELS}"),
                "format=s16le",
            ])
            .output()
            .map_err(|e| format!("Failed to run pactl for null sink: {e}"))?;
        if !sink_out.status.success() {
            return Err(format!(
                "pactl module-null-sink failed: {}",
                String::from_utf8_lossy(&sink_out.stderr).trim()
            ));
        }
        let sink_module_id = String::from_utf8_lossy(&sink_out.stdout).trim().to_string();

        let source_out = Command::new("pactl")
            .args([
                "load-module",
                "module-remap-source",
                &format!("master={SINK_NAME}.monitor"),
                &format!("source_name={SOURCE_NAME}"),
                "source_properties=device.description=LibrePods_AirPods_Mic",
                &format!("rate={SAMPLE_RATE}"),
                &format!("channels={CHANNELS}"),
                "format=s16le",
            ])
            .output();
        let source_module_id = match source_out {
            Ok(out) if out.status.success() => {
                Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
            }
            Ok(out) => {
                unload_module(&sink_module_id);
                return Err(format!(
                    "pactl module-remap-source failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Err(e) => {
                unload_module(&sink_module_id);
                return Err(format!("Failed to run pactl for remap source: {e}"));
            }
        };

        let mut pacat = match Command::new("pacat")
            .args([
                "--playback",
                "--raw",
                &format!("--device={SINK_NAME}"),
                &format!("--rate={SAMPLE_RATE}"),
                &format!("--channels={CHANNELS}"),
                "--format=s16le",
                "--latency-msec=40",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                if let Some(ref id) = source_module_id {
                    unload_module(id);
                }
                unload_module(&sink_module_id);
                return Err(format!("Failed to spawn pacat: {e}"));
            }
        };
        let stdin = pacat.stdin.take();
        info!("Started virtual microphone '{SOURCE_NAME}' ({SAMPLE_RATE} Hz mono s16le)");

        Ok(Self {
            sink_module_id: Some(sink_module_id),
            source_module_id,
            pacat: Some(pacat),
            stdin,
            pcm_bytes: Vec::with_capacity(MAX_PCM_SAMPLES * 2),
        })
    }

    pub fn write_pcm(&mut self, samples: &[i16]) -> std::io::Result<()> {
        let Some(ref mut stdin) = self.stdin else {
            return Ok(());
        };
        self.pcm_bytes.clear();
        self.pcm_bytes.reserve(samples.len() * 2);
        for &s in samples {
            self.pcm_bytes.extend_from_slice(&s.to_le_bytes());
        }
        stdin.write_all(&self.pcm_bytes)
    }
}

impl Drop for VirtualMic {
    fn drop(&mut self) {
        self.stdin.take();
        if let Some(mut child) = self.pacat.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(id) = self.source_module_id.take() {
            unload_module(&id);
        }
        if let Some(id) = self.sink_module_id.take() {
            unload_module(&id);
        }
        info!("Stopped virtual microphone '{SOURCE_NAME}'");
    }
}

fn unload_module(id: &str) {
    let _ = Command::new("pactl").args(["unload-module", id]).output();
}

/// Runs AAC-ELD decoding and virtual microphone output on a dedicated OS thread.
pub struct MicStreamController {
    running: Arc<AtomicBool>,
    frame_tx: Option<mpsc::Sender<MicrophoneFrame>>,
}

impl MicStreamController {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            frame_tx: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn start(&mut self) -> Result<mpsc::Sender<MicrophoneFrame>, String> {
        if self.is_running()
            && let Some(ref tx) = self.frame_tx
        {
            return Ok(tx.clone());
        }

        let mut decoder = EldDecoder::new()?;
        let mut virtual_mic = VirtualMic::start()?;

        let (tx, mut rx) = mpsc::channel::<MicrophoneFrame>(64);
        let running = Arc::clone(&self.running);
        running.store(true, Ordering::Relaxed);

        std::thread::Builder::new()
            .name("librepods-mic".into())
            .spawn(move || {
                let mut pcm = Vec::with_capacity(MAX_PCM_SAMPLES);
                while let Some(frame) = rx.blocking_recv() {
                    if !running.load(Ordering::Relaxed) {
                        break;
                    }
                    pcm.clear();
                    match decoder.decode(&frame.access_unit, &mut pcm) {
                        Ok(()) => {
                            if !pcm.is_empty()
                                && let Err(e) = virtual_mic.write_pcm(&pcm)
                            {
                                error!("Failed to write decoded mic PCM: {e}");
                                break;
                            }
                        }
                        Err(code) => {
                            debug!("AAC-ELD decode error {code:#x} (ts={})", frame.timestamp);
                        }
                    }
                }
                running.store(false, Ordering::Relaxed);
                drop(virtual_mic);
                drop(decoder);
            })
            .map_err(|e| {
                self.running.store(false, Ordering::Relaxed);
                format!("Failed to spawn mic decoder thread: {e}")
            })?;

        self.frame_tx = Some(tx.clone());
        Ok(tx)
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.frame_tx.take();
        warn!("Stopped AirPods AAC-ELD mic stream controller");
    }
}

impl Default for MicStreamController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for MicStreamController {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.frame_tx.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eld_decoder_initializes_with_airpods_asc() {
        let decoder = EldDecoder::new();
        assert!(decoder.is_ok(), "EldDecoder failed: {:?}", decoder.err());
    }
}
