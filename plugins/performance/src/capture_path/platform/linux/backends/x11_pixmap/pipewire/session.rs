use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::fd::RawFd;

use super::super::capture::{Capture, FrameLayout, FrameSlot};
use super::ffi::{
    Api, BufferEvent, LoopControlMethods, ParamChanged, Pod, PwBuffer, PwLoop, SpaHook,
    SpaMetaHeader, StateChanged, Stream, StreamEvents, DATA_DMABUF, DIRECTION_OUTPUT, ID_ANY,
    META_HEADER, PARAM_FORMAT, STREAM_FLAG_ALLOC_BUFFERS, STREAM_FLAG_DRIVER,
    VERSION_STREAM_EVENTS,
};
use super::pacing::{Tick, Ticks};
use super::params::{self, Modifier, Reply};
use super::pod;
use super::state::{Flow, StateChange, Step};
use super::wakeups::Wakeups;
use super::StreamError;
use crate::capture_path::PickTrace;

const MEDIA_CLASS: (&CStr, &CStr) = (c"media.class", c"Video/Source");
const NODE_NAME: &CStr = c"node.name";
const NODE_DESCRIPTION: &CStr = c"node.description";
const NO_SLOT: usize = 0;

static STREAM_EVENTS: StreamEvents = StreamEvents {
    version: VERSION_STREAM_EVENTS,
    destroy: None,
    state_changed: Some(on_state_changed as StateChanged),
    control_info: None,
    io_changed: None,
    param_changed: Some(on_param_changed as ParamChanged),
    add_buffer: Some(on_add_buffer as BufferEvent),
    remove_buffer: Some(on_remove_buffer as BufferEvent),
    process: None,
    drained: None,
    command: None,
    trigger_done: None,
};

struct Shared {
    capture: RefCell<Capture>,
    states: RefCell<Vec<StateChange>>,
    format: RefCell<Option<Vec<u8>>>,
    fault: RefCell<Option<StreamError>>,
    layout: Cell<FrameLayout>,
}

impl Shared {
    fn record(&self, fault: StreamError) {
        if let Ok(mut slot) = self.fault.try_borrow_mut() {
            slot.get_or_insert(fault);
        }
    }
}

fn shared_from<'a>(data: *mut c_void) -> Option<&'a Shared> {
    // SAFETY: data is the Shared box the session registered with the listener, alive until the stream is destroyed.
    unsafe { data.cast::<Shared>().as_ref() }
}

extern "C" fn on_state_changed(data: *mut c_void, _old: c_int, state: c_int, error: *const c_char) {
    let Some(shared) = shared_from(data) else {
        return;
    };
    let error = message(error);
    match shared.states.try_borrow_mut() {
        Ok(mut states) => states.push(StateChange { state, error }),
        Err(_) => shared.record(StreamError::Reentered("state_changed")),
    }
}

fn message(error: *const c_char) -> Option<String> {
    if error.is_null() {
        return None;
    }
    // SAFETY: PipeWire passes a NUL-terminated message for the length of the callback.
    let text = unsafe { CStr::from_ptr(error) };
    Some(text.to_string_lossy().into_owned())
}

extern "C" fn on_param_changed(data: *mut c_void, id: u32, param: *const Pod) {
    let Some(shared) = shared_from(data) else {
        return;
    };
    if id != PARAM_FORMAT || param.is_null() {
        return;
    }
    // SAFETY: a pod starts with its eight-byte header, which PipeWire keeps valid for this call.
    let header = unsafe { std::slice::from_raw_parts(param.cast::<u8>(), 8) };
    let Some(length) = pod::pod_len(header) else {
        return;
    };
    // SAFETY: the header gives the length of the whole pod, which PipeWire keeps valid for this call.
    let bytes = unsafe { std::slice::from_raw_parts(param.cast::<u8>(), length) }.to_vec();
    match shared.format.try_borrow_mut() {
        Ok(mut format) => *format = Some(bytes),
        Err(_) => shared.record(StreamError::Reentered("param_changed")),
    }
}

extern "C" fn on_add_buffer(data: *mut c_void, buffer: *mut PwBuffer) {
    let Some(shared) = shared_from(data) else {
        return;
    };
    // SAFETY: PipeWire passes a live buffer for the length of this call, and nothing else touches it now.
    let Some(buffer) = (unsafe { buffer.as_mut() }) else {
        return;
    };
    let Ok(mut capture) = shared.capture.try_borrow_mut() else {
        shared.record(StreamError::Reentered("add_buffer"));
        return;
    };
    match capture.attach() {
        Ok(slot) => {
            if !hand_out(buffer, slot, shared.layout.get()) {
                capture.detach(slot.index);
                shared.record(StreamError::NoDataPlane);
            }
        }
        Err(error) => shared.record(StreamError::Capture(error)),
    }
}

extern "C" fn on_remove_buffer(data: *mut c_void, buffer: *mut PwBuffer) {
    let Some(shared) = shared_from(data) else {
        return;
    };
    // SAFETY: PipeWire passes a live buffer for the length of this call, and nothing else touches it now.
    let Some(buffer) = (unsafe { buffer.as_mut() }) else {
        return;
    };
    let Some(index) = slot_of(buffer) else {
        return;
    };
    buffer.user_data = std::ptr::null_mut();
    match shared.capture.try_borrow_mut() {
        Ok(mut capture) => capture.detach(index),
        Err(_) => shared.record(StreamError::Reentered("remove_buffer")),
    }
}

fn hand_out(buffer: &mut PwBuffer, slot: FrameSlot, layout: FrameLayout) -> bool {
    // SAFETY: PipeWire allocated the spa buffer with its data planes for this pw_buffer.
    let Some(spa) = (unsafe { buffer.buffer.as_mut() }) else {
        return false;
    };
    if spa.n_datas == 0 {
        return false;
    }
    // SAFETY: n_datas is at least one, so the first data plane exists.
    let Some(plane) = (unsafe { spa.datas.as_mut() }) else {
        return false;
    };
    plane.kind = DATA_DMABUF;
    plane.flags = 0;
    plane.fd = i64::from(slot.fd);
    plane.mapoffset = 0;
    plane.maxsize = layout.size();
    plane.data = std::ptr::null_mut();
    // SAFETY: PipeWire gives every data plane a chunk it owns.
    if let Some(chunk) = unsafe { plane.chunk.as_mut() } {
        chunk.offset = slot.offset;
        chunk.size = layout.size();
        chunk.stride = layout.stride as i32;
    }
    buffer.user_data = (slot.index + 1) as *mut c_void;
    true
}

fn slot_of(buffer: &PwBuffer) -> Option<usize> {
    match buffer.user_data as usize {
        NO_SLOT => None,
        tagged => Some(tagged - 1),
    }
}

fn finish_frame(buffer: &mut PwBuffer, offset: u32, layout: FrameLayout, sequence: u64) {
    // SAFETY: the buffer was dequeued from the stream, so its spa buffer is live and owned by this thread until queued.
    let Some(spa) = (unsafe { buffer.buffer.as_mut() }) else {
        return;
    };
    let metas: &mut [_] = if spa.metas.is_null() {
        &mut []
    } else {
        // SAFETY: PipeWire stores n_metas metadata entries behind metas.
        unsafe { std::slice::from_raw_parts_mut(spa.metas, spa.n_metas as usize) }
    };
    let header = metas
        .iter_mut()
        .find(|meta| {
            meta.kind == META_HEADER && meta.size as usize >= std::mem::size_of::<SpaMetaHeader>()
        })
        // SAFETY: a header meta of at least this size holds a spa_meta_header.
        .and_then(|meta| unsafe { meta.data.cast::<SpaMetaHeader>().as_mut() });
    if let Some(header) = header {
        header.pts = monotonic_nanos();
        header.flags = 0;
        header.seq = sequence;
        header.dts_offset = 0;
    }
    if spa.n_datas == 0 {
        return;
    }
    // SAFETY: n_datas is at least one, and its chunk belongs to the dequeued buffer.
    if let Some(chunk) = unsafe { spa.datas.as_mut().and_then(|plane| plane.chunk.as_mut()) } {
        chunk.offset = offset;
        chunk.size = layout.size();
        chunk.stride = layout.stride as i32;
        chunk.flags = 0;
    }
}

fn monotonic_nanos() -> i64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: now is a valid timespec to write into.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    let seconds: i128 = now.tv_sec.into();
    let nanos: i128 = now.tv_nsec.into();
    i64::try_from(seconds * 1_000_000_000 + nanos).unwrap_or(i64::MAX)
}

struct LoopControl {
    methods: *const LoopControlMethods,
    object: *mut c_void,
}

pub(super) struct Session {
    api: Api,
    shared: Box<Shared>,
    hook: Box<SpaHook>,
    pw_loop: *mut PwLoop,
    context: *mut c_void,
    core: *mut c_void,
    stream: *mut Stream,
    entered: bool,
    sequence: u64,
    first_buffer: Option<PickTrace>,
    ticks: Ticks,
}

impl Session {
    pub(super) fn start(
        api: Api,
        capture: Capture,
        description: &str,
        trace: Option<PickTrace>,
    ) -> Result<Self, StreamError> {
        // SAFETY: pw_init accepts null arguments and is balanced by pw_deinit in drop.
        unsafe { (api.init)(std::ptr::null_mut(), std::ptr::null_mut()) };
        let layout = capture.layout();
        let mut session = Self {
            api,
            shared: Box::new(Shared {
                capture: RefCell::new(capture),
                states: RefCell::new(Vec::new()),
                format: RefCell::new(None),
                fault: RefCell::new(None),
                layout: Cell::new(layout),
            }),
            hook: Box::new(SpaHook::zeroed()),
            pw_loop: std::ptr::null_mut(),
            context: std::ptr::null_mut(),
            core: std::ptr::null_mut(),
            stream: std::ptr::null_mut(),
            entered: false,
            sequence: 0,
            first_buffer: trace,
            ticks: Ticks::default(),
        };
        session.connect(description, layout)?;
        Ok(session)
    }

    fn connect(&mut self, description: &str, layout: FrameLayout) -> Result<(), StreamError> {
        // SAFETY: null properties ask for a default loop.
        self.pw_loop = unsafe { (self.api.loop_new)(std::ptr::null()) };
        if self.pw_loop.is_null() {
            return Err(StreamError::Null("pw_loop_new"));
        }
        // SAFETY: the loop is live; null properties and no user data are allowed.
        self.context = unsafe { (self.api.context_new)(self.pw_loop, std::ptr::null_mut(), 0) };
        if self.context.is_null() {
            return Err(StreamError::Null("pw_context_new"));
        }
        // SAFETY: the context is live; null properties and no user data are allowed.
        self.core = unsafe { (self.api.context_connect)(self.context, std::ptr::null_mut(), 0) };
        if self.core.is_null() {
            return Err(StreamError::NoDaemon);
        }
        let properties = self.properties(description)?;
        let name =
            CString::new(crate::PLUGIN_ID).map_err(|_| StreamError::Null("pw_stream_new"))?;
        // SAFETY: the core is live, the name is NUL-terminated, and the stream takes ownership of the properties.
        self.stream = unsafe { (self.api.stream_new)(self.core, name.as_ptr(), properties) };
        if self.stream.is_null() {
            return Err(StreamError::Null("pw_stream_new"));
        }
        let shared: *const Shared = &*self.shared;
        // SAFETY: the hook and Shared are boxed and outlive the stream, and the events table is static.
        unsafe {
            (self.api.stream_add_listener)(
                self.stream,
                &mut *self.hook,
                &STREAM_EVENTS,
                shared.cast_mut().cast(),
            )
        };
        let offered = Aligned::from(params::enum_format(&layout, Modifier::Offered));
        let mut pods = [offered.as_pod()];
        // SAFETY: the stream is live and the one pod stays alive for the call.
        let connected = unsafe {
            (self.api.stream_connect)(
                self.stream,
                DIRECTION_OUTPUT,
                ID_ANY,
                STREAM_FLAG_DRIVER | STREAM_FLAG_ALLOC_BUFFERS,
                pods.as_mut_ptr(),
                pods.len() as u32,
            )
        };
        if connected < 0 {
            return Err(StreamError::Call {
                call: "pw_stream_connect",
                code: connected,
            });
        }
        let control = self.control()?;
        let enter = method(control.methods, |methods| methods.enter)?;
        // SAFETY: the loop control object belongs to this live loop, entered once on this thread.
        unsafe { enter(control.object) };
        self.entered = true;
        Ok(())
    }

    fn properties(&self, description: &str) -> Result<*mut c_void, StreamError> {
        let description = CString::new(description.replace('\0', " "))
            .map_err(|_| StreamError::Null("pw_properties_set"))?;
        let name =
            CString::new(crate::PLUGIN_ID).map_err(|_| StreamError::Null("pw_properties_set"))?;
        // SAFETY: a null first key ends the variadic list at once.
        let properties = unsafe { (self.api.properties_new)(std::ptr::null::<c_char>()) };
        if properties.is_null() {
            return Err(StreamError::Null("pw_properties_new"));
        }
        let entries = [
            (MEDIA_CLASS.0, MEDIA_CLASS.1),
            (NODE_NAME, name.as_c_str()),
            (NODE_DESCRIPTION, description.as_c_str()),
        ];
        for (key, value) in entries {
            // SAFETY: the properties are live and both strings are NUL-terminated; PipeWire copies them.
            unsafe { (self.api.properties_set)(properties, key.as_ptr(), value.as_ptr()) };
        }
        Ok(properties)
    }

    fn control(&self) -> Result<LoopControl, StreamError> {
        // SAFETY: the loop is live and its control interface lives as long as the loop.
        let interface = unsafe {
            self.pw_loop
                .as_ref()
                .and_then(|pw_loop| pw_loop.control.as_ref())
        }
        .ok_or(StreamError::Null("pw_loop control"))?;
        if interface.cb.funcs.is_null() {
            return Err(StreamError::Null("pw_loop control methods"));
        }
        Ok(LoopControl {
            methods: interface.cb.funcs.cast(),
            object: interface.cb.data,
        })
    }

    pub(super) fn run(
        &mut self,
        wakeups: &Wakeups,
        on_node: &mut dyn FnMut(u32),
    ) -> Result<(), StreamError> {
        let control = self.control()?;
        let get_fd = method(control.methods, |methods| methods.get_fd)?;
        let iterate = method(control.methods, |methods| methods.iterate)?;
        // SAFETY: the loop control object belongs to this live loop.
        let loop_fd: RawFd = unsafe { get_fd(control.object) };
        let display_fd = self.shared.capture.borrow().connection_fd();
        let mut flow = Flow::default();
        loop {
            self.settle(&mut flow, wakeups, on_node)?;
            let ready = wakeups.wait(display_fd, loop_fd)?;
            if ready.stop {
                log::debug!(
                    "the share stopped: {} frames sent, {} ticks without a free buffer, {} idle",
                    self.ticks.sent,
                    self.ticks.without_buffer,
                    self.ticks.idle
                );
                return Ok(());
            }
            if ready.display {
                self.shared.capture.borrow_mut().drain_events();
            }
            if ready.pipewire {
                // SAFETY: the loop was entered on this thread, and a zero timeout only dispatches what is ready.
                let dispatched = unsafe { iterate(control.object, 0) };
                if dispatched < 0 && dispatched != -libc::EINTR {
                    return Err(StreamError::Call {
                        call: "pw_loop_iterate",
                        code: dispatched,
                    });
                }
                self.settle(&mut flow, wakeups, on_node)?;
            }
            if ready.tick {
                let tick = self.tick(&flow)?;
                self.ticks.count(tick);
            }
        }
    }

    fn settle(
        &mut self,
        flow: &mut Flow,
        wakeups: &Wakeups,
        on_node: &mut dyn FnMut(u32),
    ) -> Result<(), StreamError> {
        if let Some(fault) = self.shared.fault.take() {
            return Err(fault);
        }
        if let Some(format) = self.shared.format.take() {
            self.answer(&format, wakeups)?;
            if let Some(fault) = self.shared.fault.take() {
                return Err(fault);
            }
        }
        for change in self.shared.states.take() {
            match flow.apply(change) {
                Step::Announce => {
                    // SAFETY: the stream is live.
                    on_node(unsafe { (self.api.stream_get_node_id)(self.stream) });
                }
                Step::Continue => {}
                Step::Fail(fault) => return Err(fault),
            }
        }
        Ok(())
    }

    fn answer(&mut self, format: &[u8], wakeups: &Wakeups) -> Result<(), StreamError> {
        let layout = self.shared.layout.get();
        match params::reply_to_format(format, &layout) {
            Reply::MemoryRefused => Err(StreamError::MemoryRequested),
            Reply::Fixate(pods) => self.update_params(pods),
            Reply::Settle { params, interval } => {
                self.update_params(params)?;
                log::debug!(
                    "format settled: BGRx {}x{} modifier 0x{:016x}, a frame every {interval:?}",
                    layout.width,
                    layout.height,
                    layout.modifier
                );
                wakeups.arm(interval)
            }
        }
    }

    fn update_params(&mut self, pods: Vec<Vec<u8>>) -> Result<(), StreamError> {
        let aligned: Vec<Aligned> = pods.into_iter().map(Aligned::from).collect();
        let mut pointers: Vec<*const Pod> = aligned.iter().map(Aligned::as_pod).collect();
        // SAFETY: the stream is live and every pod stays alive for the call.
        let updated = unsafe {
            (self.api.stream_update_params)(
                self.stream,
                pointers.as_mut_ptr(),
                pointers.len() as u32,
            )
        };
        if updated < 0 {
            return Err(StreamError::Call {
                call: "pw_stream_update_params",
                code: updated,
            });
        }
        Ok(())
    }

    fn tick(&mut self, flow: &Flow) -> Result<Tick, StreamError> {
        if !flow.streaming() {
            return Ok(Tick::Idle);
        }
        // SAFETY: the stream is live and buffers are dequeued only on this thread.
        let raw = unsafe { (self.api.stream_dequeue_buffer)(self.stream) };
        // SAFETY: a dequeued buffer belongs to this thread until it is queued again.
        let Some(buffer) = (unsafe { raw.as_mut() }) else {
            return Ok(Tick::NoBuffer);
        };
        let index = slot_of(buffer).ok_or(StreamError::NoDataPlane)?;
        let slot = self.shared.capture.borrow_mut().fill(index)?;
        finish_frame(buffer, slot.offset, self.shared.layout.get(), self.sequence);
        self.sequence += 1;
        // SAFETY: the buffer was dequeued from this stream above.
        let queued = unsafe { (self.api.stream_queue_buffer)(self.stream, raw) };
        if queued < 0 {
            return Err(StreamError::Call {
                call: "pw_stream_queue_buffer",
                code: queued,
            });
        }
        if let Some(trace) = self.first_buffer.take() {
            trace.mark("first_buffer");
        }
        // SAFETY: the stream is live.
        if unsafe { (self.api.stream_is_driving)(self.stream) } {
            // SAFETY: the stream is live and drives the graph, so it may start a cycle.
            unsafe { (self.api.stream_trigger_process)(self.stream) };
        }
        Ok(Tick::Sent)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.entered {
            if let Ok(control) = self.control() {
                if let Ok(leave) = method(control.methods, |methods| methods.leave) {
                    // SAFETY: the loop was entered on this thread and is left once.
                    unsafe { leave(control.object) };
                }
            }
        }
        if !self.stream.is_null() {
            // SAFETY: the stream is live and destroyed once, while Shared and the hook still live.
            unsafe { (self.api.stream_destroy)(self.stream) };
        }
        if !self.core.is_null() {
            // SAFETY: the core is live and disconnected once.
            unsafe { (self.api.core_disconnect)(self.core) };
        }
        if !self.context.is_null() {
            // SAFETY: the context is live and destroyed once.
            unsafe { (self.api.context_destroy)(self.context) };
        }
        if !self.pw_loop.is_null() {
            // SAFETY: the loop is live and destroyed once, after everything that ran on it.
            unsafe { (self.api.loop_destroy)(self.pw_loop) };
        }
        // SAFETY: balances the pw_init in start.
        unsafe { (self.api.deinit)() };
    }
}

fn method<F: Copy>(
    methods: *const LoopControlMethods,
    pick: impl Fn(&LoopControlMethods) -> Option<F>,
) -> Result<F, StreamError> {
    // SAFETY: the methods table belongs to the live loop control interface.
    unsafe { methods.as_ref() }
        .and_then(pick)
        .ok_or(StreamError::Null("pw_loop control method"))
}

struct Aligned(Vec<u64>);

impl From<Vec<u8>> for Aligned {
    fn from(bytes: Vec<u8>) -> Self {
        let words = bytes
            .chunks(8)
            .map(|chunk| {
                let mut word = [0u8; 8];
                word[..chunk.len()].copy_from_slice(chunk);
                u64::from_ne_bytes(word)
            })
            .collect();
        Self(words)
    }
}

impl Aligned {
    fn as_pod(&self) -> *const Pod {
        self.0.as_ptr().cast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_valid_plane_gets_a_slot_and_frame_metadata() {
        use super::super::ffi::{SpaBuffer, SpaChunk, SpaData, SpaMeta};
        use std::ptr::null_mut;

        let mut chunk = SpaChunk {
            offset: 0,
            size: 0,
            stride: 0,
            flags: 1,
        };
        let mut plane = SpaData {
            kind: 0,
            flags: 1,
            fd: -1,
            mapoffset: 0,
            maxsize: 0,
            data: null_mut(),
            chunk: &mut chunk,
        };
        let mut header = SpaMetaHeader {
            flags: 1,
            offset: 0,
            pts: 0,
            dts_offset: 1,
            seq: 0,
        };
        let mut meta = SpaMeta {
            kind: META_HEADER,
            size: 1,
            data: std::ptr::from_mut(&mut header).cast(),
        };
        let mut spa = SpaBuffer {
            n_metas: 1,
            n_datas: 0,
            metas: &mut meta,
            datas: &mut plane,
        };
        let mut buffer = PwBuffer {
            buffer: &mut spa,
            user_data: null_mut(),
            size: 0,
            requested: 0,
            time: 0,
        };
        let slot = FrameSlot {
            index: 0,
            fd: 7,
            offset: 4,
        };
        let layout = FrameLayout {
            width: 3,
            height: 2,
            stride: 16,
            modifier: 0,
        };
        assert!(!hand_out(&mut buffer, slot, layout));
        assert_eq!(slot_of(&buffer), None);
        spa.n_datas = 1;
        buffer.buffer = &mut spa;
        assert!(hand_out(&mut buffer, slot, layout));
        assert_eq!(slot_of(&buffer), Some(0));
        assert_eq!((plane.kind, plane.fd, plane.maxsize), (DATA_DMABUF, 7, 32));
        finish_frame(&mut buffer, 8, layout, 42);
        assert_eq!(header.seq, 0);
        assert_eq!(
            (chunk.offset, chunk.stride, chunk.size, chunk.flags),
            (8, 16, 32, 0)
        );
        meta.size = std::mem::size_of::<SpaMetaHeader>() as u32;
        spa.metas = &mut meta;
        buffer.buffer = &mut spa;
        finish_frame(&mut buffer, 12, layout, 43);
        assert_eq!((header.seq, header.flags, header.dts_offset), (43, 0, 0));
    }

    #[test]
    fn aligned_pods_keep_every_byte_in_order() {
        let cases: [Vec<u8>; 4] = [
            (0..16).collect(),
            (0..24).collect(),
            vec![0xff; 8],
            Vec::new(),
        ];
        for bytes in cases {
            let aligned = Aligned::from(bytes.clone());
            let back: Vec<u8> = aligned
                .0
                .iter()
                .flat_map(|word| word.to_ne_bytes())
                .take(bytes.len())
                .collect();
            assert_eq!(back, bytes);
            assert_eq!(aligned.as_pod() as usize % 8, 0);
        }
    }
}
