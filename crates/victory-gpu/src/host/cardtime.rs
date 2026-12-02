//! The card's own time per frame by what it ran, in any build
//! (`VICTORY_CARD_TIMES=1`; off unless asked for).
//!
//! The frame line's "on the GPU" and the card's clock are waits and how
//! long the queue held something: 100 ms and more of a frame outside on an
//! RTX 3050 6 GB (run G, 2026-12-01) with nothing to say whether the
//! title's lists, the preludes ahead of them (uploads, twins' copies) or
//! the compare of copies in the card's memory took it. Per-command times
//! exist only in diagnostics builds and send every list on its own
//! (`VICTORY_GPU_TIMING`).
//!
//! Here a list made ahead, one timestamp and its way into memory the PC
//! reads (as `stamps` has them for the timeline), goes ahead of every
//! submission, wherever the kind of its lists changes, and behind it. The
//! ticks between two that follow each other are the time of the kind
//! between them; between one submission's last and the next one's first,
//! the card ran lists that are not a submission's (card steps of ours sent
//! on their own, fetches, tiles) or nothing. A title list's time holds the
//! fills and copies of ours recorded into it.
//!
//! With `VICTORY_CARD_TIMES=2` every title list has a mark ahead of it, and
//! its time is also added up by what the list first draws into
//! ([`pass`], noted by `crate::draw`'s `set_targets`): the size of the
//! first target and how many colour targets go with it. The ten that took
//! the card longest are a second line. A list that sets no targets is told
//! by what of the title's it holds instead ([`no_targets`]): dispatches,
//! copies, both or neither.
//!
//! Cost: the lists made once ([`MOST`] of them on one allocator), and some
//! lists more in each call to the queue (three for a submission of one
//! run with a prelude).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::Interface;

use super::*;

/// Timestamps in the air at most; a submission that would need more goes
/// unmarked.
const MOST: usize = 4096;

/// What follows a mark: a title's list, a prelude, the compare of copies in
/// the card's memory, or nothing of this submission (its end).
pub(super) const TITLE: u8 = 0;
pub(super) const PRELUDE: u8 = 1;
pub(super) const CHECK: u8 = 2;
const END: u8 = 3;

struct Marks {
    lists: Vec<ID3D12CommandList>,
    /// The mapping of what they write, a tick count each.
    back: usize,
    _kept: (ID3D12CommandAllocator, ID3D12QueryHeap, ID3D12Resource),
    frequency: u64,
}

// SAFETY: free-threaded objects, and a mapping read and zeroed under `AIR`.
unsafe impl Send for Marks {}
// SAFETY: as above.
unsafe impl Sync for Marks {}

static MARKS: OnceLock<Option<Marks>> = OnceLock::new();

/// A mark sent: its place, the kind that follows it, when it was placed
/// (milliseconds), and whether what ran before it is unknown (a submission
/// went unmarked).
type Mark = (usize, u8, u64, bool, u64);

/// What a title list first draws into, in one word for [`by_pass`]: the
/// first target's width and height, the colour targets, whether there is
/// depth; never 0, which is a list that set no targets.
pub(crate) fn pass(width: u64, height: u64, colours: usize, depth: bool) -> u64 {
    1 << 63 | u64::from(depth) << 40 | (colours as u64 & 0xff) << 32 | (width & 0xffff) << 16 | height & 0xffff
}

/// A title list that set no targets, by what of the title's it holds:
/// dispatches (1), copies (2), both or neither. With neither, what the card
/// ran in it is ours alone (fills and copies recorded into it) or nothing.
pub(crate) fn no_targets(dispatches: u64, copies: u64) -> u64 {
    NO_TARGETS[0].fetch_add(dispatches, Ordering::Relaxed);
    NO_TARGETS[1].fetch_add(copies, Ordering::Relaxed);
    u64::from(dispatches != 0) | u64::from(copies != 0) << 1
}

/// The title's dispatches and copies in lists without targets
/// ([`no_targets`]), since the last frame-rate line.
static NO_TARGETS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn pass_text(pass: u64) -> String {
    match pass {
        0 => return "no targets and nothing of the title's but state (what ran is ours, or nothing)".to_owned(),
        1 => return "no targets, the title's dispatches".to_owned(),
        2 => return "no targets, the title's copies".to_owned(),
        3 => return "no targets, the title's dispatches and copies".to_owned(),
        _ => {}
    }
    let (width, height, colours) = (pass >> 16 & 0xffff, pass & 0xffff, pass >> 32 & 0xff);
    match (colours, pass >> 40 & 1 != 0) {
        (0, _) => format!("{width}x{height} depth only"),
        (n, true) => format!("{width}x{height} {n} colour + depth"),
        (n, false) => format!("{width}x{height} {n} colour"),
    }
}

/// With `VICTORY_CARD_TIMES=2`: ticks and lists by [`pass`], since the last
/// frame-rate line.
static BY_PASS: Mutex<Vec<(u64, u64, u64)>> = Mutex::new(Vec::new());

fn by_pass(sums: &mut Vec<(u64, u64, u64)>, pass: u64, ticks: u64) {
    match sums.iter_mut().find(|(of, ..)| *of == pass) {
        Some(sum) => {
            sum.1 += ticks;
            sum.2 += 1;
        }
        None => sums.push((pass, ticks, 1)),
    }
}

/// The marks not read yet, in the order they run; the next place; the last
/// mark read (ticks, kind, pass); whether a submission went unmarked since.
struct Air {
    marks: VecDeque<Mark>,
    next: usize,
    last: Option<(u64, u8, u64)>,
    broken: bool,
}

static AIR: Mutex<Air> = Mutex::new(Air { marks: VecDeque::new(), next: 0, last: None, broken: false });

/// Ticks by kind (title, prelude, compare, between submissions), marks
/// read, and submissions unmarked, since the last frame-rate line.
static SUMS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_CARD_TIMES"))
}

/// Whether every title list is marked and timed by what it draws into
/// (`VICTORY_CARD_TIMES=2`).
pub(crate) fn passes() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_CARD_TIMES").is_ok_and(|v| v.trim() == "2"))
}

fn marks(host: &Host) -> Option<&'static Marks> {
    MARKS
        .get_or_init(|| match host.make_marks() {
            Ok(marks) => Some(marks),
            Err(e) => {
                tracing::warn!(error = %e, "the card's times by kind are not taken (VICTORY_CARD_TIMES)");
                None
            }
        })
        .as_ref()
}

/// Where marks go among lists of these kinds: before the first, before
/// each whose kind differs from the one ahead of it, and behind the last.
/// With `each`, before every title list too. As (place among the lists,
/// kind that follows).
fn places(kinds: &[u8], each: bool) -> Vec<(usize, u8)> {
    let mut out = Vec::new();
    for (i, &kind) in kinds.iter().enumerate() {
        if i == 0 || kinds[i - 1] != kind || (each && kind == TITLE) {
            out.push((i, kind));
        }
    }
    if !kinds.is_empty() {
        out.push((kinds.len(), END));
    }
    out
}

/// Puts the marks among a submission's `lists` (of `kinds`, one each), and
/// moves `firsts`, where each run's lists start, with them; `passes` has
/// each list's [`pass`]. Under the submission lock, so the marks are in the
/// order the card runs them.
pub(super) fn mark(
    host: &Host,
    lists: &mut Vec<Option<ID3D12CommandList>>,
    kinds: &[u8],
    passes: &[u64],
    firsts: &mut [usize],
) {
    if !on() || kinds.len() != lists.len() || passes.len() != lists.len() {
        return;
    }
    let Some(marks) = marks(host) else {
        return;
    };
    let mut air = AIR.lock().unwrap_or_else(|e| e.into_inner());
    read(marks, &mut air);
    let places = places(kinds, self::passes());
    if air.marks.len() + places.len() > MOST {
        air.broken = true;
        SUMS[5].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let now = coarse_ms();
    let mut with = Vec::with_capacity(lists.len() + places.len());
    let mut moved = vec![0; lists.len() + 1];
    let mut places = places.into_iter().peekable();
    for i in 0..=lists.len() {
        moved[i] = with.len();
        if let Some(&(_, kind)) = places.peek().filter(|(at, _)| *at == i) {
            places.next();
            let at = air.next;
            air.next = (at + 1) % MOST;
            let broken = std::mem::take(&mut air.broken);
            let pass = passes.get(i).copied().unwrap_or(0);
            air.marks.push_back((at, kind, now, broken, pass));
            with.push(Some(marks.lists[at].clone()));
        }
        if i < lists.len() {
            with.push(lists[i].take());
        }
    }
    for first in firsts.iter_mut() {
        *first = moved[(*first).min(lists.len())];
    }
    *lists = with;
}

/// Reads the marks the card has written, in order, and adds the ticks
/// between each two to the kind between them. A mark the card has not
/// written five seconds after it was placed was never run (its submission
/// was dropped): what is around it is not counted.
fn read(marks: &Marks, air: &mut Air) {
    let now = coarse_ms();
    while let Some(&(at, kind, placed, broken, pass)) = air.marks.front() {
        let slot = (marks.back + 8 * at) as *mut u64;
        // SAFETY: the mapping holds `MOST` tick counts; only the card writes
        // this one, once, and it is read whole.
        let ticks = unsafe { slot.read_volatile() };
        if ticks == 0 {
            if now < placed.saturating_add(5_000) {
                break;
            }
            air.marks.pop_front();
            air.last = None;
            continue;
        }
        // SAFETY: as above; the card has written it and does not again
        // before its place is taken anew.
        unsafe { slot.write_volatile(0) };
        air.marks.pop_front();
        if let Some((before, was, of)) = air.last.filter(|_| !broken) {
            let took = ticks.saturating_sub(before);
            SUMS[usize::from(was)].fetch_add(took, Ordering::Relaxed);
            if was == TITLE && passes() {
                by_pass(&mut BY_PASS.lock().unwrap_or_else(|e| e.into_inner()), of, took);
            }
        }
        SUMS[4].fetch_add(1, Ordering::Relaxed);
        air.last = Some((ticks, kind, pass));
    }
}

/// With the frame rate.
pub(super) fn line(frames: f64) {
    if !on() {
        return;
    }
    let Some(Some(marks)) = MARKS.get() else {
        return;
    };
    read(marks, &mut AIR.lock().unwrap_or_else(|e| e.into_inner()));
    let sums = [0, 1, 2, 3, 4, 5].map(|i| SUMS[i].swap(0, Ordering::Relaxed));
    let ms = |ticks: u64| ticks as f64 * 1e3 / marks.frequency as f64 / frames;
    tracing::info!(
        "the card's time per frame by what it ran (VICTORY_CARD_TIMES=1): {:.1} ms in the title's lists (the fills and copies of ours \
         recorded into them too), {:.1} in preludes (uploads, twins' copies), {:.1} comparing copies in the card's memory, {:.1} \
         between submissions (lists of ours sent on their own, or nothing); {:.0} marks read a frame, {} submissions unmarked",
        ms(sums[0]),
        ms(sums[1]),
        ms(sums[2]),
        ms(sums[3]),
        sums[4] as f64 / frames,
        sums[5],
    );
    if !passes() {
        return;
    }
    let mut by = std::mem::take(&mut *BY_PASS.lock().unwrap_or_else(|e| e.into_inner()));
    by.sort_unstable_by_key(|&(_, ticks, _)| std::cmp::Reverse(ticks));
    let most: Vec<String> = by
        .iter()
        .take(10)
        .map(|&(pass, ticks, lists)| format!("{:.1} ms in {:.1} lists into {}", ms(ticks), lists as f64 / frames, pass_text(pass)))
        .collect();
    tracing::info!(
        "the card's time per frame in the title's lists by what each first draws into (VICTORY_CARD_TIMES=2; a list may go on \
         to other targets): {}; {} kinds in all; in the lists without targets {:.0} dispatches and {:.0} copies of the title's a frame \
         (as submitted, the times as the card ran them)",
        most.join(", "),
        by.len(),
        NO_TARGETS[0].swap(0, Ordering::Relaxed) as f64 / frames,
        NO_TARGETS[1].swap(0, Ordering::Relaxed) as f64 / frames,
    );
}

impl Host {
    fn make_marks(&self) -> windows::core::Result<Marks> {
        let Some((buffer, back)) = self.shared_buffer_now(8 * MOST as u64) else {
            return Err(windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY));
        };
        // SAFETY: plain object creation; a fresh mapping of that size.
        unsafe {
            std::ptr::write_bytes(back, 0, 8 * MOST);
            let mut heap: Option<ID3D12QueryHeap> = None;
            self.device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: MOST as u32, NodeMask: 0 },
                &mut heap,
            )?;
            let heap = heap.ok_or_else(windows::core::Error::empty)?;
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let mut lists = Vec::with_capacity(MOST);
            for at in 0..MOST as u32 {
                let list: ID3D12GraphicsCommandList =
                    self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, at);
                list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, at, 1, &buffer, u64::from(at) * 8);
                list.Close()?;
                lists.push(list.cast()?);
            }
            let frequency = self.queue.GetTimestampFrequency()?.max(1);
            tracing::info!(marks = MOST, frequency, "the card's times by kind are taken (VICTORY_CARD_TIMES=1)");
            Ok(Marks { lists, back: back as usize, _kept: (allocator, heap, buffer), frequency })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mark ahead of each change of kind and one behind the last list.
    #[test]
    fn marks_stand_where_the_kind_changes() {
        assert_eq!(places(&[], false), []);
        assert_eq!(places(&[TITLE], false), [(0, TITLE), (1, END)]);
        assert_eq!(
            places(&[PRELUDE, TITLE, TITLE, PRELUDE, TITLE, CHECK], false),
            [(0, PRELUDE), (1, TITLE), (3, PRELUDE), (4, TITLE), (5, CHECK), (6, END)]
        );
    }

    /// With `VICTORY_CARD_TIMES=2` every title list has its own mark, and
    /// its time goes to what it first draws into.
    #[test]
    fn each_title_list_is_marked_and_summed_by_its_pass() {
        assert_eq!(
            places(&[PRELUDE, TITLE, TITLE, CHECK, CHECK], true),
            [(0, PRELUDE), (1, TITLE), (2, TITLE), (3, CHECK), (5, END)]
        );
        let (shadows, scene) = (pass(2048, 2048, 0, true), pass(960, 540, 4, true));
        assert!(shadows != 0 && shadows != scene && scene != pass(960, 540, 4, false));
        assert_eq!(pass_text(shadows), "2048x2048 depth only");
        assert_eq!(pass_text(scene), "960x540 4 colour + depth");
        assert_eq!(pass_text(pass(1920, 1080, 1, false)), "1920x1080 1 colour");
        assert!(pass_text(0).starts_with("no targets and nothing of the title's"));
        assert_eq!(no_targets(3, 0), 1);
        assert_eq!(no_targets(0, 2), 2);
        assert_eq!(no_targets(1, 1), 3);
        assert_eq!(no_targets(0, 0), 0);
        assert_eq!(pass_text(3), "no targets, the title's dispatches and copies");
        let mut sums = Vec::new();
        by_pass(&mut sums, shadows, 5);
        by_pass(&mut sums, scene, 7);
        by_pass(&mut sums, shadows, 1);
        assert_eq!(sums, [(shadows, 6, 2), (scene, 7, 1)]);
    }
}
