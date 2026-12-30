use librepods_core::protocol_types::MicrophoneFrame;
use log::{debug, error, info, warn};
use serde_json::Value;
use std::io::{Read, Write};
use std::os::raw::{c_int, c_uchar, c_uint};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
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
const CAPTURE_PROPS: &str = "{ node.name = \"librepods_mic_sink\" media.class = \"Audio/Sink\" node.description = \"LibrePods AirPods Mic Sink\" }";
const PLAYBACK_PROPS: &str = "{ node.name = \"librepods_mic\" media.class = \"Audio/Source\" node.description = \"LibrePods AirPods Mic\" }";
const SINK_READY_TIMEOUT: Duration = Duration::from_secs(2);
const SINK_POLL_INTERVAL: Duration = Duration::from_millis(25);
const STDERR_READ_LIMIT: u64 = 4096;

#[repr(C)]
struct AacDecoder {
    _private: [u8; 0],
}

/// Prefix-only projection of `libfdk-aac`'s `CStreamInfo` struct (first 3 `INT` fields at
/// offsets 0, 4, and 8). Never allocate, copy, or take the size of this type by value.
#[repr(C)]
struct CStreamInfo {
    _sample_rate: c_int,
    frame_size: c_int,
    num_channels: c_int,
}

unsafe extern "C" {
    unsafe fn aacDecoder_Open(transport_fmt: c_int, nr_of_layers: c_uint) -> *mut AacDecoder;
    unsafe fn aacDecoder_ConfigRaw(
        self_: *mut AacDecoder,
        conf: *mut *mut c_uchar,
        length: *const c_uint,
    ) -> c_int;
    unsafe fn aacDecoder_Fill(
        self_: *mut AacDecoder,
        p_buffer: *mut *mut c_uchar,
        buffer_size: *const c_uint,
        bytes_valid: *mut c_uint,
    ) -> c_int;
    unsafe fn aacDecoder_DecodeFrame(
        self_: *mut AacDecoder,
        p_time_data: *mut i16,
        time_data_size: c_int,
        flags: c_uint,
    ) -> c_int;
    unsafe fn aacDecoder_GetStreamInfo(self_: *mut AacDecoder) -> *const CStreamInfo;
    unsafe fn aacDecoder_Close(self_: *mut AacDecoder);
}

/// Decodes raw AirPods AAC-ELD access units (48 kHz mono) into signed 16-bit PCM samples.
pub struct EldDecoder {
    handle: *mut AacDecoder,
    input_buf: Vec<u8>,
    pcm_buf: Vec<i16>,
}

// SAFETY: `HANDLE_AACDECODER` is owned exclusively by `EldDecoder` and never aliased; `libfdk-aac`
// decoder instances hold per-handle state with no thread-local affinity, so moving ownership across
// threads is sound when only one thread calls into the handle at a time (`&mut self`).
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
        let conf_len = c_uint::try_from(asc.len())
            .map_err(|_| "ASC buffer length exceeds c_uint".to_string())?;
        // SAFETY: `handle` is non-null and `conf_ptr`/`conf_len` point to `asc` for this call.
        let err = unsafe { aacDecoder_ConfigRaw(handle, &mut conf_ptr, &conf_len) };
        if err != AAC_DEC_OK {
            // SAFETY: Cleaning up valid decoder handle on init failure.
            unsafe { aacDecoder_Close(handle) };
            return Err(format!("aacDecoder_ConfigRaw failed with code {err:#x}"));
        }

        Ok(Self {
            handle,
            input_buf: Vec::new(),
            pcm_buf: vec![0i16; MAX_PCM_SAMPLES],
        })
    }

    /// Decodes a single raw AAC-ELD access unit and appends `i16` PCM samples to `out`.
    pub fn decode(&mut self, access_unit: &[u8], out: &mut Vec<i16>) -> Result<(), c_int> {
        if access_unit.is_empty() {
            return Ok(());
        }
        let Ok(buf_size) = c_uint::try_from(access_unit.len()) else {
            return Err(-1);
        };
        let Ok(pcm_cap) = c_int::try_from(self.pcm_buf.len()) else {
            return Err(-1);
        };
        self.input_buf.clear();
        self.input_buf.extend_from_slice(access_unit);
        let mut buf_ptr: *mut c_uchar = self.input_buf.as_mut_ptr();
        let mut bytes_valid: c_uint = buf_size;

        // SAFETY: `self.handle` is valid and `buf_ptr` stays live for `aacDecoder_Fill`.
        let fill_err =
            unsafe { aacDecoder_Fill(self.handle, &mut buf_ptr, &buf_size, &mut bytes_valid) };
        if fill_err != AAC_DEC_OK {
            return Err(fill_err);
        }
        if bytes_valid > 0 {
            debug!("aacDecoder_Fill left {bytes_valid} bytes unconsumed");
        }

        // SAFETY: `self.pcm_buf` has `pcm_cap` capacity.
        let dec_err =
            unsafe { aacDecoder_DecodeFrame(self.handle, self.pcm_buf.as_mut_ptr(), pcm_cap, 0) };
        if dec_err != AAC_DEC_OK {
            return Err(dec_err);
        }

        // SAFETY: Returns pointer owned by `self.handle` valid until next call/close.
        let info = unsafe { aacDecoder_GetStreamInfo(self.handle) };
        if info.is_null() {
            return Ok(());
        }
        // SAFETY: `info` was checked for non-null above, reads only the first 3 `INT` fields
        // matching `libfdk-aac`'s `CStreamInfo` layout, and stays valid until the next decoder call.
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

/// Manages a native PipeWire virtual microphone source via `pw-loopback` and `pw-cat`.
pub struct VirtualMic {
    loopback: Option<Child>,
    pw_cat: Option<Child>,
    stdin: Option<ChildStdin>,
    pcm_bytes: Vec<u8>,
}

fn read_child_stderr(child: &mut Child) -> String {
    let Some(stderr) = child.stderr.take() else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = stderr.take(STDERR_READ_LIMIT).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).trim().to_string()
}

fn cleanup_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Drains a running child's stderr pipe in the background so it never blocks on a full 64 KB pipe.
fn drain_child_stderr(child: &mut Child, label: &'static str) {
    let Some(mut stderr) = child.stderr.take() else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name(format!("librepods-{label}-stderr"))
        .spawn(move || {
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        });
}

fn wait_for_sink_node(
    loopback: &mut Child,
    sink_name: &str,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        match loopback.try_wait() {
            Ok(Some(status)) => {
                let stderr = read_child_stderr(loopback);
                return Err(if stderr.is_empty() {
                    format!("pw-loopback exited early with status {status}")
                } else {
                    format!("pw-loopback exited early ({status}): {stderr}")
                });
            }
            Ok(None) => {}
            Err(e) => {
                cleanup_child(loopback);
                return Err(format!("Failed to poll pw-loopback status: {e}"));
            }
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            cleanup_child(loopback);
            let stderr = read_child_stderr(loopback);
            return Err(if stderr.is_empty() {
                format!("Timed out waiting for PipeWire sink '{sink_name}'")
            } else {
                format!("Timed out waiting for PipeWire sink '{sink_name}': {stderr}")
            });
        }

        if crate::controller::pw_dump_objects_with_timeout(remaining)
            .is_some_and(|objs| pw_dump_contains_node(&objs, sink_name))
        {
            return Ok(());
        }

        let sleep_dur = SINK_POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now()));
        if !sleep_dur.is_zero() {
            std::thread::sleep(sleep_dur);
        }
    }
}

fn pw_dump_contains_node(objects: &[Value], node_name: &str) -> bool {
    objects.iter().any(|obj| {
        obj.get("type").and_then(Value::as_str) == Some("PipeWire:Interface:Node")
            && obj
                .get("info")
                .and_then(|i| i.get("props"))
                .and_then(|p| p.get("node.name"))
                .and_then(Value::as_str)
                == Some(node_name)
    })
}

impl VirtualMic {
    pub fn start() -> Result<Self, String> {
        let mut loopback = Command::new("pw-loopback")
            .args([
                "-n",
                "librepods_mic_loopback",
                "-c",
                &CHANNELS.to_string(),
                "-m",
                "[ MONO ]",
                "-i",
                CAPTURE_PROPS,
                "-o",
                PLAYBACK_PROPS,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn pw-loopback: {e}"))?;

        wait_for_sink_node(&mut loopback, SINK_NAME, SINK_READY_TIMEOUT)?;

        let mut pw_cat = match Command::new("pw-cat")
            .args([
                "--playback",
                "--raw",
                "--target",
                SINK_NAME,
                "--rate",
                &SAMPLE_RATE.to_string(),
                "--channels",
                &CHANNELS.to_string(),
                "--format",
                "s16",
                "--latency",
                "40ms",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                cleanup_child(&mut loopback);
                return Err(format!("Failed to spawn pw-cat: {e}"));
            }
        };

        std::thread::sleep(Duration::from_millis(25));
        match pw_cat.try_wait() {
            Ok(Some(status)) => {
                let stderr = read_child_stderr(&mut pw_cat);
                cleanup_child(&mut loopback);
                return Err(if stderr.is_empty() {
                    format!("pw-cat exited immediately with status {status}")
                } else {
                    format!("pw-cat exited immediately ({status}): {stderr}")
                });
            }
            Ok(None) => {}
            Err(e) => {
                cleanup_child(&mut pw_cat);
                cleanup_child(&mut loopback);
                return Err(format!("Failed to poll pw-cat status: {e}"));
            }
        }

        let Some(stdin) = pw_cat.stdin.take() else {
            cleanup_child(&mut pw_cat);
            cleanup_child(&mut loopback);
            return Err("Failed to capture stdin for pw-cat".to_string());
        };
        drain_child_stderr(&mut loopback, "loopback");
        drain_child_stderr(&mut pw_cat, "pwcat");
        info!(
            "Started native PipeWire virtual microphone '{SOURCE_NAME}' ({SAMPLE_RATE} Hz mono s16)"
        );

        Ok(Self {
            loopback: Some(loopback),
            pw_cat: Some(pw_cat),
            stdin: Some(stdin),
            pcm_bytes: Vec::with_capacity(MAX_PCM_SAMPLES * 2),
        })
    }

    pub fn write_pcm(&mut self, samples: &[i16]) -> std::io::Result<()> {
        let Some(ref mut stdin) = self.stdin else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "pw-cat stdin is closed",
            ));
        };
        self.pcm_bytes.clear();
        self.pcm_bytes.reserve(samples.len().saturating_mul(2));
        for &s in samples {
            self.pcm_bytes.extend_from_slice(&s.to_le_bytes());
        }
        stdin.write_all(&self.pcm_bytes)
    }
}

impl Drop for VirtualMic {
    fn drop(&mut self) {
        self.stdin.take();
        if let Some(mut child) = self.pw_cat.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(mut child) = self.loopback.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        info!("Stopped PipeWire virtual microphone '{SOURCE_NAME}'");
    }
}

/// Runs AAC-ELD decoding and virtual microphone output on a dedicated OS thread.
pub struct MicStreamController {
    running: Arc<AtomicBool>,
    frame_tx: Option<mpsc::Sender<MicrophoneFrame>>,
    worker: Option<JoinHandle<()>>,
}

impl MicStreamController {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            frame_tx: None,
            worker: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn start(&mut self) -> Result<mpsc::Sender<MicrophoneFrame>, String> {
        if self.is_running()
            && let Some(ref tx) = self.frame_tx
            && !tx.is_closed()
        {
            return Ok(tx.clone());
        }

        // Ensure any previous worker has exited and released its PipeWire nodes before starting.
        self.join_worker();

        let mut decoder = EldDecoder::new()?;
        let mut virtual_mic = VirtualMic::start()?;

        let (tx, mut rx) = mpsc::channel::<MicrophoneFrame>(64);
        let running = Arc::clone(&self.running);
        running.store(true, Ordering::Relaxed);

        let handle = std::thread::Builder::new()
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

        self.worker = Some(handle);
        self.frame_tx = Some(tx.clone());
        Ok(tx)
    }

    fn join_worker(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.frame_tx.take();
        if let Some(handle) = self.worker.take()
            && let Err(e) = handle.join()
        {
            error!("Mic decoder thread panicked: {e:?}");
        }
    }

    pub fn stop(&mut self) {
        self.join_worker();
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
        self.join_worker();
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

    #[test]
    fn pw_dump_contains_node_matches_exact_name() {
        let sample: Value = serde_json::json!([
            {
                "id": 10,
                "type": "PipeWire:Interface:Node",
                "info": { "props": { "node.name": "librepods_mic_sink" } }
            }
        ]);
        let objects = sample.as_array().unwrap();
        assert!(pw_dump_contains_node(objects, SINK_NAME));
        assert!(!pw_dump_contains_node(objects, SOURCE_NAME));
    }
}
