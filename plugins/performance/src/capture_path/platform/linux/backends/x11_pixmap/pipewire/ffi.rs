#![allow(
    dead_code,
    reason = "these structs mirror the PipeWire 1.0.5 headers, and PipeWire reads and writes their fields through raw pointers"
)]

use std::ffi::{c_char, c_int, c_void};

use super::super::capture::{Library, LoadError};

pub(super) type Loop = c_void;
pub(super) type Context = c_void;
pub(super) type Core = c_void;
pub(super) type Stream = c_void;
pub(super) type Properties = c_void;
pub(super) type Pod = c_void;

pub(super) const DIRECTION_OUTPUT: c_int = 1;
pub(super) const ID_ANY: u32 = u32::MAX;
pub(super) const STREAM_FLAG_DRIVER: c_int = 1 << 3;
pub(super) const STREAM_FLAG_ALLOC_BUFFERS: c_int = 1 << 8;
pub(super) const VERSION_STREAM_EVENTS: u32 = 2;
pub(super) const STATE_ERROR: c_int = -1;
pub(super) const STATE_UNCONNECTED: c_int = 0;
pub(super) const STATE_PAUSED: c_int = 2;
pub(super) const STATE_STREAMING: c_int = 3;
pub(super) const DATA_DMABUF: u32 = 3;
pub(super) const META_HEADER: u32 = 1;
pub(super) const PARAM_FORMAT: u32 = 4;

#[repr(C)]
pub(super) struct SpaChunk {
    pub(super) offset: u32,
    pub(super) size: u32,
    pub(super) stride: i32,
    pub(super) flags: i32,
}

#[repr(C)]
pub(super) struct SpaData {
    pub(super) kind: u32,
    pub(super) flags: u32,
    pub(super) fd: i64,
    pub(super) mapoffset: u32,
    pub(super) maxsize: u32,
    pub(super) data: *mut c_void,
    pub(super) chunk: *mut SpaChunk,
}

#[repr(C)]
pub(super) struct SpaMeta {
    pub(super) kind: u32,
    pub(super) size: u32,
    pub(super) data: *mut c_void,
}

#[repr(C)]
pub(super) struct SpaMetaHeader {
    pub(super) flags: u32,
    pub(super) offset: u32,
    pub(super) pts: i64,
    pub(super) dts_offset: i64,
    pub(super) seq: u64,
}

#[repr(C)]
pub(super) struct SpaBuffer {
    pub(super) n_metas: u32,
    pub(super) n_datas: u32,
    pub(super) metas: *mut SpaMeta,
    pub(super) datas: *mut SpaData,
}

#[repr(C)]
pub(super) struct PwBuffer {
    pub(super) buffer: *mut SpaBuffer,
    pub(super) user_data: *mut c_void,
    pub(super) size: u64,
    pub(super) requested: u64,
    pub(super) time: u64,
}

#[repr(C)]
pub(super) struct SpaList {
    pub(super) next: *mut SpaList,
    pub(super) prev: *mut SpaList,
}

#[repr(C)]
pub(super) struct SpaCallbacks {
    pub(super) funcs: *const c_void,
    pub(super) data: *mut c_void,
}

#[repr(C)]
pub(super) struct SpaHook {
    pub(super) link: SpaList,
    pub(super) cb: SpaCallbacks,
    pub(super) removed: Option<unsafe extern "C" fn(*mut SpaHook)>,
    pub(super) private: *mut c_void,
}

impl SpaHook {
    pub(super) fn zeroed() -> Self {
        Self {
            link: SpaList {
                next: std::ptr::null_mut(),
                prev: std::ptr::null_mut(),
            },
            cb: SpaCallbacks {
                funcs: std::ptr::null(),
                data: std::ptr::null_mut(),
            },
            removed: None,
            private: std::ptr::null_mut(),
        }
    }
}

#[repr(C)]
pub(super) struct SpaInterface {
    pub(super) kind: *const c_char,
    pub(super) version: u32,
    pub(super) cb: SpaCallbacks,
}

#[repr(C)]
pub(super) struct LoopControlMethods {
    pub(super) version: u32,
    pub(super) get_fd: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    pub(super) add_hook:
        Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void, *mut c_void)>,
    pub(super) enter: Option<unsafe extern "C" fn(*mut c_void)>,
    pub(super) leave: Option<unsafe extern "C" fn(*mut c_void)>,
    pub(super) iterate: Option<unsafe extern "C" fn(*mut c_void, c_int) -> c_int>,
    pub(super) check: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
}

#[repr(C)]
pub(super) struct PwLoop {
    pub(super) system: *mut c_void,
    pub(super) spa_loop: *mut c_void,
    pub(super) control: *mut SpaInterface,
    pub(super) utils: *mut c_void,
}

pub(super) type StateChanged = unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char);
pub(super) type ParamChanged = unsafe extern "C" fn(*mut c_void, u32, *const Pod);
pub(super) type BufferEvent = unsafe extern "C" fn(*mut c_void, *mut PwBuffer);

#[repr(C)]
pub(super) struct StreamEvents {
    pub(super) version: u32,
    pub(super) destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    pub(super) state_changed: Option<StateChanged>,
    pub(super) control_info: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_void)>,
    pub(super) io_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *mut c_void, u32)>,
    pub(super) param_changed: Option<ParamChanged>,
    pub(super) add_buffer: Option<BufferEvent>,
    pub(super) remove_buffer: Option<BufferEvent>,
    pub(super) process: Option<unsafe extern "C" fn(*mut c_void)>,
    pub(super) drained: Option<unsafe extern "C" fn(*mut c_void)>,
    pub(super) command: Option<unsafe extern "C" fn(*mut c_void, *const c_void)>,
    pub(super) trigger_done: Option<unsafe extern "C" fn(*mut c_void)>,
}

type Init = unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char);
type Deinit = unsafe extern "C" fn();
type LoopNew = unsafe extern "C" fn(*const c_void) -> *mut PwLoop;
type LoopDestroy = unsafe extern "C" fn(*mut PwLoop);
type ContextNew = unsafe extern "C" fn(*mut PwLoop, *mut Properties, usize) -> *mut Context;
type ContextDestroy = unsafe extern "C" fn(*mut Context);
type ContextConnect = unsafe extern "C" fn(*mut Context, *mut Properties, usize) -> *mut Core;
type CoreDisconnect = unsafe extern "C" fn(*mut Core) -> c_int;
type PropertiesNew = unsafe extern "C" fn(*const c_char, ...) -> *mut Properties;
type PropertiesSet = unsafe extern "C" fn(*mut Properties, *const c_char, *const c_char) -> c_int;
type StreamNew = unsafe extern "C" fn(*mut Core, *const c_char, *mut Properties) -> *mut Stream;
type StreamDestroy = unsafe extern "C" fn(*mut Stream);
type StreamAddListener =
    unsafe extern "C" fn(*mut Stream, *mut SpaHook, *const StreamEvents, *mut c_void);
type StreamConnect =
    unsafe extern "C" fn(*mut Stream, c_int, u32, c_int, *mut *const Pod, u32) -> c_int;
type StreamUpdateParams = unsafe extern "C" fn(*mut Stream, *mut *const Pod, u32) -> c_int;
type StreamGetNodeId = unsafe extern "C" fn(*mut Stream) -> u32;
type StreamDequeueBuffer = unsafe extern "C" fn(*mut Stream) -> *mut PwBuffer;
type StreamQueueBuffer = unsafe extern "C" fn(*mut Stream, *mut PwBuffer) -> c_int;
type StreamIsDriving = unsafe extern "C" fn(*mut Stream) -> bool;
type StreamTriggerProcess = unsafe extern "C" fn(*mut Stream) -> c_int;

pub(super) struct Api {
    pub(super) init: Init,
    pub(super) deinit: Deinit,
    pub(super) loop_new: LoopNew,
    pub(super) loop_destroy: LoopDestroy,
    pub(super) context_new: ContextNew,
    pub(super) context_destroy: ContextDestroy,
    pub(super) context_connect: ContextConnect,
    pub(super) core_disconnect: CoreDisconnect,
    pub(super) properties_new: PropertiesNew,
    pub(super) properties_set: PropertiesSet,
    pub(super) stream_new: StreamNew,
    pub(super) stream_destroy: StreamDestroy,
    pub(super) stream_add_listener: StreamAddListener,
    pub(super) stream_connect: StreamConnect,
    pub(super) stream_update_params: StreamUpdateParams,
    pub(super) stream_get_node_id: StreamGetNodeId,
    pub(super) stream_dequeue_buffer: StreamDequeueBuffer,
    pub(super) stream_queue_buffer: StreamQueueBuffer,
    pub(super) stream_is_driving: StreamIsDriving,
    pub(super) stream_trigger_process: StreamTriggerProcess,
}

impl Api {
    pub(super) fn load() -> Result<Self, LoadError> {
        let library = Library::open(c"libpipewire-0.3.so.0")?;
        Ok(Self {
            init: library.function(c"pw_init")?,
            deinit: library.function(c"pw_deinit")?,
            loop_new: library.function(c"pw_loop_new")?,
            loop_destroy: library.function(c"pw_loop_destroy")?,
            context_new: library.function(c"pw_context_new")?,
            context_destroy: library.function(c"pw_context_destroy")?,
            context_connect: library.function(c"pw_context_connect")?,
            core_disconnect: library.function(c"pw_core_disconnect")?,
            properties_new: library.function(c"pw_properties_new")?,
            properties_set: library.function(c"pw_properties_set")?,
            stream_new: library.function(c"pw_stream_new")?,
            stream_destroy: library.function(c"pw_stream_destroy")?,
            stream_add_listener: library.function(c"pw_stream_add_listener")?,
            stream_connect: library.function(c"pw_stream_connect")?,
            stream_update_params: library.function(c"pw_stream_update_params")?,
            stream_get_node_id: library.function(c"pw_stream_get_node_id")?,
            stream_dequeue_buffer: library.function(c"pw_stream_dequeue_buffer")?,
            stream_queue_buffer: library.function(c"pw_stream_queue_buffer")?,
            stream_is_driving: library.function(c"pw_stream_is_driving")?,
            stream_trigger_process: library.function(c"pw_stream_trigger_process")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{align_of, offset_of, size_of};

    use super::*;

    #[test]
    fn bound_structs_match_the_pipewire_1_0_5_headers() {
        let sizes = [
            (
                "spa_buffer",
                size_of::<SpaBuffer>(),
                align_of::<SpaBuffer>(),
                24,
                8,
            ),
            (
                "spa_meta",
                size_of::<SpaMeta>(),
                align_of::<SpaMeta>(),
                16,
                8,
            ),
            (
                "spa_data",
                size_of::<SpaData>(),
                align_of::<SpaData>(),
                40,
                8,
            ),
            (
                "spa_chunk",
                size_of::<SpaChunk>(),
                align_of::<SpaChunk>(),
                16,
                4,
            ),
            (
                "spa_meta_header",
                size_of::<SpaMetaHeader>(),
                align_of::<SpaMetaHeader>(),
                32,
                8,
            ),
            (
                "pw_buffer",
                size_of::<PwBuffer>(),
                align_of::<PwBuffer>(),
                40,
                8,
            ),
            (
                "pw_stream_events",
                size_of::<StreamEvents>(),
                align_of::<StreamEvents>(),
                96,
                8,
            ),
            (
                "spa_hook",
                size_of::<SpaHook>(),
                align_of::<SpaHook>(),
                48,
                8,
            ),
            (
                "spa_interface",
                size_of::<SpaInterface>(),
                align_of::<SpaInterface>(),
                32,
                8,
            ),
            (
                "spa_callbacks",
                size_of::<SpaCallbacks>(),
                align_of::<SpaCallbacks>(),
                16,
                8,
            ),
            (
                "spa_loop_control_methods",
                size_of::<LoopControlMethods>(),
                align_of::<LoopControlMethods>(),
                56,
                8,
            ),
            ("pw_loop", size_of::<PwLoop>(), align_of::<PwLoop>(), 32, 8),
        ];
        for (name, size, align, expected_size, expected_align) in sizes {
            assert_eq!((size, align), (expected_size, expected_align), "{name}");
        }
    }

    #[test]
    fn bound_fields_sit_where_the_pipewire_1_0_5_headers_put_them() {
        let fields = [
            ("spa_buffer.n_metas", offset_of!(SpaBuffer, n_metas), 0),
            ("spa_buffer.n_datas", offset_of!(SpaBuffer, n_datas), 4),
            ("spa_buffer.metas", offset_of!(SpaBuffer, metas), 8),
            ("spa_buffer.datas", offset_of!(SpaBuffer, datas), 16),
            ("spa_meta.type", offset_of!(SpaMeta, kind), 0),
            ("spa_meta.size", offset_of!(SpaMeta, size), 4),
            ("spa_meta.data", offset_of!(SpaMeta, data), 8),
            ("spa_data.type", offset_of!(SpaData, kind), 0),
            ("spa_data.flags", offset_of!(SpaData, flags), 4),
            ("spa_data.fd", offset_of!(SpaData, fd), 8),
            ("spa_data.mapoffset", offset_of!(SpaData, mapoffset), 16),
            ("spa_data.maxsize", offset_of!(SpaData, maxsize), 20),
            ("spa_data.data", offset_of!(SpaData, data), 24),
            ("spa_data.chunk", offset_of!(SpaData, chunk), 32),
            ("spa_chunk.offset", offset_of!(SpaChunk, offset), 0),
            ("spa_chunk.size", offset_of!(SpaChunk, size), 4),
            ("spa_chunk.stride", offset_of!(SpaChunk, stride), 8),
            ("spa_chunk.flags", offset_of!(SpaChunk, flags), 12),
            ("spa_meta_header.flags", offset_of!(SpaMetaHeader, flags), 0),
            (
                "spa_meta_header.offset",
                offset_of!(SpaMetaHeader, offset),
                4,
            ),
            ("spa_meta_header.pts", offset_of!(SpaMetaHeader, pts), 8),
            (
                "spa_meta_header.dts_offset",
                offset_of!(SpaMetaHeader, dts_offset),
                16,
            ),
            ("spa_meta_header.seq", offset_of!(SpaMetaHeader, seq), 24),
            ("pw_buffer.buffer", offset_of!(PwBuffer, buffer), 0),
            ("pw_buffer.user_data", offset_of!(PwBuffer, user_data), 8),
            ("pw_buffer.size", offset_of!(PwBuffer, size), 16),
            ("pw_buffer.requested", offset_of!(PwBuffer, requested), 24),
            ("pw_buffer.time", offset_of!(PwBuffer, time), 32),
            (
                "pw_stream_events.version",
                offset_of!(StreamEvents, version),
                0,
            ),
            (
                "pw_stream_events.destroy",
                offset_of!(StreamEvents, destroy),
                8,
            ),
            (
                "pw_stream_events.state_changed",
                offset_of!(StreamEvents, state_changed),
                16,
            ),
            (
                "pw_stream_events.control_info",
                offset_of!(StreamEvents, control_info),
                24,
            ),
            (
                "pw_stream_events.io_changed",
                offset_of!(StreamEvents, io_changed),
                32,
            ),
            (
                "pw_stream_events.param_changed",
                offset_of!(StreamEvents, param_changed),
                40,
            ),
            (
                "pw_stream_events.add_buffer",
                offset_of!(StreamEvents, add_buffer),
                48,
            ),
            (
                "pw_stream_events.remove_buffer",
                offset_of!(StreamEvents, remove_buffer),
                56,
            ),
            (
                "pw_stream_events.process",
                offset_of!(StreamEvents, process),
                64,
            ),
            (
                "pw_stream_events.drained",
                offset_of!(StreamEvents, drained),
                72,
            ),
            (
                "pw_stream_events.command",
                offset_of!(StreamEvents, command),
                80,
            ),
            (
                "pw_stream_events.trigger_done",
                offset_of!(StreamEvents, trigger_done),
                88,
            ),
            ("spa_hook.link", offset_of!(SpaHook, link), 0),
            ("spa_hook.cb", offset_of!(SpaHook, cb), 16),
            ("spa_hook.removed", offset_of!(SpaHook, removed), 32),
            ("spa_hook.priv", offset_of!(SpaHook, private), 40),
            ("spa_interface.type", offset_of!(SpaInterface, kind), 0),
            (
                "spa_interface.version",
                offset_of!(SpaInterface, version),
                8,
            ),
            ("spa_interface.cb", offset_of!(SpaInterface, cb), 16),
            ("spa_callbacks.funcs", offset_of!(SpaCallbacks, funcs), 0),
            ("spa_callbacks.data", offset_of!(SpaCallbacks, data), 8),
            (
                "spa_loop_control_methods.version",
                offset_of!(LoopControlMethods, version),
                0,
            ),
            (
                "spa_loop_control_methods.get_fd",
                offset_of!(LoopControlMethods, get_fd),
                8,
            ),
            (
                "spa_loop_control_methods.add_hook",
                offset_of!(LoopControlMethods, add_hook),
                16,
            ),
            (
                "spa_loop_control_methods.enter",
                offset_of!(LoopControlMethods, enter),
                24,
            ),
            (
                "spa_loop_control_methods.leave",
                offset_of!(LoopControlMethods, leave),
                32,
            ),
            (
                "spa_loop_control_methods.iterate",
                offset_of!(LoopControlMethods, iterate),
                40,
            ),
            (
                "spa_loop_control_methods.check",
                offset_of!(LoopControlMethods, check),
                48,
            ),
            ("pw_loop.system", offset_of!(PwLoop, system), 0),
            ("pw_loop.loop", offset_of!(PwLoop, spa_loop), 8),
            ("pw_loop.control", offset_of!(PwLoop, control), 16),
            ("pw_loop.utils", offset_of!(PwLoop, utils), 24),
        ];
        for (name, actual, expected) in fields {
            assert_eq!(actual, expected, "{name}");
        }
    }
}
