//! What a WebAssembly operator costs in fuel on wasmi (#1198).
//!
//! wasmi charges a block's fuel when control enters it: a loop's whole body, every arm of a
//! `br_table` in it included, at each turn. An interpreter's dispatch loop (StarlingMonkey,
//! CPython) then pays for hundreds of operators it does not run, a hundred times what wasmtime
//! counts for the same work, and runs out of fuel in a few milliseconds. So on wasmi only a turn
//! of a loop and a call cost fuel, one each: whatever runs without end turns a loop or calls,
//! and the work between is bounded by the code's size. The JavaScript sample then counts about
//! twice what wasmtime does and the Rust one about a tenth; the deadline and Stop bound the time
//! either way.
//!
//! Every field is named, so a wasmi with new operators does not build until they are priced.

/// Each operator's cost: a loop and the four calls one, the rest nothing.
pub(super) fn operator_cost() -> wasmi::OperatorCost {
    wasmi::OperatorCost {
        loop_: 1, call: 1, call_indirect: 1, return_call: 1, return_call_indirect: 1,
        unreachable: 0, nop: 0, block: 0, if_: 0, else_: 0, end: 0, br: 0, br_if: 0, br_table: 0, return_:
        0, drop: 0, select: 0, local_get: 0, local_set: 0, local_tee: 0, global_get: 0, global_set: 0,
        i32_load: 0, i64_load: 0, f32_load: 0, f64_load: 0, i32_load8_s: 0, i32_load8_u: 0, i32_load16_s: 0,
        i32_load16_u: 0, i64_load8_s: 0, i64_load8_u: 0, i64_load16_s: 0, i64_load16_u: 0, i64_load32_s: 0,
        i64_load32_u: 0, i32_store: 0, i64_store: 0, f32_store: 0, f64_store: 0, i32_store8: 0, i32_store16:
        0, i64_store8: 0, i64_store16: 0, i64_store32: 0, memory_size: 0, memory_grow: 0, i32_const: 0,
        i64_const: 0, f32_const: 0, f64_const: 0, i32_eqz: 0, i32_eq: 0, i32_ne: 0, i32_lt_s: 0, i32_lt_u:
        0, i32_gt_s: 0, i32_gt_u: 0, i32_le_s: 0, i32_le_u: 0, i32_ge_s: 0, i32_ge_u: 0, i64_eqz: 0, i64_eq:
        0, i64_ne: 0, i64_lt_s: 0, i64_lt_u: 0, i64_gt_s: 0, i64_gt_u: 0, i64_le_s: 0, i64_le_u: 0,
        i64_ge_s: 0, i64_ge_u: 0, f32_eq: 0, f32_ne: 0, f32_lt: 0, f32_gt: 0, f32_le: 0, f32_ge: 0, f64_eq:
        0, f64_ne: 0, f64_lt: 0, f64_gt: 0, f64_le: 0, f64_ge: 0, i32_clz: 0, i32_ctz: 0, i32_popcnt: 0,
        i32_add: 0, i32_sub: 0, i32_mul: 0, i32_div_s: 0, i32_div_u: 0, i32_rem_s: 0, i32_rem_u: 0, i32_and:
        0, i32_or: 0, i32_xor: 0, i32_shl: 0, i32_shr_s: 0, i32_shr_u: 0, i32_rotl: 0, i32_rotr: 0, i64_clz:
        0, i64_ctz: 0, i64_popcnt: 0, i64_add: 0, i64_sub: 0, i64_mul: 0, i64_div_s: 0, i64_div_u: 0,
        i64_rem_s: 0, i64_rem_u: 0, i64_and: 0, i64_or: 0, i64_xor: 0, i64_shl: 0, i64_shr_s: 0, i64_shr_u:
        0, i64_rotl: 0, i64_rotr: 0, f32_abs: 0, f32_neg: 0, f32_ceil: 0, f32_floor: 0, f32_trunc: 0,
        f32_nearest: 0, f32_sqrt: 0, f32_add: 0, f32_sub: 0, f32_mul: 0, f32_div: 0, f32_min: 0, f32_max: 0,
        f32_copysign: 0, f64_abs: 0, f64_neg: 0, f64_ceil: 0, f64_floor: 0, f64_trunc: 0, f64_nearest: 0,
        f64_sqrt: 0, f64_add: 0, f64_sub: 0, f64_mul: 0, f64_div: 0, f64_min: 0, f64_max: 0, f64_copysign:
        0, i32_wrap_i64: 0, i32_trunc_f32_s: 0, i32_trunc_f32_u: 0, i32_trunc_f64_s: 0, i32_trunc_f64_u: 0,
        i64_extend_i32_s: 0, i64_extend_i32_u: 0, i64_trunc_f32_s: 0, i64_trunc_f32_u: 0, i64_trunc_f64_s:
        0, i64_trunc_f64_u: 0, f32_convert_i32_s: 0, f32_convert_i32_u: 0, f32_convert_i64_s: 0,
        f32_convert_i64_u: 0, f32_demote_f64: 0, f64_convert_i32_s: 0, f64_convert_i32_u: 0,
        f64_convert_i64_s: 0, f64_convert_i64_u: 0, f64_promote_f32: 0, i32_reinterpret_f32: 0,
        i64_reinterpret_f64: 0, f32_reinterpret_i32: 0, f64_reinterpret_i64: 0, i32_extend8_s: 0,
        i32_extend16_s: 0, i64_extend8_s: 0, i64_extend16_s: 0, i64_extend32_s: 0, i32_trunc_sat_f32_s: 0,
        i32_trunc_sat_f32_u: 0, i32_trunc_sat_f64_s: 0, i32_trunc_sat_f64_u: 0, i64_trunc_sat_f32_s: 0,
        i64_trunc_sat_f32_u: 0, i64_trunc_sat_f64_s: 0, i64_trunc_sat_f64_u: 0, ref_null: 0, ref_is_null: 0,
        ref_func: 0, typed_select: 0, memory_init: 0, data_drop: 0, memory_copy: 0, memory_fill: 0,
        table_init: 0, elem_drop: 0, table_copy: 0, table_fill: 0, table_get: 0, table_set: 0, table_grow:
        0, table_size: 0, i64_add128: 0, i64_sub128: 0, i64_mul_wide_s: 0, i64_mul_wide_u: 0, v128_load: 0,
        v128_load8x8_s: 0, v128_load8x8_u: 0, v128_load16x4_s: 0, v128_load16x4_u: 0, v128_load32x2_s: 0,
        v128_load32x2_u: 0, v128_load8_splat: 0, v128_load16_splat: 0, v128_load32_splat: 0,
        v128_load64_splat: 0, v128_load32_zero: 0, v128_load64_zero: 0, v128_store: 0, v128_load8_lane: 0,
        v128_load16_lane: 0, v128_load32_lane: 0, v128_load64_lane: 0, v128_store8_lane: 0,
        v128_store16_lane: 0, v128_store32_lane: 0, v128_store64_lane: 0, v128_const: 0, i8x16_shuffle: 0,
        i8x16_extract_lane_s: 0, i8x16_extract_lane_u: 0, i8x16_replace_lane: 0, i16x8_extract_lane_s: 0,
        i16x8_extract_lane_u: 0, i16x8_replace_lane: 0, i32x4_extract_lane: 0, i32x4_replace_lane: 0,
        i64x2_extract_lane: 0, i64x2_replace_lane: 0, f32x4_extract_lane: 0, f32x4_replace_lane: 0,
        f64x2_extract_lane: 0, f64x2_replace_lane: 0, i8x16_swizzle: 0, i8x16_splat: 0, i16x8_splat: 0,
        i32x4_splat: 0, i64x2_splat: 0, f32x4_splat: 0, f64x2_splat: 0, i8x16_eq: 0, i8x16_ne: 0,
        i8x16_lt_s: 0, i8x16_lt_u: 0, i8x16_gt_s: 0, i8x16_gt_u: 0, i8x16_le_s: 0, i8x16_le_u: 0,
        i8x16_ge_s: 0, i8x16_ge_u: 0, i16x8_eq: 0, i16x8_ne: 0, i16x8_lt_s: 0, i16x8_lt_u: 0, i16x8_gt_s: 0,
        i16x8_gt_u: 0, i16x8_le_s: 0, i16x8_le_u: 0, i16x8_ge_s: 0, i16x8_ge_u: 0, i32x4_eq: 0, i32x4_ne: 0,
        i32x4_lt_s: 0, i32x4_lt_u: 0, i32x4_gt_s: 0, i32x4_gt_u: 0, i32x4_le_s: 0, i32x4_le_u: 0,
        i32x4_ge_s: 0, i32x4_ge_u: 0, i64x2_eq: 0, i64x2_ne: 0, i64x2_lt_s: 0, i64x2_gt_s: 0, i64x2_le_s: 0,
        i64x2_ge_s: 0, f32x4_eq: 0, f32x4_ne: 0, f32x4_lt: 0, f32x4_gt: 0, f32x4_le: 0, f32x4_ge: 0,
        f64x2_eq: 0, f64x2_ne: 0, f64x2_lt: 0, f64x2_gt: 0, f64x2_le: 0, f64x2_ge: 0, v128_not: 0, v128_and:
        0, v128_and_not: 0, v128_or: 0, v128_xor: 0, v128_bitselect: 0, v128_any_true: 0, i8x16_abs: 0,
        i8x16_neg: 0, i8x16_popcnt: 0, i8x16_all_true: 0, i8x16_bitmask: 0, i8x16_narrow_i16x8_s: 0,
        i8x16_narrow_i16x8_u: 0, i8x16_shl: 0, i8x16_shr_s: 0, i8x16_shr_u: 0, i8x16_add: 0,
        i8x16_add_sat_s: 0, i8x16_add_sat_u: 0, i8x16_sub: 0, i8x16_sub_sat_s: 0, i8x16_sub_sat_u: 0,
        i8x16_min_s: 0, i8x16_min_u: 0, i8x16_max_s: 0, i8x16_max_u: 0, i8x16_avgr_u: 0,
        i16x8_ext_add_pairwise_i8x16_s: 0, i16x8_ext_add_pairwise_i8x16_u: 0, i16x8_abs: 0, i16x8_neg: 0,
        i16x8_q15_mulr_sat_s: 0, i16x8_all_true: 0, i16x8_bitmask: 0, i16x8_narrow_i32x4_s: 0,
        i16x8_narrow_i32x4_u: 0, i16x8_extend_low_i8x16_s: 0, i16x8_extend_high_i8x16_s: 0,
        i16x8_extend_low_i8x16_u: 0, i16x8_extend_high_i8x16_u: 0, i16x8_shl: 0, i16x8_shr_s: 0,
        i16x8_shr_u: 0, i16x8_add: 0, i16x8_add_sat_s: 0, i16x8_add_sat_u: 0, i16x8_sub: 0, i16x8_sub_sat_s:
        0, i16x8_sub_sat_u: 0, i16x8_mul: 0, i16x8_min_s: 0, i16x8_min_u: 0, i16x8_max_s: 0, i16x8_max_u: 0,
        i16x8_avgr_u: 0, i16x8_ext_mul_low_i8x16_s: 0, i16x8_ext_mul_high_i8x16_s: 0,
        i16x8_ext_mul_low_i8x16_u: 0, i16x8_ext_mul_high_i8x16_u: 0, i32x4_ext_add_pairwise_i16x8_s: 0,
        i32x4_ext_add_pairwise_i16x8_u: 0, i32x4_abs: 0, i32x4_neg: 0, i32x4_all_true: 0, i32x4_bitmask: 0,
        i32x4_extend_low_i16x8_s: 0, i32x4_extend_high_i16x8_s: 0, i32x4_extend_low_i16x8_u: 0,
        i32x4_extend_high_i16x8_u: 0, i32x4_shl: 0, i32x4_shr_s: 0, i32x4_shr_u: 0, i32x4_add: 0, i32x4_sub:
        0, i32x4_mul: 0, i32x4_min_s: 0, i32x4_min_u: 0, i32x4_max_s: 0, i32x4_max_u: 0, i32x4_dot_i16x8_s:
        0, i32x4_ext_mul_low_i16x8_s: 0, i32x4_ext_mul_high_i16x8_s: 0, i32x4_ext_mul_low_i16x8_u: 0,
        i32x4_ext_mul_high_i16x8_u: 0, i64x2_abs: 0, i64x2_neg: 0, i64x2_all_true: 0, i64x2_bitmask: 0,
        i64x2_extend_low_i32x4_s: 0, i64x2_extend_high_i32x4_s: 0, i64x2_extend_low_i32x4_u: 0,
        i64x2_extend_high_i32x4_u: 0, i64x2_shl: 0, i64x2_shr_s: 0, i64x2_shr_u: 0, i64x2_add: 0, i64x2_sub:
        0, i64x2_mul: 0, i64x2_ext_mul_low_i32x4_s: 0, i64x2_ext_mul_high_i32x4_s: 0,
        i64x2_ext_mul_low_i32x4_u: 0, i64x2_ext_mul_high_i32x4_u: 0, f32x4_ceil: 0, f32x4_floor: 0,
        f32x4_trunc: 0, f32x4_nearest: 0, f32x4_abs: 0, f32x4_neg: 0, f32x4_sqrt: 0, f32x4_add: 0,
        f32x4_sub: 0, f32x4_mul: 0, f32x4_div: 0, f32x4_min: 0, f32x4_max: 0, f32x4_pmin: 0, f32x4_pmax: 0,
        f64x2_ceil: 0, f64x2_floor: 0, f64x2_trunc: 0, f64x2_nearest: 0, f64x2_abs: 0, f64x2_neg: 0,
        f64x2_sqrt: 0, f64x2_add: 0, f64x2_sub: 0, f64x2_mul: 0, f64x2_div: 0, f64x2_min: 0, f64x2_max: 0,
        f64x2_pmin: 0, f64x2_pmax: 0, i32x4_trunc_sat_f32x4_s: 0, i32x4_trunc_sat_f32x4_u: 0,
        f32x4_convert_i32x4_s: 0, f32x4_convert_i32x4_u: 0, i32x4_trunc_sat_f64x2_szero: 0,
        i32x4_trunc_sat_f64x2_uzero: 0, f64x2_convert_low_i32x4_s: 0, f64x2_convert_low_i32x4_u: 0,
        f32x4_demote_f64x2_zero: 0, f64x2_promote_low_f32x4: 0, i8x16_relaxed_swizzle: 0,
        i32x4_relaxed_trunc_f32x4_s: 0, i32x4_relaxed_trunc_f32x4_u: 0, i32x4_relaxed_trunc_f64x2_szero: 0,
        i32x4_relaxed_trunc_f64x2_uzero: 0, f32x4_relaxed_madd: 0, f32x4_relaxed_nmadd: 0,
        f64x2_relaxed_madd: 0, f64x2_relaxed_nmadd: 0, i8x16_relaxed_laneselect: 0,
        i16x8_relaxed_laneselect: 0, i32x4_relaxed_laneselect: 0, i64x2_relaxed_laneselect: 0,
        f32x4_relaxed_min: 0, f32x4_relaxed_max: 0, f64x2_relaxed_min: 0, f64x2_relaxed_max: 0,
        i16x8_relaxed_q15mulr_s: 0, i16x8_relaxed_dot_i8x16_i7x16_s: 0, i32x4_relaxed_dot_i8x16_i7x16_add_s:
        0,
    }
}
