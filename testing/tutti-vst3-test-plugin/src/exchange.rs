//! The data exchange as a plugin uses it: the instrument opens a queue with the host, fills and frees its
//! blocks from `process`, closes it, and (as its own edit controller) receives what was sent.
//!
//! Nothing here happens unless the test asks: the script ([`dx_ext`], [`dx_fault`], the config of
//! [`tutti_test_dx_config`](crate::tutti_test_dx_config)) chooses what the plugin does, and
//! [`tutti_test_dx_call`](crate::tutti_test_dx_call) makes it call the host from the calling thread. The
//! plugin opens its queue with the processor pointer of the component that was initialized last.
//!
//! Every block the plugin fills holds a sequence number in its first eight bytes (little-endian) and `j as
//! u8` in byte `j` from the eighth on; the receiver checks both and says so in the [`kind::DX_BLOCK`] record.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

use tutti_vst3_sys::Steinberg::Vst::{
    DataExchangeBlock, IAttributeListTrait, IAudioProcessor, IConnectionPointTrait,
    IDataExchangeHandler, IDataExchangeHandlerTrait, IDataExchangeReceiverTrait, IHostApplication,
    IHostApplicationTrait, IMessage, IMessageTrait,
};
use tutti_vst3_sys::Steinberg::{TBool, kNoInterface, kResultOk, tresult};
use tutti_vst3_sys::{ComPtr, ComRef, Guid, Interface};

use crate::com::{Held, bytes_tuid};
use crate::object::{host_get, peer_get};
use crate::record::{Record, kind, make, push, push_record, push_rt};

/// The bits of [`tutti_test_set_dx`](crate::tutti_test_set_dx)'s `ext`: what the plugin does and answers.
pub mod dx_ext {
    /// The instrument (the single-component plugin) answers `IDataExchangeReceiver`: it is its own receiver.
    pub const RECEIVER: u32 = 1;
    /// The gain component, whose controller is a separate object that answers no receiver, answers
    /// `IDataExchangeReceiver` itself: a host that asks the component instead of the controller finds it.
    pub const RECEIVER_ON_GAIN_COMPONENT: u32 = 1 << 1;
    /// `queueOpened` asks for the blocks on a background thread.
    pub const BACKGROUND: u32 = 1 << 2;
    /// `setupProcessing` opens a queue (the config), as the header recommends.
    pub const OPEN_IN_SETUP: u32 = 1 << 3;
    /// `setActive(true)` opens a queue, as the SDK's `DataExchangeHandler` helper does.
    pub const OPEN_IN_SET_ACTIVE: u32 = 1 << 4;
    /// `setActive(false)` closes the queue, as the SDK's helper does.
    pub const CLOSE_IN_SET_ACTIVE_OFF: u32 = 1 << 5;
    /// Each `process` locks `per_process` blocks, fills each, and frees each to send.
    pub const PROCESS_SEND: u32 = 1 << 6;
    /// Each `process` locks `per_process` blocks, fills each, and frees each to discard.
    pub const PROCESS_DISCARD: u32 = 1 << 7;
    /// Each `process` locks `per_process` blocks and never frees them: the queue runs out.
    pub const PROCESS_HOLD: u32 = 1 << 8;
    /// The receiver calls `closeQueue` (the last opened queue) from inside `onDataExchangeBlocksReceived`.
    pub const CLOSE_IN_RECEIVER: u32 = 1 << 9;
    /// The gain effect's separate controller is a minimal one that answers `IDataExchangeReceiver` itself (the
    /// way the SDK's sample does): the receiver is not the component, and `queueOpened`, the blocks and
    /// `queueClosed` reach it. The instrument and the other classes are unchanged.
    pub const RECEIVER_ON_GAIN_CONTROLLER: u32 = 1 << 10;
}

/// The bits of [`tutti_test_set_dx`](crate::tutti_test_set_dx)'s `fault`: calls that break the header.
pub mod dx_fault {
    /// `openQueue` with a block size of 0.
    pub const BLOCK_SIZE_ZERO: u64 = 1;
    /// `openQueue` with 0 blocks.
    pub const BLOCKS_ZERO: u64 = 1 << 1;
    /// `openQueue` with 1025 blocks (one above the most the binding allows).
    pub const BLOCKS_ABOVE_CAP: u64 = 1 << 2;
    /// `openQueue` with an alignment of 24.
    pub const ALIGNMENT_NOT_POWER_OF_TWO: u64 = 1 << 3;
    /// `openQueue` with an alignment of 8192 (above the most the binding allocates).
    pub const ALIGNMENT_ABOVE_CAP: u64 = 1 << 4;
    /// `openQueue` with a null out-parameter.
    pub const OUT_ID_NULL: u64 = 1 << 5;
    /// `openQueue` with a null processor.
    pub const PROCESSOR_NULL: u64 = 1 << 6;
    /// `closeQueue` of a queue id no queue has.
    pub const CLOSE_UNKNOWN_QUEUE: u64 = 1 << 7;
    /// `process` locks a block of a queue id no queue has.
    pub const LOCK_UNKNOWN_QUEUE: u64 = 1 << 8;
    /// `process` locks a block with a null block pointer.
    pub const LOCK_NULL_BLOCK: u64 = 1 << 9;
    /// `process` frees each block twice.
    pub const FREE_TWICE: u64 = 1 << 10;
    /// `process` frees a block id the queue does not have (9999) after each lock, and then the block.
    pub const FREE_UNKNOWN_BLOCK: u64 = 1 << 11;
    /// `process` frees each block of a queue id no queue has.
    pub const FREE_UNKNOWN_QUEUE: u64 = 1 << 12;
    /// `process` frees block 0 without having locked it.
    pub const FREE_NOT_LOCKED: u64 = 1 << 13;
    /// `openQueue` passes the component's `IComponent` face as the processor: the same object as its
    /// `IAudioProcessor`, at another address. Not a mistake: the host takes it.
    pub const PROCESSOR_OTHER_FACE: u64 = 1 << 14;
}

/// The kinds of [`tutti_test_dx_call`](crate::tutti_test_dx_call). Each makes a [`kind::DX_CALL`] record
/// (`a` the kind, `b` the `tresult` or code, `c` and `x` by kind) and answers the `tresult` the host gave, or a
/// code below.
pub mod dx_call {
    /// `openQueue` with the config (and the open faults); `c` the queue id the host wrote (-1 if none).
    pub const OPEN: u32 = 1;
    /// `closeQueue(a)`; a negative `a` is the queue opened last.
    pub const CLOSE: u32 = 2;
    /// Lock one block of the last queue, fill it and free it to send, from the calling thread; `c` the block
    /// id, `x` the `freeBlock` answer.
    pub const LOCK_AND_SEND: u32 = 3;
    /// Lock one block of the last queue and keep it locked; `c` the block id.
    pub const LOCK: u32 = 4;
    /// `freeBlock(last queue, a, true)`.
    pub const FREE: u32 = 5;
    /// The SDK helper's fallback: a `DataExchange` message with the `UserContextID` and a `Data` binary of the
    /// config's block size, sent through the peer `a` (0 the most recent, 1 the component's, 2 the
    /// controller's); `c` the `createInstance` answer.
    pub const SEND_FALLBACK: u32 = 6;
    /// `queueClosed`'s opposite on the plugin's own account: forget the queue id (the plugin lost track).
    pub const FORGET: u32 = 7;

    /// The host context does not answer `IDataExchangeHandler`.
    pub const NO_HANDLER: i32 = i32::MIN + 1;
    /// No peer to send the message to, or the call kind is unknown.
    pub const BAD_KIND: i32 = i32::MIN + 4;
}

const INVALID: u32 = i32::MAX as u32;

static EXT: AtomicU32 = AtomicU32::new(0);
static FAULT: AtomicU64 = AtomicU64::new(0);
/// `block_size`, `blocks`, `alignment`, `user_context`, `per_process`.
static CONFIG: [AtomicU32; 5] = [
    AtomicU32::new(64),
    AtomicU32::new(4),
    AtomicU32::new(0),
    AtomicU32::new(7),
    AtomicU32::new(1),
];
static QUEUE: AtomicU32 = AtomicU32::new(INVALID);
static BLOCK_SEQ: AtomicU64 = AtomicU64::new(0);
static PROCESSOR: AtomicPtr<IAudioProcessor> = AtomicPtr::new(std::ptr::null_mut());
static COMPONENT_FACE: AtomicPtr<IAudioProcessor> = AtomicPtr::new(std::ptr::null_mut());
static HANDLER: Mutex<Option<Held<IDataExchangeHandler>>> = Mutex::new(None);
static HANDLER_PTR: AtomicPtr<IDataExchangeHandler> = AtomicPtr::new(std::ptr::null_mut());
/// The size of a block of the last opened queue (what `queueOpened` was told).
static OPENED_SIZE: AtomicU32 = AtomicU32::new(0);

pub(crate) fn wants(bit: u32) -> bool {
    ext(bit)
}

fn ext(bit: u32) -> bool {
    EXT.load(Ordering::Relaxed) & bit != 0
}

fn fault(bit: u64) -> bool {
    FAULT.load(Ordering::Relaxed) & bit != 0
}

fn config(index: usize) -> u32 {
    CONFIG[index].load(Ordering::Relaxed)
}

pub(crate) fn set_script(ext_bits: u32, fault_bits: u64) {
    EXT.store(ext_bits, Ordering::SeqCst);
    FAULT.store(fault_bits, Ordering::SeqCst);
}

pub(crate) fn set_config(
    block_size: u32,
    blocks: u32,
    alignment: u32,
    context: u32,
    per_process: u32,
) {
    for (slot, value) in CONFIG
        .iter()
        .zip([block_size, blocks, alignment, context, per_process])
    {
        slot.store(value, Ordering::SeqCst);
    }
}

pub(crate) fn reset() {
    set_script(0, 0);
    set_config(64, 4, 0, 7, 1);
    QUEUE.store(INVALID, Ordering::SeqCst);
    HANDLER_PTR.store(std::ptr::null_mut(), Ordering::SeqCst);
    let old = HANDLER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    drop(old);
}

/// Whether an object answers `queryInterface(IDataExchangeReceiver)`: only the instrument (or, scripted,
/// the gain component).
pub(crate) fn receiver_denied(gain: bool, iid: &Guid) -> bool {
    use tutti_vst3_sys::Steinberg::Vst::IDataExchangeReceiver;
    *iid == IDataExchangeReceiver::IID
        && !if gain {
            ext(dx_ext::RECEIVER_ON_GAIN_COMPONENT)
        } else {
            ext(dx_ext::RECEIVER)
        }
}

/// Keeps the processor face of the component just initialized: what `openQueue` is given.
pub(crate) fn remember_processor(processor: *mut IAudioProcessor, component: *mut IAudioProcessor) {
    PROCESSOR.store(processor, Ordering::SeqCst);
    COMPONENT_FACE.store(component, Ordering::SeqCst);
}

/// Forgets it if it is the one kept (the component is gone).
pub(crate) fn forget_processor(processor: *mut IAudioProcessor) {
    let _ = PROCESSOR.compare_exchange(
        processor,
        std::ptr::null_mut(),
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
}

/// Asks the host context for the handler and keeps it; whether it answered.
unsafe fn fetch_handler() -> bool {
    let Some(host) = host_get() else {
        return false;
    };
    let Some(handler) = host.cast::<IDataExchangeHandler>() else {
        return false;
    };
    HANDLER_PTR.store(handler.as_ptr(), Ordering::SeqCst);
    let old = HANDLER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(Held(handler));
    drop(old);
    true
}

fn handler() -> Option<ComRef<'static, IDataExchangeHandler>> {
    let p = HANDLER_PTR.load(Ordering::SeqCst);
    // SAFETY: the pointer is the kept handler's, which stays alive in `HANDLER` until `reset`.
    unsafe { ComRef::from_raw(p) }
}

/// `openQueue` with the config and the open faults: the answer and the queue id the host wrote.
unsafe fn open() -> Option<(tresult, i64)> {
    if !fetch_handler() {
        return None;
    }
    let h = handler()?;
    let mut size = config(0);
    let mut blocks = config(1);
    let mut alignment = config(2);
    if fault(dx_fault::BLOCK_SIZE_ZERO) {
        size = 0;
    }
    if fault(dx_fault::BLOCKS_ZERO) {
        blocks = 0;
    }
    if fault(dx_fault::BLOCKS_ABOVE_CAP) {
        blocks = 1025;
    }
    if fault(dx_fault::ALIGNMENT_NOT_POWER_OF_TWO) {
        alignment = 24;
    }
    if fault(dx_fault::ALIGNMENT_ABOVE_CAP) {
        alignment = 8192;
    }
    let processor = if fault(dx_fault::PROCESSOR_NULL) {
        std::ptr::null_mut()
    } else if fault(dx_fault::PROCESSOR_OTHER_FACE) {
        COMPONENT_FACE.load(Ordering::SeqCst)
    } else {
        PROCESSOR.load(Ordering::SeqCst)
    };
    let mut id = INVALID;
    let out = if fault(dx_fault::OUT_ID_NULL) {
        std::ptr::null_mut()
    } else {
        &raw mut id
    };
    let r = h.openQueue(processor, size, blocks, alignment, config(3), out);
    if r == kResultOk && !out.is_null() {
        QUEUE.store(id, Ordering::SeqCst);
    }
    let written = if out.is_null() || id == INVALID {
        -1
    } else {
        i64::from(id)
    };
    Some((r, written))
}

/// `openQueue` from inside a component call (`setupProcessing`, `setActive`): the answer is recorded.
pub(crate) unsafe fn open_inside() {
    let (r, id) = open().unwrap_or((dx_call::NO_HANDLER, -1));
    push(
        kind::DX_CALL,
        i64::from(dx_call::OPEN),
        i64::from(r),
        id,
        1.0,
        0.0,
    );
}

/// `closeQueue` of the last queue, from inside `setActive(false)`.
pub(crate) unsafe fn close_inside() {
    let r = close_queue(None);
    push(
        kind::DX_CALL,
        i64::from(dx_call::CLOSE),
        i64::from(r),
        -1,
        1.0,
        0.0,
    );
}

unsafe fn close_queue(id: Option<u32>) -> tresult {
    let Some(h) = handler() else {
        return dx_call::NO_HANDLER;
    };
    let last = QUEUE.load(Ordering::SeqCst);
    let id = if fault(dx_fault::CLOSE_UNKNOWN_QUEUE) {
        last.wrapping_add(50)
    } else {
        id.unwrap_or(last)
    };
    let r = h.closeQueue(id);
    if r == kResultOk && id == last {
        QUEUE.store(INVALID, Ordering::SeqCst);
    }
    r
}

/// Fills a block with the pattern of sequence number `seq`.
unsafe fn fill(block: &DataExchangeBlock, seq: u64) {
    if block.data.is_null() {
        return;
    }
    let bytes = std::slice::from_raw_parts_mut(block.data.cast::<u8>(), block.size as usize);
    for (j, byte) in bytes.iter_mut().enumerate() {
        *byte = j as u8;
    }
    let head = seq.to_le_bytes();
    let n = bytes.len().min(8);
    bytes[..n].copy_from_slice(&head[..n]);
}

/// Whether a block holds the pattern; and its sequence number.
unsafe fn check(block: &DataExchangeBlock) -> (bool, u64) {
    if block.data.is_null() {
        return (false, 0);
    }
    let bytes = std::slice::from_raw_parts(block.data.cast::<u8>(), block.size as usize);
    let mut head = [0u8; 8];
    let n = bytes.len().min(8);
    head[..n].copy_from_slice(&bytes[..n]);
    let ok = bytes.iter().enumerate().skip(8).all(|(j, b)| *b == j as u8);
    (ok, u64::from_le_bytes(head))
}

/// What `process` does with the exchange, on the audio thread: lock, fill and free `per_process` blocks as
/// the script says. Each lock makes a [`kind::DX_LOCK`] record.
pub(crate) unsafe fn on_process() {
    let send = ext(dx_ext::PROCESS_SEND);
    let discard = ext(dx_ext::PROCESS_DISCARD);
    let hold = ext(dx_ext::PROCESS_HOLD);
    if !(send || discard || hold) {
        return;
    }
    let Some(h) = handler() else {
        return;
    };
    let queue = QUEUE.load(Ordering::SeqCst);
    let lock_queue = if fault(dx_fault::LOCK_UNKNOWN_QUEUE) {
        queue.wrapping_add(50)
    } else {
        queue
    };
    for _ in 0..config(4) {
        let mut block = DataExchangeBlock {
            data: std::ptr::null_mut(),
            size: 0,
            blockID: INVALID,
        };
        let target = if fault(dx_fault::LOCK_NULL_BLOCK) {
            std::ptr::null_mut()
        } else {
            &raw mut block
        };
        let locked = h.lockBlock(lock_queue, target);
        let (mut freed, mut again) = (-1, -1);
        let seq = BLOCK_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        if locked == kResultOk && !hold {
            fill(&block, seq);
            let free_queue = if fault(dx_fault::FREE_UNKNOWN_QUEUE) {
                queue.wrapping_add(50)
            } else {
                queue
            };
            if fault(dx_fault::FREE_UNKNOWN_BLOCK) {
                again = h.freeBlock(free_queue, 9999, 1);
            }
            freed = h.freeBlock(free_queue, block.blockID, TBool::from(send));
            if fault(dx_fault::FREE_TWICE) {
                again = h.freeBlock(free_queue, block.blockID, TBool::from(send));
            }
        }
        if fault(dx_fault::FREE_NOT_LOCKED) {
            again = h.freeBlock(queue, 0, 1);
        }
        push_rt(
            kind::DX_LOCK,
            i64::from(locked),
            if locked == kResultOk {
                i64::from(block.blockID)
            } else {
                -1
            },
            i64::from(freed),
            seq as f64,
            f64::from(again),
        );
    }
}

/// `tutti_test_dx_call`: the plugin calls the host from the calling thread.
pub(crate) unsafe fn call(kind_: u32, a: i64, out_rec: *mut Record) -> i32 {
    let (r, c, x): (i32, i64, f64) = match kind_ {
        dx_call::OPEN => match open() {
            Some((r, id)) => (r, id, 0.0),
            None => (dx_call::NO_HANDLER, -1, 0.0),
        },
        dx_call::CLOSE => {
            let id = u32::try_from(a).ok();
            (close_queue(id), a, 0.0)
        }
        dx_call::LOCK_AND_SEND | dx_call::LOCK => match handler() {
            None => (dx_call::NO_HANDLER, -1, 0.0),
            Some(h) => {
                let queue = QUEUE.load(Ordering::SeqCst);
                let mut block = DataExchangeBlock {
                    data: std::ptr::null_mut(),
                    size: 0,
                    blockID: INVALID,
                };
                let locked = h.lockBlock(queue, &raw mut block);
                let mut freed = -1;
                if locked == kResultOk && kind_ == dx_call::LOCK_AND_SEND {
                    fill(&block, BLOCK_SEQ.fetch_add(1, Ordering::Relaxed) + 1);
                    freed = h.freeBlock(queue, block.blockID, 1);
                }
                (locked, i64::from(block.blockID), f64::from(freed))
            }
        },
        dx_call::FREE => match handler() {
            None => (dx_call::NO_HANDLER, -1, 0.0),
            Some(h) => (
                h.freeBlock(QUEUE.load(Ordering::SeqCst), a as u32, 1),
                a,
                0.0,
            ),
        },
        dx_call::SEND_FALLBACK => send_fallback(a),
        dx_call::FORGET => {
            QUEUE.store(INVALID, Ordering::SeqCst);
            (kResultOk, 0, 0.0)
        }
        _ => (dx_call::BAD_KIND, 0, 0.0),
    };
    let record = make(kind::DX_CALL, i64::from(kind_), i64::from(r), c, x, 0.0);
    push_record(record);
    if !out_rec.is_null() {
        out_rec.write(record);
    }
    r
}

/// The SDK helper's fallback message: `DataExchange` with `UserContextID` (int) and `Data` (binary).
unsafe fn send_fallback(peer: i64) -> (i32, i64, f64) {
    let Some(host) = host_get() else {
        return (dx_call::NO_HANDLER, 0, 0.0);
    };
    let Some(app) = host.cast::<IHostApplication>() else {
        return (kNoInterface, 0, 0.0);
    };
    let mut cid = bytes_tuid(IMessage::IID);
    let mut iid = cid;
    let mut obj: *mut c_void = std::ptr::null_mut();
    let created = app.createInstance(&mut cid, &mut iid, &mut obj);
    let Some(msg) = ComPtr::<IMessage>::from_raw(obj as *mut IMessage) else {
        return (created, i64::from(created), 0.0);
    };
    msg.setMessageID(c"DataExchange".as_ptr());
    let size = config(0) as usize;
    let mut data = vec![0u8; size];
    let block = DataExchangeBlock {
        data: data.as_mut_ptr().cast(),
        size: size as u32,
        blockID: 0,
    };
    fill(&block, BLOCK_SEQ.fetch_add(1, Ordering::Relaxed) + 1);
    if let Some(attrs) = ComRef::from_raw(msg.getAttributes()) {
        attrs.setInt(c"UserContextID".as_ptr(), i64::from(config(3)));
        attrs.setBinary(c"Data".as_ptr(), data.as_ptr().cast(), size as u32);
    }
    let Some(p) = peer_get(peer) else {
        return (dx_call::BAD_KIND, i64::from(created), 0.0);
    };
    (p.notify(msg.as_ptr()), i64::from(created), 0.0)
}

/// What a `DataExchange` message a plugin half received holds: a [`kind::DX_MESSAGE`] record (`a` the user
/// context, `b` the byte count, `c` the sequence number, `x` 1.0 if the pattern is intact).
pub(crate) unsafe fn on_message(message: &ComRef<'_, IMessage>) {
    let Some(attrs) = ComRef::from_raw(message.getAttributes()) else {
        return;
    };
    let mut context = 0i64;
    let got_context = attrs.getInt(c"UserContextID".as_ptr(), &mut context);
    let mut data: *const c_void = std::ptr::null();
    let mut size = 0u32;
    let got_data = attrs.getBinary(c"Data".as_ptr(), &mut data, &mut size);
    let (ok, seq) = if got_data == kResultOk {
        check(&DataExchangeBlock {
            data: data.cast_mut(),
            size,
            blockID: 0,
        })
    } else {
        (false, 0)
    };
    push(
        kind::DX_MESSAGE,
        context,
        i64::from(size),
        seq as i64,
        f64::from(u8::from(ok && got_context == kResultOk)),
        0.0,
    );
}

/// The receiver half, called by the host on the component that is its own controller.
pub(crate) unsafe fn on_queue_opened(role: u32, context: u32, size: u32, background: *mut TBool) {
    OPENED_SIZE.store(size, Ordering::SeqCst);
    let want = ext(dx_ext::BACKGROUND);
    if !background.is_null() {
        *background = TBool::from(want);
    }
    push(
        kind::DX_OPENED,
        i64::from(context),
        i64::from(size),
        i64::from(want),
        f64::from(role),
        0.0,
    );
}

pub(crate) unsafe fn on_queue_closed(role: u32, context: u32) {
    push(
        kind::DX_CLOSED,
        i64::from(context),
        0,
        0,
        f64::from(role),
        0.0,
    );
}

pub(crate) unsafe fn on_blocks(
    context: u32,
    count: u32,
    blocks: *mut DataExchangeBlock,
    background: TBool,
) {
    let slice: &[DataExchangeBlock] = if blocks.is_null() {
        &[]
    } else {
        std::slice::from_raw_parts(blocks, count as usize)
    };
    let (mut first, mut last) = (0u64, 0u64);
    for (i, block) in slice.iter().enumerate() {
        let (ok, seq) = check(block);
        if i == 0 {
            first = seq;
        }
        last = seq;
        push(
            kind::DX_BLOCK,
            i64::from(block.blockID),
            i64::from(block.size),
            seq as i64,
            f64::from(u8::from(ok)),
            f64::from((block.data as usize).trailing_zeros()),
        );
    }
    push(
        kind::DX_BLOCKS,
        i64::from(context),
        i64::from(count),
        i64::from(background),
        first as f64,
        last as f64,
    );
    if ext(dx_ext::CLOSE_IN_RECEIVER) {
        let r = close_queue(None);
        push(
            kind::DX_CALL,
            i64::from(dx_call::CLOSE),
            i64::from(r),
            -1,
            2.0,
            0.0,
        );
    }
}

impl IDataExchangeReceiverTrait for crate::component::Comp {
    unsafe fn queueOpened(
        &self,
        user_context_id: u32,
        block_size: u32,
        dispatch_on_background: *mut TBool,
    ) {
        on_queue_opened(
            self.info.role,
            user_context_id,
            block_size,
            dispatch_on_background,
        );
    }

    unsafe fn queueClosed(&self, user_context_id: u32) {
        on_queue_closed(self.info.role, user_context_id);
    }

    unsafe fn onDataExchangeBlocksReceived(
        &self,
        user_context_id: u32,
        num_blocks: u32,
        blocks: *mut DataExchangeBlock,
        on_background_thread: TBool,
    ) {
        on_blocks(user_context_id, num_blocks, blocks, on_background_thread);
    }
}

/// The gain effect's controller under [`dx_ext::RECEIVER_ON_GAIN_CONTROLLER`]: an edit controller with the
/// connection point and the receiver, and nothing else.
pub(crate) struct RecvCtrl {
    pub(crate) info: crate::object::Info,
}

impl RecvCtrl {
    pub(crate) fn new() -> Self {
        Self {
            info: crate::object::Info::new(crate::record::role::CONTROLLER),
        }
    }
}

impl Drop for RecvCtrl {
    fn drop(&mut self) {
        self.info.destroyed();
    }
}

impl tutti_vst3_sys::Class for RecvCtrl {
    type Interfaces = (
        tutti_vst3_sys::Steinberg::Vst::IEditController,
        tutti_vst3_sys::Steinberg::Vst::IConnectionPoint,
        tutti_vst3_sys::Steinberg::Vst::IDataExchangeReceiver,
    );
}

impl crate::com::Obj for RecvCtrl {}

/// Whether the gain controller the factory makes is the receiving one.
pub(crate) fn controller_receives() -> bool {
    ext(dx_ext::RECEIVER_ON_GAIN_CONTROLLER)
}

impl tutti_vst3_sys::Steinberg::IPluginBaseTrait for RecvCtrl {
    unsafe fn initialize(&self, context: *mut tutti_vst3_sys::Steinberg::FUnknown) -> tresult {
        crate::controller::on_initialize(&self.info, context, 2)
    }
    unsafe fn terminate(&self) -> tresult {
        crate::controller::on_terminate(&self.info)
    }
}

crate::controller::edit_controller!(RecvCtrl);

impl IConnectionPointTrait for RecvCtrl {
    unsafe fn connect(
        &self,
        other: *mut tutti_vst3_sys::Steinberg::Vst::IConnectionPoint,
    ) -> tresult {
        crate::conn::connect(&self.info, other)
    }
    unsafe fn disconnect(
        &self,
        other: *mut tutti_vst3_sys::Steinberg::Vst::IConnectionPoint,
    ) -> tresult {
        crate::conn::disconnect(&self.info, other)
    }
    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        crate::conn::notify(&self.info, message)
    }
}

impl IDataExchangeReceiverTrait for RecvCtrl {
    unsafe fn queueOpened(
        &self,
        user_context_id: u32,
        block_size: u32,
        dispatch_on_background: *mut TBool,
    ) {
        on_queue_opened(
            crate::record::role::CONTROLLER,
            user_context_id,
            block_size,
            dispatch_on_background,
        );
    }

    unsafe fn queueClosed(&self, user_context_id: u32) {
        on_queue_closed(crate::record::role::CONTROLLER, user_context_id);
    }

    unsafe fn onDataExchangeBlocksReceived(
        &self,
        user_context_id: u32,
        num_blocks: u32,
        blocks: *mut DataExchangeBlock,
        on_background_thread: TBool,
    ) {
        on_blocks(user_context_id, num_blocks, blocks, on_background_thread);
    }
}
