//! Shared state with rune sugar (reads are explicit here).
use bd_ui::State;

pub fn counter(start: i32) -> State<i32> {
    $state(start)
}
