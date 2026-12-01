//! `{#await future}…{:then v}…{:catch e}…{/await}` compiles to the
//! [`Await`] component: it starts the future once, when it mounts (wrap the
//! block in `{#key …}` to start a new one when an input changes), shows
//! `pending` meanwhile and `then(value)` after. `{:catch}` is a `then` that
//! matches on a `Result`.

use crate::el::{Component, El};
use crate::props::Snippet;
use crate::reactive::State;
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

type Fut<T> = Pin<Box<dyn Future<Output = T>>>;

/// The future of an `{#await}`; only the first one an instance receives is
/// used, so it compares equal to any other.
pub struct FutureOnce<T>(Rc<RefCell<Option<Fut<T>>>>);

impl<T> FutureOnce<T> {
    pub fn new(f: impl Future<Output = T> + 'static) -> Self {
        FutureOnce(Rc::new(RefCell::new(Some(Box::pin(f)))))
    }
}
impl<T> Clone for FutureOnce<T> {
    fn clone(&self) -> Self {
        FutureOnce(self.0.clone())
    }
}
impl<T> PartialEq for FutureOnce<T> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

pub struct AwaitProps<T> {
    pub future: FutureOnce<T>,
    pub pending: Option<Snippet>,
    pub then: Option<Snippet<T>>,
}
impl<T> Clone for AwaitProps<T> {
    fn clone(&self) -> Self {
        AwaitProps { future: self.future.clone(), pending: self.pending.clone(), then: self.then.clone() }
    }
}
impl<T> PartialEq for AwaitProps<T> {
    fn eq(&self, o: &Self) -> bool {
        self.future == o.future && self.pending == o.pending && self.then == o.then
    }
}

pub struct Await<T: 'static> {
    props: State<AwaitProps<T>>,
    result: State<Option<T>>,
}

impl<T: Clone + 'static> Component for Await<T> {
    type Props = AwaitProps<T>;
    const PATH: &'static str = "bd_ui::Await";

    fn create(props: State<AwaitProps<T>>) -> Self {
        let result: State<Option<T>> = State::new(None);
        let fut = crate::reactive::untracked(|| props.with(|p| p.future.0.borrow_mut().take()));
        if let Some(fut) = fut {
            crate::task::spawn(async move {
                let v = fut.await;
                result.set(Some(v));
            });
        }
        Await { props, result }
    }

    fn render(&self) -> El {
        let p = self.props.get();
        match self.result.get() {
            Some(v) => p.then.as_ref().map(|t| t.render_with(v)).unwrap_or_else(|| El::fragment([])),
            None => p.pending.as_ref().map(|s| s.render()).unwrap_or_else(|| El::fragment([])),
        }
    }
}
