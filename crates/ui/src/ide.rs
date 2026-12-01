//! Helpers for the rust-analyzer view of `.svelte` files (`bd_ui_build`
//! writes a shadow file per component, active only under
//! `#[cfg(rust_analyzer)]`). Runes are identities there, so `count` in
//! `let mut count = $state(0)` is the `i32` an author thinks it is.
#![allow(clippy::all, unused_variables)]

pub fn _state<T>(v: T) -> T {
    v
}
pub fn _state_raw<T>(v: T) -> T {
    v
}
pub fn _derived<T>(v: T) -> T {
    v
}
pub fn _derived_by<T>(f: impl FnOnce() -> T) -> T {
    f()
}
pub fn _effect<R>(f: impl FnOnce() -> R) {}
pub fn _effect_pre<R>(f: impl FnOnce() -> R) {}
pub fn _bindable<T>(v: T) -> T {
    v
}
/// `$props()`: the destructured props, typed by `struct Props`
pub fn _props<T>() -> T {
    unreachable!()
}
/// a markup expression: it only has to type-check
pub fn __bd_show<T: ?Sized>(_: &T) {}
/// an element's `on…` handler
pub fn __bd_on(_: impl FnMut(&crate::Event)) {}
/// `{:then v}`
pub fn __bd_await<F: std::future::IntoFuture>(_: F) -> F::Output {
    unreachable!()
}
/// `{:catch e}`
pub fn __bd_await_err<F, T, E>(_: F) -> E
where
    F: std::future::IntoFuture<Output = Result<T, E>>,
{
    unreachable!()
}
