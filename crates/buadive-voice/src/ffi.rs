use anyhow::{anyhow, Context, Result};
use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;

pub const TRANSCRIBE_OK: c_int = 0;
pub const TRANSCRIBE_BACKEND_AUTO: c_int = 0;
pub const TRANSCRIBE_BACKEND_CPU: c_int = 1;
pub const TRANSCRIBE_BACKEND_VULKAN: c_int = 3;

pub const TRANSCRIBE_ABI_MODEL_LOAD_PARAMS: c_int = 0;
pub const TRANSCRIBE_ABI_SESSION_PARAMS: c_int = 1;
pub const TRANSCRIBE_ABI_RUN_PARAMS: c_int = 2;
pub const TRANSCRIBE_ABI_STREAM_PARAMS: c_int = 3;
pub const TRANSCRIBE_ABI_STREAM_UPDATE: c_int = 9;
pub const TRANSCRIBE_ABI_STREAM_TEXT: c_int = 10;

pub const TRANSCRIBE_EXT_KIND_PARAKEET_STREAM: u32 = 1414744912;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TranscribeExt {
    pub size: u64,
    pub kind: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TranscribeParakeetStreamExt {
    pub ext: TranscribeExt,
    pub att_context_right: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TranscribeModelLoadParams {
    pub struct_size: u64,
    pub backend: c_int,
    pub device: *mut c_void,
    pub no_mmap: bool,
    pub metadata_only: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TranscribeSessionParams {
    pub struct_size: u64,
    pub n_threads: c_int,
    pub kv_type: c_int,
    pub n_ctx: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TranscribeRunParams {
    pub struct_size: u64,
    pub task: c_int,
    pub timestamps: c_int,
    pub pnc: c_int,
    pub itn: c_int,
    pub diarize: c_int,
    pub language: *const c_char,
    pub target_language: *const c_char,
    pub keep_special_tags: bool,
    pub family: *const TranscribeExt,
    pub spec_k_drafts: i32,
    pub vocabulary: *const *const c_char,
    pub n_vocabulary: i32,
    pub prompt: *const c_char,
    pub prefix: *const c_char,
    pub transcript_style: c_int,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TranscribeStreamParams {
    pub struct_size: u64,
    pub family: *const TranscribeExt,
    pub commit_policy: c_int,
    pub stable_prefix_agreement_n: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TranscribeStreamUpdate {
    pub struct_size: u64,
    pub result_changed: bool,
    pub is_final: bool,
    pub revision: i32,
    pub input_received_ms: i64,
    pub audio_committed_ms: i64,
    pub buffered_ms: i64,
    pub committed_changed: bool,
    pub tentative_changed: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TranscribeStreamText {
    pub struct_size: u64,
    pub full_text: *const c_char,
    pub full_text_bytes: u64,
    pub committed_text: *const c_char,
    pub committed_text_bytes: u64,
    pub tentative_text: *const c_char,
    pub tentative_text_bytes: u64,
    pub raw_tentative_start_bytes: u64,
}

type FnAbiStructSize = unsafe extern "C" fn(c_int) -> usize;
type FnInitBackends = unsafe extern "C" fn(*const c_char) -> c_int;
type FnVersion = unsafe extern "C" fn() -> *const c_char;
type FnStatusString = unsafe extern "C" fn(c_int) -> *const c_char;
type FnModelLoadParamsInit = unsafe extern "C" fn(*mut TranscribeModelLoadParams);
type FnSessionParamsInit = unsafe extern "C" fn(*mut TranscribeSessionParams);
type FnRunParamsInit = unsafe extern "C" fn(*mut TranscribeRunParams);
type FnStreamParamsInit = unsafe extern "C" fn(*mut TranscribeStreamParams);
type FnStreamUpdateInit = unsafe extern "C" fn(*mut TranscribeStreamUpdate);
type FnStreamTextInit = unsafe extern "C" fn(*mut TranscribeStreamText);
type FnParakeetExtInit = unsafe extern "C" fn(*mut TranscribeParakeetStreamExt);
type FnOpen = unsafe extern "C" fn(
    *const c_char,
    *const TranscribeModelLoadParams,
    *const TranscribeSessionParams,
    *mut *mut c_void,
) -> c_int;
type FnClose = unsafe extern "C" fn(*mut c_void);
type FnStreamBegin = unsafe extern "C" fn(
    *mut c_void,
    *const TranscribeRunParams,
    *const TranscribeStreamParams,
) -> c_int;
type FnStreamFeed = unsafe extern "C" fn(
    *mut c_void,
    *const f32,
    c_int,
    *mut TranscribeStreamUpdate,
) -> c_int;
type FnStreamFinalize =
    unsafe extern "C" fn(*mut c_void, *mut TranscribeStreamUpdate) -> c_int;
type FnStreamGetText =
    unsafe extern "C" fn(*mut c_void, *mut TranscribeStreamText) -> c_int;
type FnStreamReset = unsafe extern "C" fn(*mut c_void);

/// Safe Rust wrapper around Handy's native `transcribe.dll` for local streaming Nemotron 3.5 ASR.
pub struct TranscribeEngine {
    _lib: Library,
    session: *mut c_void,
    version: String,
    fn_status_string: FnStatusString,
    fn_run_params_init: FnRunParamsInit,
    fn_stream_params_init: FnStreamParamsInit,
    fn_stream_update_init: FnStreamUpdateInit,
    fn_stream_text_init: FnStreamTextInit,
    fn_parakeet_ext_init: FnParakeetExtInit,
    fn_close: FnClose,
    fn_stream_begin: FnStreamBegin,
    fn_stream_feed: FnStreamFeed,
    fn_stream_finalize: FnStreamFinalize,
    fn_stream_get_text: FnStreamGetText,
    fn_stream_reset: FnStreamReset,
    _lang_cstr: CString,
    stream_active: bool,
}

// TranscribeEngine owns its session pointer exclusively and is accessed from a single voice worker thread.
unsafe impl Send for TranscribeEngine {}

impl TranscribeEngine {
    pub fn load(dll_path: &Path, model_path: &Path, n_threads: i32, use_vulkan: bool) -> Result<Self> {
        if !dll_path.is_file() {
            return Err(anyhow!("transcribe.dll not found at {}", dll_path.display()));
        }
        if !model_path.is_file() {
            return Err(anyhow!("STT model not found at {}", model_path.display()));
        }

        // Ensure sibling DLLs (ggml.dll, ggml-cpu-*.dll, ggml-vulkan.dll) next to transcribe.dll resolve cleanly
        if let Some(dir) = dll_path.parent() {
            let current_path = std::env::var("PATH").unwrap_or_default();
            let dir_str = dir.to_string_lossy();
            if !current_path.contains(dir_str.as_ref()) {
                unsafe {
                    std::env::set_var("PATH", format!("{};{}", dir_str, current_path));
                }
            }
        }

        let lib = unsafe {
            Library::new(dll_path)
                .with_context(|| format!("failed to load {}", dll_path.display()))?
        };

        unsafe {
            let fn_abi_size: FnAbiStructSize = *lib.get(b"transcribe_abi_struct_size\0")?;
            verify_struct_size(fn_abi_size, "transcribe_model_load_params", TRANSCRIBE_ABI_MODEL_LOAD_PARAMS, std::mem::size_of::<TranscribeModelLoadParams>())?;
            verify_struct_size(fn_abi_size, "transcribe_session_params", TRANSCRIBE_ABI_SESSION_PARAMS, std::mem::size_of::<TranscribeSessionParams>())?;
            verify_struct_size(fn_abi_size, "transcribe_run_params", TRANSCRIBE_ABI_RUN_PARAMS, std::mem::size_of::<TranscribeRunParams>())?;
            verify_struct_size(fn_abi_size, "transcribe_stream_params", TRANSCRIBE_ABI_STREAM_PARAMS, std::mem::size_of::<TranscribeStreamParams>())?;
            verify_struct_size(fn_abi_size, "transcribe_stream_update", TRANSCRIBE_ABI_STREAM_UPDATE, std::mem::size_of::<TranscribeStreamUpdate>())?;
            verify_struct_size(fn_abi_size, "transcribe_stream_text", TRANSCRIBE_ABI_STREAM_TEXT, std::mem::size_of::<TranscribeStreamText>())?;

            let fn_init_backends: FnInitBackends = *lib.get(b"transcribe_init_backends\0")?;
            let fn_version: FnVersion = *lib.get(b"transcribe_version\0")?;
            let fn_status_string: FnStatusString = *lib.get(b"transcribe_status_string\0")?;
            let fn_load_init: FnModelLoadParamsInit = *lib.get(b"transcribe_model_load_params_init\0")?;
            let fn_sess_init: FnSessionParamsInit = *lib.get(b"transcribe_session_params_init\0")?;
            let fn_run_params_init: FnRunParamsInit = *lib.get(b"transcribe_run_params_init\0")?;
            let fn_stream_params_init: FnStreamParamsInit = *lib.get(b"transcribe_stream_params_init\0")?;
            let fn_stream_update_init: FnStreamUpdateInit = *lib.get(b"transcribe_stream_update_init\0")?;
            let fn_stream_text_init: FnStreamTextInit = *lib.get(b"transcribe_stream_text_init\0")?;
            let fn_parakeet_ext_init: FnParakeetExtInit = *lib.get(b"transcribe_parakeet_stream_ext_init\0")?;
            let fn_open: FnOpen = *lib.get(b"transcribe_open\0")?;
            let fn_close: FnClose = *lib.get(b"transcribe_close\0")?;
            let fn_stream_begin: FnStreamBegin = *lib.get(b"transcribe_stream_begin\0")?;
            let fn_stream_feed: FnStreamFeed = *lib.get(b"transcribe_stream_feed\0")?;
            let fn_stream_finalize: FnStreamFinalize = *lib.get(b"transcribe_stream_finalize\0")?;
            let fn_stream_get_text: FnStreamGetText = *lib.get(b"transcribe_stream_get_text\0")?;
            let fn_stream_reset: FnStreamReset = *lib.get(b"transcribe_stream_reset\0")?;

            let dir_c = dll_path
                .parent()
                .map(|p| CString::new(p.to_string_lossy().as_ref()).unwrap_or_default())
                .unwrap_or_default();
            let _ = fn_init_backends(dir_c.as_ptr());

            let ver_ptr = fn_version();
            let version = if ver_ptr.is_null() {
                "unknown".to_string()
            } else {
                CStr::from_ptr(ver_ptr).to_string_lossy().to_string()
            };

            let mut load_params = std::mem::zeroed::<TranscribeModelLoadParams>();
            fn_load_init(&mut load_params);
            load_params.backend = if use_vulkan {
                TRANSCRIBE_BACKEND_VULKAN
            } else {
                TRANSCRIBE_BACKEND_CPU
            };

            let mut sess_params = std::mem::zeroed::<TranscribeSessionParams>();
            fn_sess_init(&mut sess_params);
            sess_params.n_threads = n_threads.clamp(1, 16);

            let model_c = CString::new(model_path.to_string_lossy().as_ref())?;
            let mut session: *mut c_void = std::ptr::null_mut();
            let rc = fn_open(model_c.as_ptr(), &load_params, &sess_params, &mut session);
            if rc != TRANSCRIBE_OK || session.is_null() {
                let err = status_to_str(fn_status_string, rc);
                return Err(anyhow!(
                    "transcribe_open failed for {}: {} (code {})",
                    model_path.display(),
                    err,
                    rc
                ));
            }

            Ok(Self {
                _lib: lib,
                session,
                version,
                fn_status_string,
                fn_run_params_init,
                fn_stream_params_init,
                fn_stream_update_init,
                fn_stream_text_init,
                fn_parakeet_ext_init,
                fn_close,
                fn_stream_begin,
                fn_stream_feed,
                fn_stream_finalize,
                fn_stream_get_text,
                fn_stream_reset,
                _lang_cstr: CString::new("en-US").unwrap(),
                stream_active: false,
            })
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn begin_stream(&mut self) -> Result<()> {
        if self.stream_active {
            self.reset();
        }
        unsafe {
            let mut run_params = std::mem::zeroed::<TranscribeRunParams>();
            (self.fn_run_params_init)(&mut run_params);
            run_params.language = self._lang_cstr.as_ptr();

            let mut pk_ext = std::mem::zeroed::<TranscribeParakeetStreamExt>();
            (self.fn_parakeet_ext_init)(&mut pk_ext);
            // att_context_right = 6 (560ms lookahead): matches Handy's Q8_0 accuracy word-for-word
            // while streaming 2x faster than Handy's 1120ms preset (att=3 was only 320ms and dropped words!).
            pk_ext.att_context_right = 6;

            let mut stream_params = std::mem::zeroed::<TranscribeStreamParams>();
            (self.fn_stream_params_init)(&mut stream_params);
            stream_params.family = &pk_ext.ext as *const TranscribeExt;

            let rc = (self.fn_stream_begin)(self.session, &run_params, &stream_params);
            if rc != TRANSCRIBE_OK {
                // Retry without family extension for non-Parakeet/Nemotron models (e.g. Canary)
                stream_params.family = std::ptr::null();
                let rc2 = (self.fn_stream_begin)(self.session, &run_params, &stream_params);
                if rc2 != TRANSCRIBE_OK {
                    return Err(anyhow!(
                        "transcribe_stream_begin failed: {}",
                        status_to_str(self.fn_status_string, rc2)
                    ));
                }
            }
            self.stream_active = true;
            Ok(())
        }
    }

    pub fn feed(&mut self, samples_16k: &[f32]) -> Result<String> {
        if !self.stream_active {
            self.begin_stream()?;
        }
        unsafe {
            let mut update = std::mem::zeroed::<TranscribeStreamUpdate>();
            (self.fn_stream_update_init)(&mut update);
            let rc = (self.fn_stream_feed)(
                self.session,
                samples_16k.as_ptr(),
                samples_16k.len() as c_int,
                &mut update,
            );
            if rc != TRANSCRIBE_OK {
                return Err(anyhow!(
                    "transcribe_stream_feed failed: {}",
                    status_to_str(self.fn_status_string, rc)
                ));
            }
            self.current_text()
        }
    }

    pub fn finalize(&mut self) -> Result<String> {
        if !self.stream_active {
            return Ok(String::new());
        }
        unsafe {
            let mut update = std::mem::zeroed::<TranscribeStreamUpdate>();
            (self.fn_stream_update_init)(&mut update);
            let _ = (self.fn_stream_finalize)(self.session, &mut update);
            let text = self.current_text().unwrap_or_default();
            (self.fn_stream_reset)(self.session);
            self.stream_active = false;
            Ok(text)
        }
    }

    pub fn reset(&mut self) {
        if self.stream_active {
            unsafe {
                (self.fn_stream_reset)(self.session);
            }
            self.stream_active = false;
        }
    }

    pub fn current_text(&self) -> Result<String> {
        unsafe {
            let mut st = std::mem::zeroed::<TranscribeStreamText>();
            (self.fn_stream_text_init)(&mut st);
            let rc = (self.fn_stream_get_text)(self.session, &mut st);
            if rc != TRANSCRIBE_OK {
                return Err(anyhow!(
                    "transcribe_stream_get_text failed: {}",
                    status_to_str(self.fn_status_string, rc)
                ));
            }
            if st.full_text.is_null() {
                return Ok(String::new());
            }
            let text = if st.full_text_bytes > 0 {
                let slice =
                    std::slice::from_raw_parts(st.full_text as *const u8, st.full_text_bytes as usize);
                String::from_utf8_lossy(slice).trim().to_string()
            } else {
                CStr::from_ptr(st.full_text)
                    .to_string_lossy()
                    .trim()
                    .to_string()
            };
            Ok(text)
        }
    }
}

impl Drop for TranscribeEngine {
    fn drop(&mut self) {
        if !self.session.is_null() {
            unsafe {
                (self.fn_close)(self.session);
            }
            self.session = std::ptr::null_mut();
        }
    }
}

unsafe fn verify_struct_size(
    fn_abi_size: FnAbiStructSize,
    name: &str,
    abi_id: c_int,
    rust_size: usize,
) -> Result<()> {
    let native = unsafe { fn_abi_size(abi_id) };
    if native != 0 && native != rust_size {
        return Err(anyhow!(
            "ABI size mismatch for {}: rust={} vs native={}",
            name,
            rust_size,
            native
        ));
    }
    Ok(())
}

unsafe fn status_to_str(fn_status: FnStatusString, rc: c_int) -> String {
    let ptr = unsafe { fn_status(rc) };
    if ptr.is_null() {
        format!("code {}", rc)
    } else {
        unsafe { CStr::from_ptr(ptr) }.to_string_lossy().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffi_struct_sizes_match_transcribe_cpp_abi() {
        assert_eq!(std::mem::size_of::<TranscribeExt>(), 16);
        assert_eq!(std::mem::size_of::<TranscribeModelLoadParams>(), 32);
        assert_eq!(std::mem::size_of::<TranscribeSessionParams>(), 24);
        assert_eq!(std::mem::size_of::<TranscribeRunParams>(), 112);
        assert_eq!(std::mem::size_of::<TranscribeStreamParams>(), 24);
        assert_eq!(std::mem::size_of::<TranscribeStreamUpdate>(), 48);
        assert_eq!(std::mem::size_of::<TranscribeStreamText>(), 64);
        assert_eq!(std::mem::size_of::<TranscribeParakeetStreamExt>(), 24);
    }
}
