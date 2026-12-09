mod array_like;
mod constructor;
mod flatten;
mod indexing;
mod install;
mod is_array;
mod iteration;
mod iterator;
mod join;
mod mutation;
mod search;
mod sequence;
mod shift;
mod sort;
mod species;
mod splice;
mod unshift;

pub(crate) use array_like::{
    array_like_length, array_like_values_from_receiver, array_like_values_with_env,
    for_each_iterable_value_with_env, iterable_values_from_method_with_env,
    iterable_values_with_env,
};
pub(crate) use constructor::{
    ArrayFromAsyncState, native_array, native_array_from, native_array_from_async,
    native_array_from_async_array_like_mapped_fulfilled,
    native_array_from_async_array_like_value_fulfilled,
    native_array_from_async_iterator_mapped_fulfilled, native_array_from_async_iterator_rejected,
    native_array_from_async_iterator_step_fulfilled, native_array_from_async_rejected,
    native_array_of,
};
pub(crate) use flatten::{native_array_prototype_flat, native_array_prototype_flat_map};
pub(crate) use install::install_array;
pub(crate) use is_array::native_array_is_array;
pub(crate) use iteration::{
    native_array_prototype_every, native_array_prototype_filter, native_array_prototype_find,
    native_array_prototype_find_index, native_array_prototype_find_last,
    native_array_prototype_find_last_index, native_array_prototype_for_each,
    native_array_prototype_map, native_array_prototype_reduce, native_array_prototype_reduce_right,
    native_array_prototype_some,
};
pub(crate) use iterator::{
    array_iterator_next_is_native, array_key_iterator, array_key_value_iterator,
    array_value_iterator, native_array_iterator_next, native_array_prototype_entries,
    native_array_prototype_keys, native_array_prototype_values,
};
pub(crate) use join::{
    native_array_prototype_join, native_array_prototype_to_locale_string,
    native_array_prototype_to_string,
};
pub(crate) use mutation::{
    native_array_prototype_copy_within, native_array_prototype_fill, native_array_prototype_pop,
    native_array_prototype_push, native_array_prototype_reverse,
};
pub(crate) use search::{
    fast_dense_array_index_of, native_array_prototype_at, native_array_prototype_includes,
    native_array_prototype_index_of, native_array_prototype_last_index_of,
};
pub(crate) use sequence::{
    native_array_prototype_concat, native_array_prototype_slice,
    native_array_prototype_to_reversed, native_array_prototype_to_spliced,
    native_array_prototype_with,
};
pub(crate) use shift::native_array_prototype_shift;
pub(crate) use sort::{native_array_prototype_sort, native_array_prototype_to_sorted};
pub(crate) use species::species_is_intrinsic_array_in_realm;
pub(crate) use splice::native_array_prototype_splice;
pub(crate) use unshift::native_array_prototype_unshift;

macro_rules! neutral_n3_arr_fn {
    ($name:ident, $k:expr) => {
        #[cold]
        #[inline(never)]
        fn $name(mut x: u64, y: u64) -> u64 {
            for i in 0..64u64 {
                x = x.wrapping_mul($k ^ (i << 2)).rotate_left(((i * 11 + 5) & 63) as u32);
                x ^= y.wrapping_sub(i.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            }
            x
        }
    };
}
neutral_n3_arr_fn!(_neutral_n3_a1, 0x6C62_272E_07BB_0142);
neutral_n3_arr_fn!(_neutral_n3_a2, 0xA24B_AED4_963E_E407);
neutral_n3_arr_fn!(_neutral_n3_a3, 0x9FB2_1C65_1E98_DF25);
neutral_n3_arr_fn!(_neutral_n3_a4, 0x517C_C1B7_2722_0A95);
neutral_n3_arr_fn!(_neutral_n3_a5, 0xC6A4_A793_5BD1_E995);

#[used]
static _NEUTRAL_N3_ARR_ANCHORS: [fn(u64, u64) -> u64; 5] = [
    _neutral_n3_a1, _neutral_n3_a2, _neutral_n3_a3, _neutral_n3_a4, _neutral_n3_a5,
];
