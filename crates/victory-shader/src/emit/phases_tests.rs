//! `VICTORY_WAVE_PHASES=1` ([`lower::phases_on`]): what it finds in a console wave64
//! compute program whose thread group shares LDS in phases. No card is needed.

use std::collections::HashSet;

use super::lower;
use crate::{ir, structure};

/// The IR of `body` (and `s_endpgm`) as a wave64 program.
fn built(body: &[u32]) -> ir::Program {
    let mut words = body.to_vec();
    words.push(0xBF81_0000); // s_endpgm
    let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    ir::build(&code, true, 16).expect("ir::build")
}

/// `VICTORY_WAVE_PHASES=1`: a branch only thread 0 of the group takes (a compare of the
/// thread's index with a constant) may read and write LDS inside: no other thread's access
/// can stand between them, so the host waves need not meet there. Without the switch's
/// finding such a region is refused.
#[test]
fn one_threads_own_lds_read_and_write_need_no_meeting() {
    let words = [
        0xD4C2_0000,
        0x0002_0080, // v_cmp_eq_u32 s[0:1], 0, v0
        0xBE82_2400, // s_and_saveexec_b64 s[2:3], s[0:1]
        0xBF88_0006, // s_cbranch_execz past the write
        0x7E02_0280, // v_mov_b32 v1, 0
        0xD8D8_0008,
        0x0200_0001, // ds_read_b32 v2, v1 offset:8
        0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
        0xD834_0008,
        0x0000_0201, // ds_write_b32 v1, v2 offset:8
        0xBEFE_0402, // s_mov_b64 exec, s[2:3]
    ];
    let p = built(&words);
    let st = structure::structure(&p).expect("structure");
    let all = lower::all_lane_blocks(&st).expect("no indirect exit");
    let none = HashSet::new();
    let one = lower::one_thread_blocks(&p, &st, [128, 1, 1]);
    let inside: Vec<usize> = (0..p.blocks.len())
        .filter(|&b| p.blocks[b].insts.iter().any(|i| i.name().starts_with("ds_")))
        .collect();
    assert!(!inside.is_empty() && inside.iter().all(|&b| one[b] && !all[b]), "{one:?} {all:?}");
    assert!(!one[0], "every thread runs the entry");
    assert!(lower::lds_meetings(&p, &st, &all, &none, &[]).is_none(), "refused as before");
    assert!(lower::lds_meetings(&p, &st, &all, &none, &one).is_some());
    // (a group of several rows: the first column is not one thread)
    assert!(lower::one_thread_blocks(&p, &st, [16, 8, 1]).iter().all(|o| !o));
}

/// `VICTORY_WAVE_PHASES=1`: the allocation idiom with the counter in the group's own LDS
/// (`ds_add_rtn_u32` by the wave's first lane) is the idiom too; without the switch it is
/// refused as before.
#[test]
fn a_first_lanes_reservation_may_be_an_lds_atomic() {
    let words = [
        0x7D8A_0080, // v_cmp_ne_u32 vcc, 0, v0
        0xBE8A_047E, // s_mov_b64 s[10:11], exec
        0xBE90_147E, // s_ff1_i32_b64 s16, exec
        0xD765_0002,
        0x0001_00C1, // v_mbcnt_lo_u32_b32 v2, -1, 0
        0x8788_7E6A, // s_and_b64 s[8:9], vcc, exec
        0xD766_0004,
        0x0002_04C1, // v_mbcnt_hi_u32_b32 v4, -1, v2
        0xD765_0003,
        0x0001_0008, // v_mbcnt_lo_u32_b32 v3, s8, 0
        0xD766_0002,
        0x0002_0609, // v_mbcnt_hi_u32_b32 v2, s9, v3
        0x7E06_0280, // v_mov_b32 v3, 0
        0x7D24_0810, // v_cmpx_eq_i32 exec, s16, v4
        0xBE88_1008, // s_bcnt1_i32_b64 s8, s[8:9]
        0x7E08_0208, // v_mov_b32 v4, s8
        0xD880_0004,
        0x0300_0403, // ds_add_rtn_u32 v3, v3, v4 offset:4
        0xBEFE_040A, // s_mov_b64 exec, s[10:11]
        0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
        0x7E34_0503, // v_readfirstlane_b32 s26, v3
        0x4A04_041A, // v_add_nc_u32 v2, s26, v2
    ];
    let p = built(&words);
    let st = structure::structure(&p).expect("structure");
    let refused = lower::wave_local(&p, &st).expect_err("not the idiom without the switch");
    assert_eq!(refused.1, "a count or sum over the wave used as data");
    lower::with_phases(|| lower::wave_local(&p, &st)).expect("the idiom with the switch");
}
