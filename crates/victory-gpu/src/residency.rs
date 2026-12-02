//! Host-memory admission for speculative texture work and reusable upload storage.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
static PRESSURED: AtomicBool = AtomicBool::new(false);
static HEADROOM: AtomicU64 = AtomicU64::new(u64::MAX);

fn memory_status() -> Option<MEMORYSTATUSEX> {
    // SAFETY: the API initializes the fields of a correctly sized structure.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status)
}

// The texture sweep may run for seconds inside a single submitted frame.
static NEXT_COMMIT_SAMPLE: AtomicU64 = AtomicU64::new(0);
static AVAILABLE_COMMIT: AtomicU64 = AtomicU64::new(u64::MAX);
static RETRY_UPLOAD_AT: AtomicU64 = AtomicU64::new(0);
/// Memory the title asked for that Windows would not commit or map: times, bytes.
static TITLE_REFUSED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Windows would not commit or map `len` bytes the title asked for (`what`):
/// said at once, with the memory line, since the title usually faults soon after.
pub fn title_memory_refused(len: usize, what: &str) {
    let n = TITLE_REFUSED[0].fetch_add(1, Ordering::Relaxed) + 1;
    TITLE_REFUSED[1].fetch_add(len as u64, Ordering::Relaxed);
    tracing::error!(n, len, what, frame = crate::frame::current(), "the title's memory was refused");
    log_memory("the title's memory was refused", 0);
}

static BRAKED: AtomicBool = AtomicBool::new(false);
static BRAKES: AtomicU64 = AtomicU64::new(0);
static BRAKED_SINCE: AtomicU64 = AtomicU64::new(0);
static BRAKED_MS: AtomicU64 = AtomicU64::new(0);

/// When [`log_memory`] last wrote its line ([`crate::host::coarse_ms`]).
static MEMORY_LOGGED_AT: AtomicU64 = AtomicU64::new(0);

/// One line of what Windows says of the PC's and this process's memory and
/// what the layer holds of it, said `when`; at most once in `every_ms`.
/// How busy the processor was since the last [`cpu_since_last`], in % of
/// all its logical processors: our process, and every program together.
/// On a 6-core PC (12 logical) it tells a full processor from one thread
/// holding the frame.
struct Cpu {
    logical: usize,
    ours: u64,
    all: u64,
    /// Our own threads by what they do ([`crate::cores::busy_by_kind`]) and
    /// then `others` (the title's threads and the rest of the process): the
    /// time each kind ran, in percent of one logical processor (300: three
    /// of them all the time).
    threads: String,
}

fn cpu_since_last() -> Cpu {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, GetSystemTimes};
    static LAST: std::sync::Mutex<Option<[u64; 3]>> = std::sync::Mutex::new(None);
    static LAST_KINDS: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    let (mut idle, mut all_kernel, mut all_user) = (zero, zero, zero);
    // SAFETY: our own process and valid out pointers.
    unsafe {
        GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user);
        GetSystemTimes(&mut idle, &mut all_kernel, &mut all_user);
    }
    // System kernel time includes idle time; all are in 100 ns over every
    // logical processor.
    let now = [ticks(kernel) + ticks(user), ticks(idle), ticks(all_kernel) + ticks(all_user)];
    let logical = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let before = last.replace(now);
    let kinds = crate::cores::busy_by_kind();
    let kinds_before = std::mem::replace(&mut *LAST_KINDS.lock().unwrap_or_else(|e| e.into_inner()), kinds.clone());
    let Some(before) = before else {
        return Cpu { logical, ours: 0, all: 0, threads: String::new() };
    };
    let total = now[2].saturating_sub(before[2]).max(1);
    let idle = now[1].saturating_sub(before[1]);
    let process = now[0].saturating_sub(before[0]);
    Cpu {
        logical,
        ours: process * 100 / total,
        all: total.saturating_sub(idle) * 100 / total,
        threads: threads_line(&kinds, &kinds_before, process, total / logical as u64),
    }
}

/// [`Cpu::threads`]: `kinds` now and `before` (100 ns each), the whole
/// process's time between them and the time that passed on one processor.
fn threads_line(kinds: &[(String, u64)], before: &[(String, u64)], process: u64, passed: u64) -> String {
    let passed = passed.max(1);
    let mut named = 0;
    let mut out = String::new();
    for (name, used) in kinds {
        let was = before.iter().find(|(n, _)| n == name).map_or(0, |b| b.1);
        let ran = used.saturating_sub(was);
        named += ran;
        out.push_str(&format!("{name} {}, ", ran * 100 / passed));
    }
    out.push_str(&format!("others {}", process.saturating_sub(named) * 100 / passed));
    out
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// `(class, out, length, length needed out)`: an NTSTATUS.
    fn NtQuerySystemInformation(class: u32, out: *mut std::ffi::c_void, len: u32, needed: *mut u32) -> i32;
}

/// Of the whole PC since the last memory line: the pages read back from
/// disk for page faults (hard faults; 4 KiB each), the reads that took,
/// and the seconds between. `None` where Windows does not say, or says it
/// in another layout than the one known (the performance record, class 2,
/// is not a documented one): its count of free pages must be within a
/// quarter of `free`, the free RAM in bytes `GlobalMemoryStatusEx` gave.
///
/// A PC with its RAM full reads pages back from the page file while the
/// title runs: each such read holds a thread for milliseconds, and the
/// frame line's times do not say so (run G: 0.5 to 1.7 GB of 16 free,
/// 20 GB private, 6.4 of them in RAM).
fn paged_in(free: u64) -> Option<[u64; 3]> {
    static LAST: std::sync::Mutex<Option<(u32, u32, std::time::Instant)>> = std::sync::Mutex::new(None);
    // Larger than the record on any Windows (344 bytes on 10 and 11).
    // (Of 64-bit numbers: the kernel wants its alignment.)
    let mut record = [0u64; 128];
    let mut needed = 0u32;
    // SAFETY: a buffer of the length given; the kernel writes plain numbers.
    let status = unsafe { NtQuerySystemInformation(2, record.as_mut_ptr().cast(), size_of_val(&record) as u32, &mut needed) };
    if status < 0 {
        return None;
    }
    let dwords: Vec<u32> = record.iter().flat_map(|q| [*q as u32, (*q >> 32) as u32]).collect();
    let (free_pages, read, reads) = performance_fields(&dwords);
    if !plausible(free_pages, free) {
        return None;
    }
    let now = std::time::Instant::now();
    let before = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace((read, reads, now));
    let (read_before, reads_before, then) = before?;
    Some([u64::from(read.wrapping_sub(read_before)), u64::from(reads.wrapping_sub(reads_before)), now.duration_since(then).as_secs().max(1)])
}

/// The performance record's free pages, pages read for faults and the
/// reads of them: after four 64-bit counts and three 32-bit ones, the
/// dwords 11, 20 and 21.
fn performance_fields(record: &[u32]) -> (u32, u32, u32) {
    (record[11], record[20], record[21])
}

/// Whether `free_pages` of 4 KiB is within a quarter of `free` bytes (or
/// 64 MiB, for a PC with next to none free).
fn plausible(free_pages: u32, free: u64) -> bool {
    (u64::from(free_pages) << 12).abs_diff(free) <= (free / 4).max(64 * MIB)
}

/// Written for a PC that runs out (a 16 GB one): every 5 s under
/// [`tight_host_ram`] or pressure, at an allocation Windows refuses and at
/// a host GPU failure, so the log's end names what ran out.
pub(crate) fn log_memory(when: &str, every_ms: u64) {
    let now = crate::host::coarse_ms().max(1);
    let last = MEMORY_LOGGED_AT.load(Ordering::Relaxed);
    if (last != 0 && now < last.saturating_add(every_ms))
        || MEMORY_LOGGED_AT
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let Some(status) = memory_status() else { return };
    let cpu = cpu_since_last();
    let paged = paged_in(status.ullAvailPhys);
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: the API fills a correctly sized structure of plain numbers.
    let mut own: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    own.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: as above, for this process.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut own).cast(), own.cb) };
    let video = crate::host::host().and_then(|h| h.video_memory_groups());
    let [card, shared] = video.unwrap_or_default();
    let window = crate::shadow::window_ledger();
    let ahead = crate::ahead::census();
    tracing::info!(
        frame = crate::frame::current(),
        ram_total_mib = status.ullTotalPhys >> 20,
        ram_free_mib = status.ullAvailPhys >> 20,
        commit_limit_mib = status.ullTotalPageFile >> 20,
        commit_free_mib = status.ullAvailPageFile >> 20,
        address_free_gib = status.ullAvailVirtual >> 30,
        process_private_mib = own.PrivateUsage as u64 >> 20,
        process_in_ram_mib = own.WorkingSetSize as u64 >> 20,
        pc_paged_in_mib_per_s = paged.map(|[pages, _, s]| (pages << 12 >> 20) / s),
        pc_page_reads_per_s = paged.map(|[_, reads, s]| reads / s),
        process_page_faults = own.PageFaultCount,
        card_budget_mib = card[0] >> 20,
        card_used_mib = card[1] >> 20,
        shared_budget_mib = shared[0] >> 20,
        shared_used_mib = shared[1] >> 20,
        buffer_mirror_span_mib = crate::shadow::live_span_bytes() >> 20,
        texture_staging_mib = crate::texture::live_staging_bytes() >> 20,
        spare_scratch_mib = crate::host::ALIVE[4].load(Ordering::Relaxed) >> 20,
        game_filled_gpu_texture_mib = crate::resource::KINDS[1].load(Ordering::Relaxed) >> 20,
        gpu_only_left_mib = crate::shadow::GPU_ONLY_LEFT.load(Ordering::Relaxed) >> 20,
        pc_textures_live_mib = crate::resource::IN_PC_LIVE.load(Ordering::Relaxed) >> 20,
        textures_let_go_mib = crate::resource::KINDS[3].load(Ordering::Relaxed) >> 20,
        sweep_idle_held = crate::resource::SWEEP_LAST[0].load(Ordering::Relaxed),
        sweep_host_wrote = crate::resource::SWEEP_LAST[1].load(Ordering::Relaxed),
        sweep_used_lately = crate::resource::SWEEP_LAST[2].load(Ordering::Relaxed),
        sweep_let_go = crate::resource::SWEEP_LAST[3].load(Ordering::Relaxed),
        reads_samples = crate::reads::COUNTS[0].load(Ordering::Relaxed),
        reads_slots_read = crate::reads::COUNTS[1].load(Ordering::Relaxed),
        reads_unmade = crate::reads::COUNTS[2].load(Ordering::Relaxed),
        reads_waiting = crate::reads::COUNTS[3].load(Ordering::Relaxed),
        braking = BRAKED.load(Ordering::Relaxed),
        brakes = BRAKES.load(Ordering::Relaxed),
        braked_s = BRAKED_MS.load(Ordering::Relaxed) / 1000,
        title_refused = TITLE_REFUSED[0].load(Ordering::Relaxed),
        send_spare_mib = crate::host::send_spare_bytes() >> 20,
        windows = window[0],
        windows_mib = window[1] >> 20,
        windows_copied_mib = window[2] >> 20,
        windows_asked_mib = window[3] >> 20,
        windows_used_lately = crate::shadow::WINDOWS_KEPT[0].load(Ordering::Relaxed),
        windows_used_lately_mib = crate::shadow::WINDOWS_KEPT[1].load(Ordering::Relaxed) >> 20,
        windows_idle_held = crate::shadow::WINDOWS_KEPT[2].load(Ordering::Relaxed),
        windows_idle_held_mib = crate::shadow::WINDOWS_KEPT[3].load(Ordering::Relaxed) >> 20,
        windows_placed_on_pool = crate::inplace::runs()[0],
        pool_pieces_opened = crate::inplace::runs()[1],
        pool_pieces_opened_mib = crate::inplace::runs()[2] >> 20,
        pool_pieces_not_opened = crate::inplace::runs()[3],
        shared_short_sweeps = crate::shadow::SHORT[0].load(Ordering::Relaxed),
        window_buffers_refused = crate::shadow::SHORT[1].load(Ordering::Relaxed),
        windows_let_go_for_room = crate::shadow::SHORT[2].load(Ordering::Relaxed),
        windows_let_go_for_room_mib = crate::shadow::SHORT[3].load(Ordering::Relaxed) >> 20,
        windows_made_after = crate::shadow::SHORT[4].load(Ordering::Relaxed),
        placed_copies = crate::resource::PLACED_CENSUS[0].load(Ordering::Relaxed),
        placed_copies_mib = crate::resource::PLACED_CENSUS[1].load(Ordering::Relaxed) >> 20,
        overlapped_copies = crate::resource::PLACED_CENSUS[2].load(Ordering::Relaxed),
        overlapped_copies_mib = crate::resource::PLACED_CENSUS[3].load(Ordering::Relaxed) >> 20,
        overlapped_in_pc_mib = crate::resource::PLACED_CENSUS[4].load(Ordering::Relaxed) >> 20,
        superseded_let_go = crate::resource::PLACED_CENSUS[5].load(Ordering::Relaxed),
        pc_textures_back_mib = crate::resource::IN_PC_BACK[1].load(Ordering::Relaxed) >> 20,
        title_refused_mib = TITLE_REFUSED[1].load(Ordering::Relaxed) >> 20,
        host_lists = crate::host::ALIVE[0].load(Ordering::Relaxed),
        list_scratch_mib = crate::host::ALIVE[2].load(Ordering::Relaxed) >> 20,
        list_other_uploads_mib = crate::host::ALIVE[7].load(Ordering::Relaxed) >> 20,
        shared_copies_made_mib = crate::host::MADE[3].load(Ordering::Relaxed) >> 20,
        small_copies_made = crate::shadow::SMALL_MADE[0].load(Ordering::Relaxed),
        small_copies_asked_kib = crate::shadow::SMALL_MADE[1].load(Ordering::Relaxed) >> 10,
        ahead_in_store = ahead[0],
        ahead_in_store_card = ahead[1],
        ahead_taken = ahead[2],
        ahead_taken_card = ahead[3],
        ahead_taken_title_copies = crate::host::AHEAD_TAKEN_BY[0].load(Ordering::Relaxed),
        ahead_taken_host = crate::host::AHEAD_TAKEN_BY[1].load(Ordering::Relaxed),
        ahead_taken_other = crate::host::AHEAD_TAKEN_BY[2].load(Ordering::Relaxed)
            + crate::host::AHEAD_TAKEN_BY[3].load(Ordering::Relaxed)
            + crate::host::AHEAD_TAKEN_BY[4].load(Ordering::Relaxed),
        shared_alive_title_copies_mib = crate::sharedlive::ALIVE[0][1].load(Ordering::Relaxed) >> 20,
        shared_alive_host_mib = crate::sharedlive::ALIVE[1][1].load(Ordering::Relaxed) >> 20,
        shared_alive_mirror_mib = crate::sharedlive::ALIVE[2][1].load(Ordering::Relaxed) >> 20,
        shared_alive_ahead_mib = crate::sharedlive::ALIVE[3][1].load(Ordering::Relaxed) >> 20,
        shared_alive_others_mib = crate::sharedlive::ALIVE[4][1].load(Ordering::Relaxed) >> 20,
        shared_alive_uploads_mib = crate::sharedlive::ALIVE[5][1].load(Ordering::Relaxed) >> 20,
        shared_alive_cached_uploads_mib = crate::sharedlive::ALIVE[6][1].load(Ordering::Relaxed) >> 20,
        shared_alive_buffers = crate::sharedlive::ALIVE.iter().map(|k| k[0].load(Ordering::Relaxed)).sum::<u64>(),
        card_buffers_made_mib = crate::host::MADE[5].load(Ordering::Relaxed) >> 20,
        host_textures = crate::resource::HOST_TEXTURES[0].load(Ordering::Relaxed),
        host_textures_mib = crate::resource::HOST_TEXTURES[1].load(Ordering::Relaxed) >> 20,
        texture_blocks_mib = crate::pool::blocks_bytes() >> 20,
        compacted = crate::resource::COMPACTED[0].load(Ordering::Relaxed),
        compacted_mib = crate::resource::COMPACTED[1].load(Ordering::Relaxed) >> 20,
        compact_looks = crate::resource::COMPACTED[2].load(Ordering::Relaxed),
        compact_left = crate::resource::COMPACTED[3].load(Ordering::Relaxed),
        texture_tiles_given_mib = crate::tiles::given_total() >> 20,
        cpu_logical = cpu.logical,
        cpu_ours_percent = cpu.ours,
        cpu_all_programs_percent = cpu.all,
        cpu_threads_percent_of_one = %cpu.threads,
        "memory ({when})"
    );
}

/// An allocation was refused and the memory line for it is still to be
/// written. [`allocation_error`] is called under the lock of whoever
/// allocated (the texture pool, the windows), which [`log_memory`] takes
/// itself, so the line is left to the next [`refresh`].
static REFUSED_TO_LOG: AtomicBool = AtomicBool::new(false);

pub(crate) fn allocation_error(error: &windows::core::Error) {
    if error.code() == windows::Win32::Foundation::E_OUTOFMEMORY {
        REFUSED_TO_LOG.store(true, Ordering::Relaxed);
        RETRY_UPLOAD_AT.fetch_max(crate::host::coarse_ms().saturating_add(500), Ordering::Relaxed);
    }
}

thread_local! {
    static STAGING_DEFERRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn note_staging_deferred() {
    STAGING_DEFERRED.set(true);
}

pub(crate) fn take_staging_deferred() -> bool {
    STAGING_DEFERRED.replace(false)
}

pub(crate) fn upload_refused() -> bool {
    crate::host::coarse_ms() < RETRY_UPLOAD_AT.load(Ordering::Relaxed)
}

fn sample_commit(now: u64) -> u64 {
    let next = NEXT_COMMIT_SAMPLE.load(Ordering::Relaxed);
    if now >= next
        && NEXT_COMMIT_SAMPLE
            .compare_exchange(next, now.saturating_add(32), Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        && let Some(status) = memory_status()
    {
        AVAILABLE_COMMIT.store(status.ullAvailPageFile, Ordering::Relaxed);
    }
    AVAILABLE_COMMIT.load(Ordering::Relaxed)
}

/// The PC's memory shared with the card left under its budget, sampled at
/// most every 32 ms ([`braking`]); `u64::MAX` before a sample.
fn sample_shared_free(now: u64) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static FREE: AtomicU64 = AtomicU64::new(u64::MAX);
    let next = NEXT.load(Ordering::Relaxed);
    if now >= next
        && NEXT.compare_exchange(next, now.saturating_add(32), Ordering::Relaxed, Ordering::Relaxed).is_ok()
        && let Some([_, _, budget, used]) = crate::host::host().and_then(|h| h.video_memory())
        && budget > 0
    {
        FREE.store(budget.saturating_sub(used), Ordering::Relaxed);
    }
    FREE.load(Ordering::Relaxed)
}

/// For [`shared_short`]: the budget of the PC's memory shared with the
/// card and its use, sampled at most every 32 ms; none before a sample.
fn sample_shared(now: u64) -> Option<(u64, u64)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static SHARED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let next = NEXT.load(Ordering::Relaxed);
    if now >= next
        && NEXT.compare_exchange(next, now.saturating_add(32), Ordering::Relaxed, Ordering::Relaxed).is_ok()
        && let Some([_, _, budget, used]) = crate::host::host().and_then(|h| h.video_memory())
    {
        SHARED[0].store(budget, Ordering::Relaxed);
        SHARED[1].store(used, Ordering::Relaxed);
    }
    let budget = SHARED[0].load(Ordering::Relaxed);
    (budget > 0).then(|| (budget, SHARED[1].load(Ordering::Relaxed)))
}

/// How short the PC's memory shared with the card is, of a budget of
/// `budget` with `used` in use: 0 with an eighth or more of it free, 1
/// with less, 2 with under a sixteenth.
fn short_for(budget: u64, used: u64) -> u8 {
    let free = budget.saturating_sub(used);
    u8::from(free < budget / 8) + u8::from(free < budget / 16)
}

/// With `VICTORY_PER_PAGE=1` only ([`crate::shadow::per_page`]):
/// [`short_for`] the shared memory now, whatever the commit brake says.
/// An eighth of the budget is kept free (AnyPS5's and fpPS4's rule): in
/// run C (16 GB, RTX 3050) the windows outside buffers took it to 7,672
/// of 7,475 MB and Windows refused the uploads. `crate::shadow::let_go_idle`
/// lets idle windows go the sooner the shorter it is.
pub(crate) fn shared_short() -> u8 {
    if !crate::shadow::per_page_budget() {
        return 0;
    }
    sample_shared(crate::host::coarse_ms()).map_or(0, |(budget, used)| short_for(budget, used))
}

/// Whether `more` bytes of the PC's memory shared with the card can be
/// taken with an eighth of its budget still free (true when Windows says
/// nothing of it): for a piece of the page pool opened as a heap
/// (`crate::inplace`), which counts whole.
pub(crate) fn shared_takes(more: u64) -> bool {
    sample_shared(crate::host::coarse_ms()).is_none_or(|(budget, used)| used.saturating_add(more) <= budget - budget / 8)
}

/// Shared memory left under its budget below which [`braking`] holds too.
/// A host command list's reset was refused for want of memory with 33 MB
/// of it left (7,442 of 7,475 MB) and 16 GB of commit free: the brake,
/// held by commit alone, had never come on (Frosthound, 16 GB, RTX 3050).
const SHARED_BRAKE_LINE: u64 = 768 * MIB;

fn has_upload_reserve(commit: u64, bake: bool) -> bool {
    // Keep a protective floor against Rust/game OOM aborts without starving
    // bindless world textures or one-shot ped decoration bakes when steady-state
    // commit headroom sits in the 1-4 GiB range on 32 GiB hosts.
    commit >= if bake { 256 * MIB } else { 512 * MIB }
}

fn has_growth_reserve(commit: u64, bake: bool) -> bool {
    // Growing a fresh 64 MiB upload block for speculative bindless prefetch
    // requires more headroom than reusing slices already committed inside the
    // staging pool.
    commit >= if bake { 256 * MIB } else { 1024 * MIB }
}

/// Leave commit for game allocations and submissions already in flight while
/// still letting bindless textures and one-shot material bakes upload.
pub(crate) fn admit_texture_pass(bake: bool) -> bool {
    let now = crate::host::coarse_ms();
    if now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) {
        return false;
    }
    has_upload_reserve(sample_commit(now), bake)
}

/// Whether the staging allocator may commit a brand-new OS upload buffer
/// (reusing existing free ranges in already-committed pool blocks stays open
/// whenever `admit_texture_pass` is true).
pub(crate) fn allow_staging_growth(bake: bool) -> bool {
    let now = crate::host::coarse_ms();
    if now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) || braking() {
        return false;
    }
    has_growth_reserve(sample_commit(now), bake)
}

/// The budgets of a smaller PC: with 32 GiB of RAM or less, or forced with
/// `VICTORY_RESIDENCY_LIMITED=1` (`=0` forces them off). On a 48 GiB PC with
/// a 12 GB RDNA2 card the driver still lost the device as the world streamed
/// in until these were forced on (Belobug fix loop, iterations 17-18).
pub(crate) fn limited_host_ram() -> bool {
    static LIMITED: OnceLock<bool> = OnceLock::new();
    *LIMITED.get_or_init(|| {
        let forced = std::env::var("VICTORY_RESIDENCY_LIMITED").ok();
        let limited = match forced.as_deref() {
            Some("1") => true,
            Some("0") => false,
            _ => memory_status().is_some_and(|s| s.ullTotalPhys <= 32 * GIB),
        };
        if forced.is_some() {
            tracing::info!(limited, "host-memory budgets of a smaller PC (VICTORY_RESIDENCY_LIMITED)");
        }
        limited
    })
}

/// A PC with 20 GiB of RAM or less (a 16 GB one), or forced with
/// `VICTORY_RESIDENCY_TIGHT=1` (`=0`: never). The title and the layer commit
/// more than such a PC holds, so what the layer keeps in the PC's memory
/// for speed alone is kept smaller still than under [`limited_host_ram`].
/// Not measured on such a PC yet.
pub(crate) fn tight_host_ram() -> bool {
    static TIGHT: OnceLock<bool> = OnceLock::new();
    *TIGHT.get_or_init(|| {
        let forced = std::env::var("VICTORY_RESIDENCY_TIGHT").ok();
        let total = memory_status().map(|s| s.ullTotalPhys);
        let tight = tight_for(forced.as_deref().map(str::trim), total);
        if tight {
            tracing::info!(
                total_ram_mib = total.map(|t| t >> 20),
                "host-memory budgets of a 16 GB PC (VICTORY_RESIDENCY_TIGHT)"
            );
        }
        tight
    })
}

fn tight_for(forced: Option<&str>, total: Option<u64>) -> bool {
    match forced {
        Some("1") => true,
        Some("0") => false,
        _ => total.is_some_and(|t| t <= 20 * GIB),
    }
}

/// The most of the PC's memory shared with the card that may be in use
/// while textures the card has no room for are still made there
/// (`crate::resource::pc_room`): three quarters of the system's budget for
/// it, and on a [`tight_host_ram`] PC no more than 2 GiB
/// (`VICTORY_PC_TEXTURES_MB` says another figure on any PC). The system's
/// budget is about half the RAM whatever is free: on a 16 GB PC textures
/// would take up to 6 GiB of the memory the title itself runs in.
pub(crate) fn pc_texture_line(shared_budget: u64) -> u64 {
    static ASKED: OnceLock<Option<u64>> = OnceLock::new();
    let asked = *ASKED.get_or_init(|| {
        std::env::var("VICTORY_PC_TEXTURES_MB").ok().and_then(|v| v.trim().parse::<u64>().ok())
    });
    pc_texture_line_for(shared_budget, tight_host_ram(), asked)
}

fn pc_texture_line_for(shared_budget: u64, tight: bool, asked_mb: Option<u64>) -> u64 {
    let line = shared_budget / 4 * 3;
    match asked_mb {
        Some(mb) => line.min(mb.saturating_mul(MIB)),
        None if tight => line.min(2 * GIB),
        None => line,
    }
}

/// `VICTORY_COMMIT_BRAKE_MB`: the free commit (RAM and page file) under which
/// [`braking`] holds; unset or 0, never.
fn brake_line() -> Option<u64> {
    static LINE: OnceLock<Option<u64>> = OnceLock::new();
    *LINE.get_or_init(|| {
        let mb = std::env::var("VICTORY_COMMIT_BRAKE_MB").ok()?.trim().parse::<u64>().ok().filter(|&mb| mb > 0)?;
        tracing::info!(
            mb,
            "below this much free commit, textures the card has no room for wait instead of going into the PC's memory and no new upload storage is made (VICTORY_COMMIT_BRAKE_MB)"
        );
        Some(mb * MIB)
    })
}

/// On below `line`, off again from half as much more.
fn next_brake(was: bool, commit: u64, line: u64) -> bool {
    commit < if was { line + line / 2 } else { line }
}

/// [`next_brake`] for the shared memory left ([`SHARED_BRAKE_LINE`]).
fn next_shared_brake(was: bool, shared_free: u64) -> bool {
    shared_free < if was { SHARED_BRAKE_LINE + SHARED_BRAKE_LINE / 2 } else { SHARED_BRAKE_LINE }
}

/// The memory brake ([`brake_line`]): on a 16 GB PC loading the world took
/// free commit from 9.6 GB to 0.4 GB in 15 s, and the title crashed on an
/// address it had not been given. While on, [`crate::resource::pc_room`]
/// and [`allow_staging_growth`] say no; free commit is sampled every 32 ms.
pub(crate) fn braking() -> bool {
    let Some(line) = brake_line() else { return false };
    let now = crate::host::coarse_ms();
    let was = BRAKED.load(Ordering::Relaxed);
    let commit = sample_commit(now);
    let shared_free = sample_shared_free(now);
    let on = next_brake(was, commit, line) || next_shared_brake(was, shared_free);
    if on != was && BRAKED.compare_exchange(was, on, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
        if on {
            BRAKES.fetch_add(1, Ordering::Relaxed);
            BRAKED_SINCE.store(now, Ordering::Relaxed);
            tracing::warn!(
                frame = crate::frame::current(),
                available_commit_mib = commit >> 20,
                line_mib = line >> 20,
                shared_free_mib = shared_free.min(u64::MAX >> 1) >> 20,
                pc_textures_live_mib = crate::resource::IN_PC_LIVE.load(Ordering::Relaxed) >> 20,
                "memory brake on: textures without room on the card wait, no new upload storage"
            );
        } else {
            let held_ms = now.saturating_sub(BRAKED_SINCE.load(Ordering::Relaxed));
            BRAKED_MS.fetch_add(held_ms, Ordering::Relaxed);
            tracing::info!(held_ms, available_commit_mib = commit >> 20, shared_free_mib = shared_free >> 20, "memory brake off");
        }
    }
    on
}

fn next_pressure(was: bool, physical: u64, commit: u64) -> bool {
    if was {
        physical < 5 * GIB || commit < 6 * GIB
    } else {
        physical <= 3 * GIB || commit <= 4 * GIB
    }
}

/// Called by the once-per-second submission sweep. A failed sample keeps the last good state.
pub(crate) fn refresh() {
    let Some(status) = memory_status() else { return };
    let (physical, commit) = (status.ullAvailPhys, status.ullAvailPageFile);
    HEADROOM.store(physical.min(commit), Ordering::Relaxed);
    let braked = braking();
    let was = pressured();
    if REFUSED_TO_LOG.swap(false, Ordering::Relaxed) {
        log_memory("Windows refused an allocation: not enough memory", 0);
    } else if braked || was {
        log_memory("every second under pressure or braking", 1000);
    } else if tight_host_ram() {
        log_memory("every 5 s on a 16 GB PC", 5000);
    }
    let pressure = next_pressure(was, physical, commit);
    if pressure != was {
        PRESSURED.store(pressure, Ordering::Relaxed);
        if pressure {
            tracing::warn!(
                pid = std::process::id(),
                frame = crate::frame::current(),
                physical_free_mib = physical >> 20,
                available_commit_mib = commit >> 20,
                buffer_mirror_span_mib = crate::shadow::live_span_bytes() >> 20,
                texture_staging_mib = crate::texture::live_staging_bytes() >> 20,
                spare_scratch_mib = crate::host::ALIVE[4].load(Ordering::Relaxed) >> 20,
                game_filled_gpu_texture_mib = crate::resource::KINDS[1].load(Ordering::Relaxed) >> 20,
                "host memory pressure: limiting texture prefetch and idle upload storage"
            );
        } else {
            tracing::info!(physical_free_mib = physical >> 20, available_commit_mib = commit >> 20, "host memory pressure cleared");
        }
    }
}

pub(crate) fn headroom() -> Option<u64> {
    let bytes = HEADROOM.load(Ordering::Relaxed);
    (bytes != u64::MAX).then_some(bytes)
}

pub(crate) fn pressured() -> bool {
    PRESSURED.load(Ordering::Relaxed)
}

/// True when OS commit headroom is critically low (< 1.5 GiB) or an allocation
/// just failed with `E_OUTOFMEMORY`, requiring emergency throttling.
pub(crate) fn critical_commit() -> bool {
    let now = crate::host::coarse_ms();
    now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) || sample_commit(now) < 1536 * MIB
}

/// A soft per-frame admission limit. A single texture can cross it. The
/// queue retains unserved slots so they can be retried on later frames.
pub(crate) fn prefetch_limit(bytes: u64, pressure: bool, critical: bool, limited: bool, staging: u64) -> u64 {
    if critical {
        bytes.min(16 << 20)
    } else if pressure || (limited && staging >= GIB) {
        bytes.min(64 << 20)
    } else {
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_threads_line_gives_each_kind_its_share_of_one_processor() {
        let kind = |n: &str, t| (n.to_owned(), t);
        // One second on one processor is 10,000,000 of 100 ns.
        let line = threads_line(
            &[kind("list", 40_000_000), kind("submit", 9_000_000), kind("new", 500_000)],
            &[kind("list", 9_000_000), kind("submit", 1_000_000)],
            80_000_000,
            10_000_000,
        );
        assert_eq!(line, "list 310, submit 80, new 5, others 405");
        assert_eq!(threads_line(&[], &[], 0, 0), "others 0");
    }

    #[test]
    fn the_performance_record_is_read_where_its_fields_are() {
        let mut record = [0u32; 32];
        (record[11], record[20], record[21]) = (250_000, 7, 3);
        assert_eq!(performance_fields(&record), (250_000, 7, 3));
        assert!(plausible(250_000, 1000 * MIB));
        assert!(!plausible(250_000, 3000 * MIB));
        assert!(plausible(0, 40 * MIB));
    }

    #[test]
    fn bake_and_lookahead_leave_room_for_live_game_allocations() {
        for (commit, bake, lookahead, growth) in [
            (128 * MIB, false, false, false),
            (256 * MIB, true, false, false),
            (512 * MIB, true, true, false),
            (768 * MIB, true, true, false),
            (1024 * MIB, true, true, true),
        ] {
            assert_eq!(has_upload_reserve(commit, true), bake);
            assert_eq!(has_upload_reserve(commit, false), lookahead);
            assert_eq!(has_growth_reserve(commit, false), growth);
        }
    }

    #[test]
    fn either_constraint_enters_pressure_and_both_must_recover() {
        assert!(next_pressure(false, 12 * GIB, 4 * GIB));
        assert!(next_pressure(false, 3 * GIB, 16 * GIB));
        assert!(next_pressure(true, 4 * GIB, 7 * GIB));
        assert!(next_pressure(true, 6 * GIB, 5 * GIB));
        assert!(!next_pressure(true, 5 * GIB, 6 * GIB));
        assert!(!next_pressure(false, 4 * GIB, 5 * GIB));
    }

    #[test]
    fn a_16_gb_pc_is_tight_and_keeps_pc_textures_under_2_gib() {
        assert!(tight_for(None, Some(16 * GIB)));
        assert!(!tight_for(None, Some(32 * GIB)));
        assert!(!tight_for(None, None));
        assert!(tight_for(Some("1"), Some(64 * GIB)));
        assert!(!tight_for(Some("0"), Some(8 * GIB)));
        assert_eq!(pc_texture_line_for(8 * GIB, false, None), 6 * GIB);
        assert_eq!(pc_texture_line_for(8 * GIB, true, None), 2 * GIB);
        assert_eq!(pc_texture_line_for(2 * GIB, true, None), 1536 * MIB);
        assert_eq!(pc_texture_line_for(8 * GIB, true, Some(4096)), 4 * GIB);
        assert_eq!(pc_texture_line_for(8 * GIB, false, Some(0)), 0);
    }

    /// An eighth of the shared budget is kept free; under a sixteenth is
    /// shorter still.
    #[test]
    fn shared_memory_is_short_under_an_eighth_free() {
        let budget = 7_475 * MIB;
        assert_eq!(short_for(budget, 2_735 * MIB), 0);
        assert_eq!(short_for(budget, budget - budget / 8), 0);
        assert_eq!(short_for(budget, budget - budget / 8 + 1), 1);
        assert_eq!(short_for(budget, budget - budget / 16 + 1), 2);
        assert_eq!(short_for(budget, 7_672 * MIB), 2);
        assert_eq!(short_for(0, 0), 0);
    }

    #[test]
    fn brake_holds_until_half_again_more_is_free() {
        assert!(next_brake(false, 900 * MIB, GIB));
        assert!(!next_brake(false, GIB, GIB));
        assert!(next_brake(true, 1400 * MIB, GIB));
        assert!(!next_brake(true, 1536 * MIB, GIB));
    }

    #[test]
    fn prefetch_respects_existing_budgets_and_resumes_after_recovery() {
        assert_eq!(prefetch_limit(512 << 20, false, false, true, GIB), 64 << 20);
        assert_eq!(prefetch_limit(512 << 20, false, false, true, GIB - 1), 512 << 20);
        assert_eq!(prefetch_limit(512 << 20, false, false, false, 2 * GIB), 512 << 20);
        assert_eq!(prefetch_limit(0, true, true, false, 0), 0);
        assert_eq!(prefetch_limit(8 << 20, true, true, false, 0), 8 << 20);
        assert_eq!(prefetch_limit(512 << 20, true, false, false, 0), 64 << 20);
        assert_eq!(prefetch_limit(512 << 20, true, true, false, 0), 16 << 20);
        assert_eq!(prefetch_limit(192 << 20, false, false, false, 0), 192 << 20);
    }
}
