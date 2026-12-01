//! Standalone backend demo: styled boxes, a counter, a bound text input and a
//! scrolling keyed list, written against the runtime API by hand (what the
//! `.svelte` compiler will generate).
//!
//! `cargo run -p ui-gpui --example demo`

use bd_ui::reactive::State;
use bd_ui::tags::{div, input};
use bd_ui::{Component, El};

struct Demo {
    count: State<i32>,
    name: State<String>,
}

impl Component for Demo {
    type Props = ();
    const PATH: &'static str = "demo::Demo";
    fn create(_: State<()>) -> Self {
        Demo { count: State::new(0), name: State::new(String::from("world")) }
    }
    fn render(&self) -> El {
        let (count, name) = (self.count, self.name);
        let n = count.get();
        div().class("app").children([
            div().class("header").child(El::text(format!("Hello, {}!", name.get()))),
            div().class("row").children([
                div().class("button").onclick(move |_| count.update(|c| *c += 1)).child(El::text("Increment")),
                div().class("button secondary").onclick(move |_| count.set(0)).child(El::text("Reset")),
                div().class("count").child(El::text(format!("clicked {n} times"))),
            ]),
            input().class("field").bind_value(name).attr("placeholder", "Your name"),
            div().class("list").children((0..40).map(|i| {
                div().key(i).class("item").class_if("hot", i < n).child(El::text(format!("Row {i}{}", if i < n { "  ★" } else { "" })))
            })),
        ])
    }
}

const CSS: &str = r#"
.app { display: flex; flex-direction: column; gap: 12px; padding: 20px; width: 100%; height: 100%;
       background-color: #1e1f22; color: #dbdee1; font-family: system-ui; font-size: 14px; }
.header { font-size: 22px; font-weight: 700; color: #ffffff; }
.row { display: flex; flex-direction: row; gap: 8px; align-items: center; }
.button { padding: 8px 14px; border-radius: 6px; background-color: #5865f2; color: #ffffff; }
.button:hover { background-color: #4752c4; }
.button:active { background-color: #3c45a5; }
.button.secondary { background-color: #4e5058; }
.count { color: #b5bac1; }
.field { padding: 8px 10px; border-radius: 6px; border: 1px solid #3f4147; background-color: #111214; color: #ffffff; width: 280px; }
.field:focus { border-color: #5865f2; }
.list { display: flex; flex-direction: column; gap: 2px; overflow-y: scroll; flex: 1; border-radius: 8px;
        background-color: #2b2d31; padding: 6px; box-shadow: 0 4px 12px rgba(0, 0, 0, 0.4); }
.item { padding: 6px 10px; border-radius: 4px; }
.item:hover { background-color: #35373c; }
.item.hot { color: #f0b232; }
"#;

fn main() {
    let opts = bd_ui_gpui::Options { title: "bd_ui demo".into(), width: 520.0, height: 560.0, icon_png: None, icon_png_dark: None, custom_titlebar: false, stylesheets: vec![("demo.css".into(), CSS.into())] };
    bd_ui_gpui::run(opts, || El::component::<Demo>(()));
}
