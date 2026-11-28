//! Bindings FFI brutos para o PJSIP. Use o crate `pjsua` para uma API segura.
#![allow(non_upper_case_globals, non_camel_case_types, non_snake_case)]
#![allow(clippy::all, warnings)]
#![allow(unsafe_op_in_unsafe_fn, deref_nullptr, dead_code)]

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
