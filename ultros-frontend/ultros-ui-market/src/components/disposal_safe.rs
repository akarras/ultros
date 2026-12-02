//! Reads for Suspense bodies that can run after their component is gone.
//!
//! A `<Suspense>` body re-renders from an async render effect: when one of
//! its resources refetches, the re-render is queued and only runs once the
//! fetch lands. If the component that owns the resource is disposed in the
//! meantime (the home page swapping its dashboard branch, a route leaving),
//! the queued body still runs — and a plain `.get()` on the now-disposed
//! resource panics, which traps the whole wasm module.

use leptos::prelude::*;

/// The resource's resolved value, or `None` while it is still loading *or*
/// once its owner has been disposed. A Suspense body that returns `None`
/// renders nothing, which is the right output for a component that no
/// longer exists.
pub(crate) fn resolved<T>(resource: LocalResource<T>) -> Option<T>
where
    T: Clone + 'static,
{
    resource.try_get().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use any_spawner::Executor;

    /// The production crash (home page → change home world): the component
    /// owning the resource was disposed before its queued Suspense body ran.
    #[test]
    fn disposed_resource_reads_as_none_instead_of_panicking() {
        let _ = Executor::init_futures_executor();
        let component = Owner::new();
        let resource = component.with(|| LocalResource::new(|| async { 7u32 }));
        component.cleanup();
        assert_eq!(resolved(resource), None);
    }

    #[test]
    fn live_resource_is_read() {
        let _ = Executor::init_futures_executor();
        let owner = Owner::new();
        owner.with(|| {
            let resource = LocalResource::new(|| async { 7u32 });
            // Not polled yet: still loading.
            assert_eq!(resolved(resource), None);
        });
    }
}
