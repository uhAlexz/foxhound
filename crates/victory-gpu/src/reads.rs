//! Which view-heap slots shaders read (`VICTORY_READ_TRACKING=1`, off by
//! default). Translated pixel and compute shaders store 1 at the dword of
//! each heap slot they take a view from (`victory_shader::emit::SLOT_READS`),
//! in a buffer in the card's memory. Once a second the host copies it into
//! the PC's memory and clears it, on a queue of its own, and notes the
//! sample in which each slot was last read.
//!
//! Without it, textures picked by index are all alike to the host: a slot
//! keeps its texture on the card whether anything shows it or not (the
//! heap's `kept`), and with the card full the textures of what is on screen
//! wait behind them (Neel's runs of 30 Nov: 8,000 to 18,000 idle textures
//! held so, the card over its budget). A read between the copy and the
//! clear is missed: a slot counts as unread only after [`UNREAD`] samples
//! without one.
//!
//! Samples are counted for this only while the title draws its world: one
//! in which far fewer slots were read than usual (a map or a menu open, a
//! loading screen) ages no slot ([`CLOCK`]). And a slot held back as unread
//! leaves the texture queue until a shader reads it again ([`park`]). (Run
//! of 1 Dec, the first with tracking at work: two samples of 61 and 65
//! slots read among ones of 4,000 to 11,000 were followed by 300,000
//! textures made null, and the queue held 80,000 due slots looked at again
//! and again, the oldest new texture 2,360 frames late.)

use std::sync::Mutex;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering::Relaxed};

use victory_shader::emit::SLOT_STRIDES_COUNT as SLOTS;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

const BYTES: u64 = SLOTS as u64 * 4;

/// Samples without a read after which a slot's texture may give up its
/// room on a full card.
pub(crate) const UNREAD: u64 = 3;

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_READ_TRACKING").is_some_and(|v| v == "1"))
}

/// For the memory line: samples taken, slots read in the last one, and
/// since the start the slots made null for want of reads while the card
/// was full and those left waiting so.
pub(crate) static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The samples that age slots: those in which the title drew its world.
static CLOCK: AtomicU64 = AtomicU64::new(0);

/// The slots read in a sample lately, 16 times over (a running mean).
static USUAL: AtomicU64 = AtomicU64::new(0);

/// Whether a sample with `read` slots read ages the slots: not one with
/// under a quarter of the `usual` (16 times over) reads. Returns the new
/// `usual` with it; a quiet sample lowers that by a 32nd only, so a menu
/// does not become the usual, and a place with a fifth of the reads of the
/// one before does within a quarter of a minute.
fn ages(read: u64, usual: u64) -> (bool, u64) {
    if usual == 0 {
        return (true, read * 16);
    }
    if read * 64 < usual {
        return (false, usual - usual / 32);
    }
    (true, usual - usual / 16 + read)
}

/// The slots held back as unread ([`park`]), each with its heap.
static PARKED: Mutex<Vec<(u64, u32)>> = Mutex::new(Vec::new());

/// Slot `slot` of the host heap `heap` was held back as unread and left the
/// texture queue: [`read_again`] hands it back once a shader reads it.
pub(crate) fn park(heap: u64, slot: u32) {
    PARKED.lock().unwrap_or_else(|e| e.into_inner()).push((heap, slot));
}

/// The parked slots of the host heap `heap` a shader read since: taken out
/// of the parked ones, for that heap's texture queue to hold as due again.
/// Those of other heaps stay parked for their own.
pub(crate) fn read_again(heap: u64) -> Vec<u32> {
    let mut parked = PARKED.lock().unwrap_or_else(|e| e.into_inner());
    if parked.is_empty() {
        return Vec::new();
    }
    parked.sort_unstable();
    parked.dedup();
    read_of(&mut parked, heap, |slot| unread_samples(slot).is_none_or(|n| n < UNREAD))
}

/// The host heap `heap` is gone: its parked slots with it.
pub(crate) fn heap_gone(heap: u64) {
    PARKED.lock().unwrap_or_else(|e| e.into_inner()).retain(|&(of, _)| of != heap);
}

/// Takes out of `parked` the slots of `heap` that `read` says were read.
fn read_of(parked: &mut Vec<(u64, u32)>, heap: u64, read: impl Fn(u32) -> bool) -> Vec<u32> {
    let mut again = Vec::new();
    parked.retain(|&(of, slot)| {
        let read = of == heap && read(slot);
        if read {
            again.push(slot);
        }
        !read
    });
    again
}

struct Reads {
    card: ID3D12Resource,
    back: ID3D12Resource,
    seen: *const u32,
    zeros: ID3D12Resource,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    value: u64,
}

// SAFETY: D3D12 objects are free-threaded; `seen` is a persistent mapping
// read under the mutex.
unsafe impl Send for Reads {}

/// `None`: not asked for yet; `Some(None)`: could not be made.
static READS: Mutex<Option<Option<Reads>>> = Mutex::new(None);

/// The card buffer's address once made (0: not yet).
static GPU: AtomicU64 = AtomicU64::new(0);

/// The sample in which each slot was last read (0: not since tracking began).
static LAST: std::sync::OnceLock<Box<[AtomicU16]>> = std::sync::OnceLock::new();

fn last() -> &'static [AtomicU16] {
    LAST.get_or_init(|| (0..SLOTS).map(|_| AtomicU16::new(0)).collect())
}

fn stamp(sample: u64) -> u16 {
    (sample % u64::from(u16::MAX)) as u16 + 1
}

fn make() -> Option<Reads> {
    let host = crate::host::host()?;
    let card = host.uav_buffer(BYTES)?;
    let back = host.read_back_buffer(BYTES)?;
    let (zeros, data) = host.upload_buffer(BYTES)?;
    // SAFETY: a fresh mapping of `BYTES` bytes.
    unsafe { std::ptr::write_bytes(data, 0, BYTES as usize) };
    let device = &host.device;
    let mut seen = std::ptr::null_mut();
    // SAFETY: the mapping of a read back, and plain object creation.
    let made = unsafe {
        (|| -> windows::core::Result<Reads> {
            back.Map(0, None, Some(&mut seen))?;
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                ..Default::default()
            })?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
            list.Close()?;
            let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            Ok(Reads {
                card: card.clone(),
                back: back.clone(),
                seen: seen.cast(),
                zeros: zeros.clone(),
                queue,
                allocator,
                list,
                fence,
                value: 0,
            })
        })()
    };
    match made {
        Ok(reads) => {
            crate::host::name(&reads.card, || "slots shaders read".into());
            tracing::info!("slots shaders read: noted (VICTORY_READ_TRACKING=1)");
            Some(reads)
        }
        Err(e) => {
            tracing::warn!(error = %e, "slots shaders read: no buffer, queue or list for them; their draws are dropped");
            None
        }
    }
}

/// The card address of the buffer shaders note their reads in; made at the
/// first ask. None if it could not be made.
pub(crate) fn gpu() -> Option<u64> {
    let gpu = GPU.load(Relaxed);
    if gpu != 0 {
        return Some(gpu);
    }
    let mut reads = READS.lock().unwrap_or_else(|e| e.into_inner());
    let r = reads.get_or_insert_with(make).as_ref()?;
    // SAFETY: a live buffer.
    let gpu = unsafe { r.card.GetGPUVirtualAddress() };
    GPU.store(gpu, Relaxed);
    Some(gpu)
}

/// Takes the last sample if its copy has run, and asks for the next. Once a
/// second (the host's sweep).
pub(crate) fn tick() {
    if !on() {
        return;
    }
    let mut reads = READS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Some(r)) = reads.as_mut() else {
        return;
    };
    // SAFETY: the fence and the read back are live; the copy into it has
    // run when the fence says so; the list is not executing then.
    unsafe {
        if r.value > 0 {
            if r.fence.GetCompletedValue() < r.value {
                return;
            }
            let seen = std::slice::from_raw_parts(r.seen, SLOTS as usize);
            COUNTS[0].fetch_add(1, Relaxed);
            let read = seen.iter().filter(|&&s| s != 0).count() as u64;
            let (ages, usual) = ages(read, USUAL.load(Relaxed));
            USUAL.store(usual, Relaxed);
            let now = stamp(if ages { CLOCK.fetch_add(1, Relaxed) + 1 } else { CLOCK.load(Relaxed) });
            let last = last();
            for (at, &s) in seen.iter().enumerate() {
                if s != 0 {
                    last[at].store(now, Relaxed);
                }
            }
            COUNTS[1].store(read, Relaxed);
        }
        if r.allocator.Reset().is_err() || r.list.Reset(&r.allocator, None).is_err() {
            return;
        }
        let l = &r.list;
        let card = &r.card;
        l.ResourceBarrier(&[crate::host::transition(card, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        l.CopyBufferRegion(&r.back, 0, card, 0, BYTES);
        l.ResourceBarrier(&[crate::host::transition(card, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
        l.CopyBufferRegion(card, 0, &r.zeros, 0, BYTES);
        l.ResourceBarrier(&[crate::host::transition(card, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)]);
        if l.Close().is_err() {
            return;
        }
        let Ok(list) = l.cast::<ID3D12CommandList>() else {
            return;
        };
        r.queue.ExecuteCommandLists(&[Some(list)]);
        r.value += 1;
        let _ = r.queue.Signal(&r.fence, r.value);
    }
}

/// Samples that age slots ([`CLOCK`]) since a shader last read heap slot
/// `slot` (all of them if none did). None while tracking is off or has
/// fewer than [`UNREAD`] + 1 of them.
pub(crate) fn unread_samples(slot: u32) -> Option<u64> {
    if !on() {
        return None;
    }
    let sample = CLOCK.load(Relaxed);
    if sample <= UNREAD {
        return None;
    }
    let last = last().get(slot as usize)?.load(Relaxed);
    Some(if last == 0 {
        sample
    } else {
        u64::from(stamp(sample).wrapping_sub(last))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_with_few_reads_ages_no_slot() {
        let (aged, usual) = ages(8000, 0);
        assert!(aged && usual == 8000 * 16);
        // A menu: 61 slots read against 8,000.
        assert_eq!(ages(61, usual), (false, usual - usual / 32));
        // A place that stays at a fifth of the reads becomes the usual.
        let mut settling = usual;
        let quiet = (0..16).take_while(|_| {
            let (aged, next) = ages(1600, settling);
            settling = next;
            !aged
        });
        assert!((1..16).contains(&quiet.count()));
        // A quieter place still counts, and moves the usual.
        let (aged, less) = ages(4000, usual);
        assert!(aged && less < usual && less > 4000 * 16);
        assert_eq!(ages(0, 0), (true, 0));
    }

    #[test]
    fn a_parked_slot_is_handed_back_to_its_own_heap_only() {
        let mut parked = vec![(1, 7), (2, 7), (1, 9)];
        assert!(read_of(&mut parked, 3, |_| true).is_empty());
        assert_eq!(read_of(&mut parked, 2, |slot| slot == 7), [7]);
        assert_eq!(parked, [(1, 7), (1, 9)]);
        assert_eq!(read_of(&mut parked, 1, |slot| slot == 9), [9]);
        assert_eq!(parked, [(1, 7)]);
    }
}
