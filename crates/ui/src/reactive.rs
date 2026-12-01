//! Svelte 5 runes as a runtime: `$state` → [`State`], `$derived` → [`Derived`],
//! `$effect` → [`effect`] (docs/ui-framework.md §6).
//!
//! - Handles are `Copy` indices into a per-thread store, so closures capture
//!   them freely (`onclick={|_| count += 1}` compiles to `count.update(…)`).
//! - Reads inside a tracking scope (a derived value, an effect, a component
//!   render) subscribe that scope; writes mark subscribers stale.
//! - Writes are any mutable access ([`State::update`], [`State::set`]): deep
//!   reactivity without knowing which methods mutate.
//! - Everything created while an [`Owner`] is current belongs to it and is
//!   freed by [`Owner::dispose`] (a component's state dies with it).
//!
//! UI state is single-threaded; each thread has its own store.

use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::marker::PhantomData;
use std::rc::Rc;

type SigId = u32;
type ObsId = u32;

struct Sig {
    value: Rc<RefCell<Box<dyn Any>>>,
    subs: BTreeSet<ObsId>,
}

enum ObsKind {
    Derived { out: SigId, compute: Rc<dyn Fn() -> Box<dyn Any>> },
    Effect { run: Rc<RefCell<dyn FnMut() -> Option<Box<dyn FnOnce()>>>>, cleanup: Option<Box<dyn FnOnce()>> },
    /// a component render: the runtime re-renders it when stale
    Render,
}

struct Obs {
    kind: ObsKind,
    deps: Vec<SigId>,
    stale: bool,
}

#[derive(Default)]
struct OwnerData {
    sigs: Vec<SigId>,
    obs: Vec<ObsId>,
    cleanups: Vec<Box<dyn FnOnce()>>,
}

#[derive(Default)]
struct Store {
    sigs: Vec<Option<Sig>>,
    obs: Vec<Option<Obs>>,
    owners: Vec<Option<OwnerData>>,
    /// tracking scopes being run (innermost last)
    tracking: Vec<ObsId>,
    /// owners new handles are registered to (innermost last)
    owner_stack: Vec<u32>,
    pending_effects: BTreeSet<ObsId>,
    stale_renders: BTreeSet<ObsId>,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
}

fn with<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    STORE.with(|s| f(&mut s.borrow_mut()))
}

impl Store {
    fn new_sig(&mut self, v: Box<dyn Any>) -> SigId {
        self.sigs.push(Some(Sig { value: Rc::new(RefCell::new(v)), subs: BTreeSet::new() }));
        let id = (self.sigs.len() - 1) as SigId;
        if let Some(&o) = self.owner_stack.last() {
            if let Some(Some(d)) = self.owners.get_mut(o as usize) {
                d.sigs.push(id);
            }
        }
        id
    }

    fn new_obs(&mut self, kind: ObsKind) -> ObsId {
        self.obs.push(Some(Obs { kind, deps: vec![], stale: true }));
        let id = (self.obs.len() - 1) as ObsId;
        if let Some(&o) = self.owner_stack.last() {
            if let Some(Some(d)) = self.owners.get_mut(o as usize) {
                d.obs.push(id);
            }
        }
        id
    }

    fn sig(&self, id: SigId) -> &Sig {
        self.sigs.get(id as usize).and_then(Option::as_ref).expect("reactive value used after its component was destroyed")
    }

    /// The current tracking scope reads `id`.
    fn track(&mut self, id: SigId) {
        if let Some(&o) = self.tracking.last() {
            if let Some(Some(sig)) = self.sigs.get_mut(id as usize) {
                sig.subs.insert(o);
            }
            if let Some(Some(obs)) = self.obs.get_mut(o as usize) {
                if !obs.deps.contains(&id) {
                    obs.deps.push(id);
                }
            }
        }
    }

    /// `id` changed: mark everything downstream stale.
    fn notify(&mut self, id: SigId) {
        let mut queue: Vec<SigId> = vec![id];
        while let Some(s) = queue.pop() {
            let subs: Vec<ObsId> = self.sigs.get(s as usize).and_then(Option::as_ref).map(|x| x.subs.iter().copied().collect()).unwrap_or_default();
            for o in subs {
                let Some(Some(obs)) = self.obs.get_mut(o as usize) else { continue };
                if obs.stale {
                    continue;
                }
                obs.stale = true;
                match &obs.kind {
                    ObsKind::Derived { out, .. } => queue.push(*out),
                    ObsKind::Effect { .. } => {
                        self.pending_effects.insert(o);
                    }
                    ObsKind::Render => {
                        self.stale_renders.insert(o);
                    }
                }
            }
        }
    }

    /// Forget `o`'s subscriptions (before it re-runs or dies).
    fn untrack(&mut self, o: ObsId) {
        let deps = match self.obs.get_mut(o as usize).and_then(Option::as_mut) {
            Some(obs) => std::mem::take(&mut obs.deps),
            None => return,
        };
        for d in deps {
            if let Some(Some(sig)) = self.sigs.get_mut(d as usize) {
                sig.subs.remove(&o);
            }
        }
    }
}

/// Run `f` with `o` as the tracking scope (its old dependencies dropped).
fn tracked<R>(o: ObsId, f: impl FnOnce() -> R) -> R {
    with(|s| {
        s.untrack(o);
        s.tracking.push(o);
    });
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            with(|s| {
                s.tracking.pop();
            });
        }
    }
    let _pop = Pop;
    let r = f();
    with(|s| {
        if let Some(Some(obs)) = s.obs.get_mut(o as usize) {
            obs.stale = false;
        }
    });
    r
}

/// Run `f` without tracking reads (e.g. event handlers, `untrack` in Svelte).
pub fn untracked<R>(f: impl FnOnce() -> R) -> R {
    let saved = with(|s| std::mem::take(&mut s.tracking));
    let r = f();
    with(|s| s.tracking = saved);
    r
}

// ------------------------------------------------------------------ $state

/// `$state(v)`: a reactive value. `Copy`; lives as long as its owner.
pub struct State<T> {
    id: SigId,
    _t: PhantomData<fn() -> T>,
}

impl<T> Clone for State<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for State<T> {}

/// Handles are equal when they are the same reactive value (so a
/// `$bindable` prop compares by identity, not by content).
impl<T> PartialEq for State<T> {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}
impl<T> Eq for State<T> {}

impl<T> std::hash::Hash for State<T> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.id.hash(h)
    }
}

impl<T> std::fmt::Debug for State<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "State#{}", self.id)
    }
}

impl<T: 'static> State<T> {
    pub fn new(v: T) -> Self {
        State { id: with(|s| s.new_sig(Box::new(v))), _t: PhantomData }
    }

    fn cell(&self) -> Rc<RefCell<Box<dyn Any>>> {
        with(|s| {
            s.track(self.id);
            s.sig(self.id).value.clone()
        })
    }

    /// Read by reference (tracked).
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let c = self.cell();
        let b = c.borrow();
        f(b.downcast_ref::<T>().expect("State type"))
    }

    /// Read a copy (tracked).
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(T::clone)
    }

    /// Mutable access; always counts as a change.
    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let c = with(|s| s.sig(self.id).value.clone());
        let r = {
            let mut b = c.borrow_mut();
            f(b.downcast_mut::<T>().expect("State type"))
        };
        with(|s| s.notify(self.id));
        r
    }

    pub fn set(&self, v: T) {
        self.update(|x| *x = v);
    }

    /// Set only if different (props: unchanged props don't re-render).
    pub fn set_if_changed(&self, v: T) -> bool
    where
        T: PartialEq,
    {
        let same = untracked(|| self.with(|x| *x == v));
        if !same {
            self.set(v);
        }
        !same
    }
}

impl<T: 'static> State<T> {
    /// What compiled `.svelte` code uses for every mention of a `$state`
    /// variable: `x` becomes `(*x.access())`. Reading through the guard
    /// (`Deref`) is a tracked read; any mutable use (`DerefMut`: assignment,
    /// `+=`, `x.push(…)`) marks the value changed when the guard drops. Rust
    /// picks `Deref` or `DerefMut` per method, so no method analysis is needed.
    ///
    /// Overlapping a write with a read of the same value panics (like
    /// `RefCell`). The compiler avoids it for the common shapes by evaluating
    /// the value side first (`x = !x`, `x += x`, `x.push(x.len())`); other
    /// overlaps (e.g. a write inside an iterator over the same value) need a
    /// `let` by hand.
    #[track_caller]
    pub fn access(&self) -> Access<T> {
        let cell = self.cell();
        Access { read: std::cell::OnceCell::new(), write: None, cell, id: self.id, at: std::panic::Location::caller(), _t: PhantomData }
    }
}

/// Guard returned by [`State::access`] / [`Derived::access`].
pub struct Access<T: 'static> {
    // Field order matters: the borrows drop before `cell`, which they borrow.
    read: std::cell::OnceCell<std::cell::Ref<'static, Box<dyn Any>>>,
    write: Option<std::cell::RefMut<'static, Box<dyn Any>>>,
    cell: Rc<RefCell<Box<dyn Any>>>,
    /// signal to notify on write (`u32::MAX`: read-only, from a `Derived`)
    id: SigId,
    /// where the guard was taken (generated code; `bd build` maps it back)
    at: &'static std::panic::Location<'static>,
    _t: PhantomData<fn() -> T>,
}

impl<T: 'static> std::ops::Deref for Access<T> {
    type Target = T;
    fn deref(&self) -> &T {
        if let Some(w) = &self.write {
            return w.downcast_ref::<T>().expect("State type");
        }
        let r = self.read.get_or_init(|| {
            // SAFETY: `cell` is an `Rc` kept alive in `self` and dropped after
            // this borrow (field order); the `RefCell` lives on the heap, so
            // moving `self` doesn't move it. The 'static is never exposed:
            // `deref` hands out `&T` tied to `&self`.
            let r = self.cell.try_borrow().unwrap_or_else(|_| overlap(self.at, "read while it's being written"));
            unsafe { std::mem::transmute::<std::cell::Ref<'_, Box<dyn Any>>, std::cell::Ref<'static, Box<dyn Any>>>(r) }
        });
        r.downcast_ref::<T>().expect("State type")
    }
}

impl<T: 'static> std::ops::DerefMut for Access<T> {
    fn deref_mut(&mut self) -> &mut T {
        assert!(self.id != SigId::MAX, "a $derived value is read-only");
        self.read.take();
        if self.write.is_none() {
            // SAFETY: as in `deref`.
            let w = self.cell.try_borrow_mut().unwrap_or_else(|_| overlap(self.at, "written while it's being read"));
            self.write = Some(unsafe { std::mem::transmute::<std::cell::RefMut<'_, Box<dyn Any>>, std::cell::RefMut<'static, Box<dyn Any>>>(w) });
        }
        self.write.as_mut().unwrap().downcast_mut::<T>().expect("State type")
    }
}

#[cold]
#[track_caller]
fn overlap(at: &std::panic::Location<'_>, what: &str) -> ! {
    panic!(
        "bd_ui: a reactive value was {what} in the same statement (at {at}).\n\
         The compiler handles `x = f(x)`, `x += x` and `x.push(x.len())`; other overlaps, like \
         `x.retain(|v| uses(x))`, need the read in a `let` first: `let n = x.len(); x.retain(|v| *v < n);`"
    )
}

impl<T: 'static> Drop for Access<T> {
    fn drop(&mut self) {
        self.read.take();
        if self.write.take().is_some() {
            with(|s| s.notify(self.id));
        }
    }
}

impl<T: std::fmt::Display + 'static> std::fmt::Display for State<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.with(|v| v.fmt(f))
    }
}

// ------------------------------------------------------------------ $derived

/// `$derived(expr)`: recomputed (lazily, on read) when what it read changed.
pub struct Derived<T> {
    obs: ObsId,
    out: SigId,
    _t: PhantomData<fn() -> T>,
}

impl<T> Clone for Derived<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Derived<T> {}

impl<T> PartialEq for Derived<T> {
    fn eq(&self, o: &Self) -> bool {
        self.out == o.out
    }
}
impl<T> Eq for Derived<T> {}

impl<T: 'static> Derived<T> {
    pub fn new(f: impl Fn() -> T + 'static) -> Self {
        let compute: Rc<dyn Fn() -> Box<dyn Any>> = Rc::new(move || Box::new(f()));
        let (obs, out) = with(|s| {
            let out = s.new_sig(Box::new(()));
            let obs = s.new_obs(ObsKind::Derived { out, compute });
            (obs, out)
        });
        Derived { obs, out, _t: PhantomData }
    }

    fn refresh(&self) {
        let compute = with(|s| match s.obs.get(self.obs as usize).and_then(Option::as_ref) {
            Some(Obs { stale: true, kind: ObsKind::Derived { compute, .. }, .. }) => Some(compute.clone()),
            _ => None,
        });
        if let Some(c) = compute {
            let v = tracked(self.obs, || c());
            let cell = with(|s| s.sig(self.out).value.clone());
            *cell.borrow_mut() = v;
        }
    }

    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        self.refresh();
        let c = with(|s| {
            s.track(self.out);
            s.sig(self.out).value.clone()
        });
        let b = c.borrow();
        f(b.downcast_ref::<T>().expect("Derived type"))
    }

    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.with(T::clone)
    }

    /// Read guard for compiled code (`shown` → `(*shown.access())`), like
    /// [`State::access`] but read-only.
    #[track_caller]
    pub fn access(&self) -> Access<T> {
        self.refresh();
        let cell = with(|s| {
            s.track(self.out);
            s.sig(self.out).value.clone()
        });
        Access { read: std::cell::OnceCell::new(), write: None, cell, id: SigId::MAX, at: std::panic::Location::caller(), _t: PhantomData }
    }
}

impl<T: std::fmt::Display + 'static> std::fmt::Display for Derived<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.with(|v| v.fmt(f))
    }
}

// ------------------------------------------------------------------ $effect

/// `$effect(|| …)`: runs at the next [`flush`] and again after what it read
/// changes. Return `Some(cleanup)` to run cleanup before the next run and on
/// destroy.
pub fn effect(f: impl FnMut() -> Option<Box<dyn FnOnce()>> + 'static) {
    with(|s| {
        let o = s.new_obs(ObsKind::Effect { run: Rc::new(RefCell::new(f)), cleanup: None });
        s.pending_effects.insert(o);
    });
}

/// What an `$effect` closure may return: nothing, or a cleanup closure
/// (`$effect(|| { …; move || cleanup })`).
pub trait IntoCleanup {
    fn into_cleanup(self) -> Option<Box<dyn FnOnce()>>;
}
impl IntoCleanup for () {
    fn into_cleanup(self) -> Option<Box<dyn FnOnce()>> {
        None
    }
}
impl<F: FnOnce() + 'static> IntoCleanup for F {
    fn into_cleanup(self) -> Option<Box<dyn FnOnce()>> {
        Some(Box::new(self))
    }
}

/// `$effect(f)` as compiled from `.svelte`: `f` returns `()` or a cleanup.
pub fn effect_with<R: IntoCleanup>(mut f: impl FnMut() -> R + 'static) {
    effect(move || f().into_cleanup())
}

/// Run pending effects (until none are left; effects may trigger effects).
pub fn flush() {
    for _ in 0..100 {
        let next = with(|s| s.pending_effects.pop_first());
        let Some(o) = next else { return };
        let job = with(|s| match s.obs.get_mut(o as usize).and_then(Option::as_mut) {
            Some(Obs { kind: ObsKind::Effect { run, cleanup }, .. }) => Some((run.clone(), cleanup.take())),
            _ => None,
        });
        let Some((run, cleanup)) = job else { continue };
        if let Some(c) = cleanup {
            untracked(c);
        }
        let new_cleanup = tracked(o, || (run.borrow_mut())());
        with(|s| {
            if let Some(Some(Obs { kind: ObsKind::Effect { cleanup, .. }, .. })) = s.obs.get_mut(o as usize) {
                *cleanup = new_cleanup;
            }
        });
    }
}

// ------------------------------------------------------------------ renders

/// A component's render scope: re-rendered by the runtime when stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RenderScope(ObsId);

impl RenderScope {
    pub fn new() -> Self {
        RenderScope(with(|s| s.new_obs(ObsKind::Render)))
    }

    /// Run a render, recording what it reads.
    pub fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        with(|s| {
            s.stale_renders.remove(&self.0);
        });
        tracked(self.0, f)
    }
}

impl Default for RenderScope {
    fn default() -> Self {
        Self::new()
    }
}

/// Render scopes whose inputs changed since they last ran.
pub fn take_stale_renders() -> Vec<RenderScope> {
    with(|s| std::mem::take(&mut s.stale_renders)).into_iter().map(RenderScope).collect()
}

pub fn has_pending_work() -> bool {
    with(|s| !s.stale_renders.is_empty() || !s.pending_effects.is_empty())
}

// ------------------------------------------------------------------ owners

/// Everything reactive created while an owner is current belongs to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner(u32);

impl Owner {
    pub fn new() -> Self {
        with(|s| {
            s.owners.push(Some(OwnerData::default()));
            Owner((s.owners.len() - 1) as u32)
        })
    }

    /// Run `f` with this owner current.
    pub fn scope<R>(&self, f: impl FnOnce() -> R) -> R {
        with(|s| s.owner_stack.push(self.0));
        struct Pop;
        impl Drop for Pop {
            fn drop(&mut self) {
                with(|s| {
                    s.owner_stack.pop();
                });
            }
        }
        let _pop = Pop;
        f()
    }

    /// Free everything this owner created; effect cleanups and
    /// [`on_cleanup`] callbacks run.
    pub fn dispose(self) {
        let Some(data) = with(|s| s.owners.get_mut(self.0 as usize).and_then(Option::take)) else { return };
        let mut cleanups: Vec<Box<dyn FnOnce()>> = data.cleanups;
        with(|s| {
            for &o in &data.obs {
                s.untrack(o);
                s.pending_effects.remove(&o);
                s.stale_renders.remove(&o);
                if let Some(Some(Obs { kind: ObsKind::Effect { cleanup, .. }, .. })) = s.obs.get_mut(o as usize) {
                    if let Some(c) = cleanup.take() {
                        cleanups.push(c);
                    }
                }
                s.obs[o as usize] = None;
            }
            for &g in &data.sigs {
                s.sigs[g as usize] = None;
            }
        });
        for c in cleanups {
            untracked(c);
        }
    }
}

impl Default for Owner {
    fn default() -> Self {
        Self::new()
    }
}

/// Run `f` when the current owner (the component being created) is
/// destroyed (Svelte's `onDestroy`). Outside an owner it never runs.
pub fn on_cleanup(f: impl FnOnce() + 'static) {
    with(|s| {
        if let Some(&o) = s.owner_stack.last() {
            if let Some(Some(d)) = s.owners.get_mut(o as usize) {
                d.cleanups.push(Box::new(f));
            }
        }
    });
}

/// Number of live reactive values (tests: leaks after unmount).
pub fn live_values() -> usize {
    with(|s| s.sigs.iter().filter(|x| x.is_some()).count())
}
