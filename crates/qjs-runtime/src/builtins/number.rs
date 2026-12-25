mod formatting;
mod install;
mod parsing;
mod prototype;
mod statics;

pub(crate) use formatting::{append_number_in_place, number_to_js_string, push_number_to_builder};
pub(crate) use install::{install_number, is_number_object};
pub(crate) use parsing::{native_parse_float, native_parse_int};
pub(crate) use parsing::{parse_float_string, parse_int_string};
pub(crate) use prototype::number_to_radix_string;
pub(crate) use prototype::{
    native_number, native_number_prototype_to_exponential, native_number_prototype_to_fixed,
    native_number_prototype_to_precision, native_number_prototype_to_string,
    native_number_prototype_value_of,
};
pub(crate) use statics::{
    native_number_is_finite, native_number_is_integer, native_number_is_nan,
    native_number_is_safe_integer,
};
