//! The previous egui inspector, kept for comparison while the bd_ui one
//! reaches parity: `cargo run -p inspector --features egui --bin bd-inspector-egui`.

#[path = "../client.rs"]
mod client;

use client::Client;
use devtools_protocol::*;
use eframe::egui::{self, Color32, RichText};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use bd_css::owned::OwnedTree;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() -> eframe::Result<()> {
    let discovery = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .or_else(default_discovery_path)
        .expect("cannot determine discovery file path");
    let mut viewport = egui::ViewportBuilder::default().with_inner_size([1100.0, 720.0]).with_title("BetterDiscord Inspector");
    // Inside BetterDiscord Inspector.app, macOS draws the icon from Assets.car
    // with light/dark/tinted/clear appearances; setting a PNG would override
    // that. Bare binaries (cargo run, other OSes) get the embedded PNG.
    viewport = if running_from_app_bundle() {
        // an *empty* icon tells eframe to set nothing (None would make it
        // fall back to the egui logo, which overrides the bundle icon)
        viewport.with_icon(egui::IconData::default())
    } else {
        viewport.with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png")).expect("valid icon png"))
    };
    eframe::run_native(
        "BetterDiscord Inspector",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(Inspector::new(cc.egui_ctx.clone(), discovery)))),
    )
}

fn running_from_app_bundle() -> bool {
    cfg!(target_os = "macos")
        && std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).is_some_and(|p| {
            p.parent().is_some_and(|d| d.ends_with("Contents/MacOS"))
                && p.ancestors().any(|a| a.extension().is_some_and(|e| e == "app"))
        })
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Elements,
    Views,
    Console,
    Plugins,
    Runtime,
}

#[derive(Clone, Copy)]
enum Pending {
    Hello,
    Info,
    Tree,
    Elements,
    Plugins,
    Logs,
    Ignore,
}

struct Inspector {
    ctx: egui::Context,
    discovery: PathBuf,
    client: Option<Client>,
    status: String,
    pending: HashMap<u64, Pending>,
    tab: Tab,

    info: Option<RuntimeInfo>,
    windows: Vec<WindowNode>,
    selected: Option<u64>,
    elements: Vec<ElementWindow>,
    el_selected: Option<u64>,
    el_filter: String,
    /// ancestors to force-open after a pick, and whether to scroll to the selection
    el_open: std::collections::HashSet<u64>,
    el_scroll: bool,
    /// Elements as a style tree (Phase A), for selectors and queries.
    el_tree: OwnedTree,
    el_index: HashMap<u64, usize>,
    el_query: String,
    el_query_result: Option<Result<HashSet<u64>, String>>,
    el_query_for: (String, usize),
    copied_at: Option<Instant>,
    picking: bool,
    hover: Option<PickEvent>,
    plugins: Vec<PluginEntry>,
    logs: Vec<LogLine>,
    log_filter: String,
    min_level: usize,
    auto_refresh: bool,
    last_refresh: Instant,
}

const LEVELS: [&str; 5] = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];
fn level_idx(l: &str) -> usize {
    LEVELS.iter().position(|x| *x == l).unwrap_or(2)
}
fn level_color(l: &str) -> Color32 {
    match l {
        "ERROR" => Color32::from_rgb(240, 90, 90),
        "WARN" => Color32::from_rgb(235, 190, 80),
        "DEBUG" | "TRACE" => Color32::GRAY,
        _ => Color32::from_rgb(150, 190, 255),
    }
}

impl Inspector {
    fn new(ctx: egui::Context, discovery: PathBuf) -> Self {
        let mut s = Inspector {
            ctx,
            discovery,
            client: None,
            status: "not connected".into(),
            pending: HashMap::new(),
            tab: Tab::Elements,
            info: None,
            windows: vec![],
            selected: None,
            elements: vec![],
            el_selected: None,
            el_filter: String::new(),
            el_open: Default::default(),
            el_scroll: false,
            el_tree: OwnedTree::default(),
            el_index: HashMap::new(),
            el_query: String::new(),
            el_query_result: None,
            el_query_for: (String::new(), usize::MAX),
            copied_at: None,
            picking: false,
            hover: None,
            plugins: vec![],
            logs: vec![],
            log_filter: String::new(),
            min_level: 2,
            auto_refresh: true,
            last_refresh: Instant::now(),
        };
        s.connect();
        s
    }

    fn connect(&mut self) {
        self.pending.clear();
        self.logs.clear();
        let ctx = self.ctx.clone();
        match Client::connect(&self.discovery, move || ctx.request_repaint()) {
            Ok(c) => {
                self.status = format!("connecting to pid {}…", c.discovery.pid);
                self.client = Some(c);
                self.pending.insert(1, Pending::Hello); // hello is always id 1
            }
            Err(e) => {
                self.client = None;
                self.status = format!("{e:#}");
            }
        }
    }

    fn call(&mut self, method: &str, params: Value, kind: Pending) {
        let Some(c) = self.client.as_mut() else { return };
        match c.send(method, params) {
            Ok(id) => {
                self.pending.insert(id, kind);
            }
            Err(e) => {
                self.status = format!("send failed: {e}");
                self.client = None;
            }
        }
    }

    fn refresh(&mut self) {
        self.last_refresh = Instant::now();
        self.call("runtime.info", Value::Null, Pending::Info);
        match self.tab {
            Tab::Views => self.call("views.tree", Value::Null, Pending::Tree),
            Tab::Elements => self.call("elements.tree", Value::Null, Pending::Elements),
            Tab::Plugins => self.call("plugins.list", Value::Null, Pending::Plugins),
            _ => {}
        }
    }

    fn highlight(&mut self, id: Option<u64>) {
        self.call("views.highlight", json!({ "id": id }), Pending::Ignore);
    }

    fn pump(&mut self) {
        let Some(c) = self.client.as_ref() else { return };
        let msgs: Vec<ServerMsg> = c.inbox.try_iter().collect();
        for m in msgs {
            match m {
                ServerMsg::Response { id, result, error } => {
                    let kind = self.pending.remove(&id).unwrap_or(Pending::Ignore);
                    if let Some(e) = error {
                        self.status = format!("error: {e}");
                        if matches!(kind, Pending::Hello) {
                            self.client = None;
                        }
                        continue;
                    }
                    let v = result.unwrap_or(Value::Null);
                    match kind {
                        Pending::Hello => {
                            self.status = format!("connected · pid {}", v["pid"]);
                            self.call("logs.recent", Value::Null, Pending::Logs);
                            self.call("logs.subscribe", Value::Null, Pending::Ignore);
                            self.refresh();
                        }
                        Pending::Info => self.info = serde_json::from_value(v).ok(),
                        Pending::Tree => self.windows = serde_json::from_value(v).unwrap_or_default(),
                        Pending::Elements => {
                            self.elements = serde_json::from_value(v).unwrap_or_default();
                            self.rebuild_style_tree();
                        }
                        Pending::Plugins => self.plugins = serde_json::from_value(v).unwrap_or_default(),
                        Pending::Logs => {
                            let mut l: Vec<LogLine> = serde_json::from_value(v).unwrap_or_default();
                            l.append(&mut self.logs);
                            self.logs = l;
                        }
                        Pending::Ignore => {}
                    }
                }
                ServerMsg::Event { event, data } => match event.as_str() {
                    "log" => {
                        if let Ok(l) = serde_json::from_value(data) {
                            self.logs.push(l);
                            if self.logs.len() > 5000 {
                                self.logs.drain(..1000);
                            }
                        }
                    }
                    "pick.hover" => self.hover = serde_json::from_value(data).ok(),
                    "pick.done" => {
                        self.picking = false;
                        self.hover = None;
                        if let Ok(ev) = serde_json::from_value::<PickEvent>(data) {
                            self.el_selected = Some(ev.id);
                            self.el_open = ev.path.iter().copied().collect();
                            self.el_scroll = true;
                            self.tab = Tab::Elements;
                            self.call("elements.tree", Value::Null, Pending::Elements);
                        }
                    }
                    "pick.cancelled" => {
                        self.picking = false;
                        self.hover = None;
                    }
                    "disconnected" => {
                        self.status = "disconnected (BetterDiscord quit?)".into();
                        self.client = None;
                    }
                    _ => {}
                },
            }
        }
    }

    // ------------------------------------------------------------- panels

    fn views_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Refresh tree").clicked() {
                self.call("views.tree", Value::Null, Pending::Tree);
            }
            if ui.button("Clear highlight").clicked() {
                self.selected = None;
                self.highlight(None);
            }
            ui.label(RichText::new("AppKit views only; Phoenix's UI is under the Elements tab").weak());
        });
        ui.separator();
        let mut clicked = None;
        let selected_node = self.selected.and_then(|id| self.windows.iter().find_map(|w| find(&w.root, id)).cloned());
        egui::Panel::right("details").resizable(true).default_size(320.0).show(ui, |ui| {
            ui.heading("Details");
            match &selected_node {
                Some(n) => {
                    egui::Grid::new("node").num_columns(2).striped(true).show(ui, |ui| {
                        row(ui, "class", &n.class);
                        row(ui, "id", &format!("{:#x}", n.id));
                        row(ui, "frame", &format!("x {:.0}  y {:.0}  w {:.0}  h {:.0}", n.frame[0], n.frame[1], n.frame[2], n.frame[3]));
                        row(ui, "hidden", &n.hidden.to_string());
                        row(ui, "flipped", &n.flipped.to_string());
                        row(ui, "layer", n.layer_class.as_deref().unwrap_or("—"));
                        row(ui, "identifier", n.identifier.as_deref().unwrap_or("—"));
                        row(ui, "children", &n.children.len().to_string());
                    });
                }
                None => {
                    ui.label(RichText::new("Select a view to inspect and highlight it in BetterDiscord.").weak());
                }
            }
        });
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            if self.windows.is_empty() {
                ui.label(RichText::new("No windows (or not loaded yet).").weak());
            }
            for w in &self.windows {
                let title = if w.title.is_empty() { "(untitled)".to_string() } else { w.title.clone() };
                egui::CollapsingHeader::new(RichText::new(format!("Window: {title}{}", if w.key { "  · key" } else { "" })).strong())
                    .id_salt(w.id)
                    .default_open(true)
                    .show(ui, |ui| view_node(ui, &w.root, self.selected, &mut clicked));
            }
        });
        if let Some(id) = clicked {
            self.selected = Some(id);
            self.highlight(Some(id));
        }
    }

    /// Mirror the element tree as a Phase A style tree (bd_css::a11y).
    fn rebuild_style_tree(&mut self) {
        fn add(t: &mut OwnedTree, idx: &mut HashMap<u64, usize>, parent: Option<usize>, n: &ElementNode) {
            let mut d = bd_css::a11y::node(
                &n.role,
                n.label.as_deref(),
                n.title.as_deref(),
                n.value.as_deref(),
                n.identifier.as_deref(),
                &n.states,
                n.view.as_deref(),
            );
            // Phase B: the real GPUI element (kind, #id, groups, views)
            if let Some(g) = &n.gpui {
                g.identity().apply(&mut d);
            }
            d.external = n.id;
            let i = t.add(parent, d);
            idx.insert(n.id, i);
            for c in &n.children {
                add(t, idx, Some(i), c);
            }
        }
        let mut t = OwnedTree::default();
        let mut idx = HashMap::new();
        for w in &self.elements {
            add(&mut t, &mut idx, None, &w.root);
        }
        self.el_tree = t;
        self.el_index = idx;
        self.el_query_for = (String::new(), usize::MAX); // force re-query
    }

    fn update_query(&mut self) {
        let key = (self.el_query.clone(), self.el_tree.len());
        if key == self.el_query_for {
            return;
        }
        self.el_query_for = key;
        let q = self.el_query.trim();
        self.el_query_result = if q.is_empty() {
            None
        } else {
            Some(bd_css::query::parse(q).map(|sel| {
                bd_css::query::query_all(&self.el_tree, &sel).into_iter().map(|i| self.el_tree.nodes[i].external).collect()
            }))
        };
    }

    fn start_pick(&mut self) {
        self.picking = true;
        self.hover = None;
        self.call("pick.start", Value::Null, Pending::Ignore);
    }

    fn stop_pick(&mut self) {
        self.picking = false;
        self.hover = None;
        self.call("pick.stop", Value::Null, Pending::Ignore);
    }

    fn elements_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let pick = egui::Button::new(if self.picking { "Picking… (Esc to cancel)" } else { "Pick element" }).selected(self.picking);
            if ui.add(pick).on_hover_text("Hover over BetterDiscord, click to select").clicked() {
                if self.picking { self.stop_pick() } else { self.start_pick() }
            }
            if ui.button("Refresh").clicked() {
                self.call("elements.tree", Value::Null, Pending::Elements);
            }
            if ui.button("Clear highlight").clicked() {
                self.el_selected = None;
                self.call("elements.highlight", json!({ "id": null }), Pending::Ignore);
            }
            ui.label("Find");
            ui.add(egui::TextEdit::singleline(&mut self.el_filter).desired_width(120.0).hint_text("text"));
            ui.label("Selector");
            ui.add(egui::TextEdit::singleline(&mut self.el_query).desired_width(220.0).hint_text("div[role=button]").font(egui::TextStyle::Monospace));
            self.update_query();
            match &self.el_query_result {
                Some(Ok(m)) => {
                    ui.label(RichText::new(format!("{} match{}", m.len(), if m.len() == 1 { "" } else { "es" })).color(Color32::from_rgb(110, 200, 120)));
                }
                Some(Err(e)) => {
                    ui.colored_label(level_color("ERROR"), e);
                }
                None => {}
            }
            if let Some(h) = &self.hover {
                ui.label(RichText::new(format!("{}  {}", h.role, h.label.as_deref().unwrap_or(""))).color(Color32::from_rgb(150, 190, 255)));
            }
        });
        if self.elements.iter().any(|w| w.truncated) {
            ui.colored_label(level_color("WARN"), "Tree truncated (node cap reached)");
        }
        ui.separator();

        let selected = self.el_selected.and_then(|id| self.elements.iter().find_map(|w| find_el(&w.root, id)).cloned());
        egui::Panel::right("el_details").resizable(true).default_size(340.0).show(ui, |ui| {
            ui.heading("Details");
            if let Some(&i) = selected.as_ref().and_then(|n| self.el_index.get(&n.id)) {
                let (unique, count) = bd_css::query::unique_selector(&self.el_tree, i);
                ui.label(RichText::new("Selector").weak());
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Label::new(RichText::new(&unique).monospace().color(Color32::from_rgb(150, 190, 255))).wrap());
                });
                ui.horizontal(|ui| {
                    if ui.button("Copy selector").clicked() {
                        ui.ctx().copy_text(unique.clone());
                        self.copied_at = Some(Instant::now());
                    }
                    if self.copied_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                        ui.label(RichText::new("copied").weak());
                    }
                    if count != 1 {
                        ui.colored_label(level_color("WARN"), format!("matches {count} elements"));
                    }
                });
                ui.add_space(6.0);
                let d = &self.el_tree.nodes[i];
                egui::Grid::new("el-css").num_columns(2).striped(true).show(ui, |ui| {
                    row(ui, "tag", &d.tag);
                    if !d.classes.is_empty() {
                        row(ui, "classes", &d.classes.iter().map(|c| format!(".{c}")).collect::<Vec<_>>().join(" "));
                    }
                    if let Some(id) = &d.id {
                        row(ui, "#id", id);
                    }
                    for (k, v) in &d.attrs {
                        row(ui, &format!("[{k}]"), v);
                    }
                    let st = bd_css::ElementState(d.state);
                    let states: Vec<&str> = [
                        (bd_css::ElementState::SELECTED, ":selected"),
                        (bd_css::ElementState::EXPANDED, ":expanded"),
                        (bd_css::ElementState::CHECKED, ":checked"),
                        (bd_css::ElementState::DISABLED, ":disabled"),
                        (bd_css::ElementState::FOCUS, ":focus"),
                    ]
                    .into_iter()
                    .filter(|(b, _)| st.has(*b))
                    .map(|(_, n)| n)
                    .collect();
                    row(ui, "states", if states.is_empty() { "—" } else { "" });
                    if !states.is_empty() {
                        ui.label("");
                        ui.monospace(states.join(" "));
                        ui.end_row();
                    }
                });
                ui.add_space(10.0);
                ui.label(RichText::new("AccessKit").weak());
            }
            match &selected {
                Some(n) => {
                    egui::Grid::new("el").num_columns(2).striped(true).show(ui, |ui| {
                        row(ui, "role", &n.role);
                        row(ui, "subrole", n.subrole.as_deref().unwrap_or("—"));
                        row(ui, "label", n.label.as_deref().unwrap_or("—"));
                        row(ui, "title", n.title.as_deref().unwrap_or("—"));
                        row(ui, "value", n.value.as_deref().unwrap_or("—"));
                        row(ui, "identifier", n.identifier.as_deref().unwrap_or("—"));
                        row(ui, "frame", &format!("x {:.0}  y {:.0}  w {:.0}  h {:.0}", n.frame[0], n.frame[1], n.frame[2], n.frame[3]));
                        row(ui, "children", &n.children.len().to_string());
                        row(ui, "id", &format!("{:#x}", n.id));
                    });
                }
                None => {
                    ui.label(RichText::new("Pick an element in BetterDiscord, or select one in the tree.").weak());
                }
            }
        });

        let filter = self.el_filter.to_lowercase();
        let matches = match &self.el_query_result {
            Some(Ok(m)) => Some(m.clone()),
            _ => None,
        };
        let mut clicked = None;
        let mut st = ElState { depth: 0, matches: matches.as_ref(), selected: self.el_selected, open: &self.el_open, scroll: &mut self.el_scroll, filter: &filter, clicked: &mut clicked };
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            if self.elements.is_empty() {
                ui.label(RichText::new("No GPUI windows yet (or tree still loading).").weak());
            }
            for w in &self.elements {
                let title = if w.title.is_empty() { "(untitled)".to_string() } else { w.title.clone() };
                ui.label(RichText::new(format!("Window: {title}")).strong());
                element_node(ui, &w.root, &mut st);
            }
        });
        self.el_open.clear();
        if let Some(id) = clicked {
            self.el_selected = Some(id);
            self.call("elements.highlight", json!({ "id": id }), Pending::Ignore);
        }
    }

    fn console_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Filter");
            ui.text_edit_singleline(&mut self.log_filter);
            egui::ComboBox::from_id_salt("lvl").selected_text(LEVELS[self.min_level]).show_ui(ui, |ui| {
                for (i, l) in LEVELS.iter().enumerate() {
                    ui.selectable_value(&mut self.min_level, i, *l);
                }
            });
            if ui.button("Clear").clicked() {
                self.logs.clear();
            }
            ui.label(RichText::new(format!("{} lines", self.logs.len())).weak());
        });
        ui.separator();
        let filter = self.log_filter.to_lowercase();
        let lines: Vec<&LogLine> = self
            .logs
            .iter()
            .filter(|l| level_idx(&l.level) >= self.min_level)
            .filter(|l| filter.is_empty() || l.message.to_lowercase().contains(&filter) || l.target.to_lowercase().contains(&filter))
            .collect();
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show_rows(ui, row_h, lines.len(), |ui, range| {
            for l in &lines[range] {
                ui.horizontal(|ui| {
                    let secs = (l.ts_ms / 1000) % 86400;
                    ui.monospace(RichText::new(format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)).weak());
                    ui.monospace(RichText::new(format!("{:5}", l.level)).color(level_color(&l.level)));
                    ui.monospace(RichText::new(&l.target).weak());
                    ui.monospace(&l.message);
                });
            }
        });
    }

    fn plugins_tab(&mut self, ui: &mut egui::Ui) {
        if ui.button("Refresh").clicked() {
            self.call("plugins.list", Value::Null, Pending::Plugins);
        }
        ui.separator();
        if self.plugins.is_empty() {
            ui.label(RichText::new("No plugins loaded. Build/install with `bd plugins`.").weak());
        }
        egui::Grid::new("plugins").num_columns(6).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
            for h in ["Name", "Version", "Author", "Description", "State", "Id"] {
                ui.strong(h);
            }
            ui.end_row();
            for p in &self.plugins {
                ui.label(&p.name);
                ui.label(&p.version);
                ui.label(&p.author);
                ui.label(&p.description);
                if p.failed {
                    ui.colored_label(level_color("ERROR"), "disabled (trapped)");
                } else {
                    ui.colored_label(Color32::from_rgb(110, 200, 120), "running");
                }
                ui.monospace(RichText::new(p.id.get(..8).unwrap_or(&p.id)).weak()).on_hover_text(&p.id);
                ui.end_row();
            }
        });
    }

    fn runtime_tab(&mut self, ui: &mut egui::Ui) {
        let Some(i) = &self.info else {
            ui.label(RichText::new("No runtime info yet.").weak());
            return;
        };
        egui::Grid::new("rt").num_columns(2).striped(true).show(ui, |ui| {
            row(ui, "BetterDiscord", &i.version);
            row(ui, "Phoenix build", i.phoenix_build.as_deref().unwrap_or("?"));
            row(ui, "pid", &i.pid.to_string());
            row(ui, "uptime", &format!("{:.0}s", i.uptime_ms as f64 / 1000.0));
            row(ui, "frames rendered", &i.frames.to_string());
            row(ui, "executable", &i.exe);
        });
        ui.add_space(12.0);
        ui.heading("Hooks & features");
        egui::Grid::new("hooks").num_columns(3).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
            for h in &i.hooks {
                if h.ok {
                    ui.colored_label(Color32::from_rgb(110, 200, 120), "✔");
                } else {
                    ui.colored_label(level_color("ERROR"), "✘");
                }
                ui.monospace(&h.name);
                ui.label(&h.detail);
                ui.end_row();
            }
        });
    }
}

fn row(ui: &mut egui::Ui, k: &str, v: &str) {
    ui.label(RichText::new(k).weak());
    ui.label(v);
    ui.end_row();
}

fn find(n: &ViewNode, id: u64) -> Option<&ViewNode> {
    if n.id == id {
        return Some(n);
    }
    n.children.iter().find_map(|c| find(c, id))
}

struct ElState<'a> {
    depth: usize,
    /// selector query matches (by element id), if a valid query is set
    matches: Option<&'a HashSet<u64>>,
    selected: Option<u64>,
    open: &'a std::collections::HashSet<u64>,
    scroll: &'a mut bool,
    filter: &'a str,
    clicked: &'a mut Option<u64>,
}

fn find_el(n: &ElementNode, id: u64) -> Option<&ElementNode> {
    if n.id == id {
        return Some(n);
    }
    n.children.iter().find_map(|c| find_el(c, id))
}

fn el_text(n: &ElementNode) -> String {
    let text = n.label.as_deref().or(n.title.as_deref()).or(n.value.as_deref()).unwrap_or("");
    let text: String = text.chars().take(80).collect();
    // the GPUI view itself reports AXUnknown; say what it is
    let role = if n.role == "AXUnknown" && n.children.iter().any(|c| c.role != "AXUnknown") { "GPUI view" } else { n.role.as_str() };
    if text.is_empty() { role.to_owned() } else { format!("{role}  \"{text}\"") }
}

fn el_matches(n: &ElementNode, f: &str) -> bool {
    f.is_empty()
        || el_text(n).to_lowercase().contains(f)
        || n.identifier.as_deref().is_some_and(|i| i.to_lowercase().contains(f))
}

fn subtree_matches(n: &ElementNode, f: &str) -> bool {
    el_matches(n, f) || n.children.iter().any(|c| subtree_matches(c, f))
}

fn subtree_in(n: &ElementNode, m: &HashSet<u64>) -> bool {
    m.contains(&n.id) || n.children.iter().any(|c| subtree_in(c, m))
}

fn element_node(ui: &mut egui::Ui, n: &ElementNode, st: &mut ElState<'_>) {
    if !st.filter.is_empty() && !subtree_matches(n, st.filter) {
        return;
    }
    if let Some(m) = st.matches {
        if !subtree_in(n, m) {
            return;
        }
    }
    let is_sel = st.selected == Some(n.id);
    let mut text = RichText::new(el_text(n)).monospace();
    if st.matches.is_some_and(|m| m.contains(&n.id)) {
        text = text.strong().color(Color32::from_rgb(110, 200, 120));
    } else if st.matches.is_some() {
        text = text.weak();
    } else if !el_matches(n, st.filter) {
        text = text.weak();
    } else if n.role == "AXButton" || n.role == "AXLink" {
        text = text.color(Color32::from_rgb(150, 190, 255));
    }
    let mut show_label = |ui: &mut egui::Ui| {
        let r = ui.selectable_label(is_sel, text.clone());
        if is_sel && *st.scroll {
            r.scroll_to_me(Some(egui::Align::Center));
            *st.scroll = false;
        }
        if r.clicked() {
            *st.clicked = Some(n.id);
        }
    };
    if n.children.is_empty() {
        show_label(ui);
        return;
    }
    let id = ui.make_persistent_id(("el", n.id));
    // first levels open by default so the tree is visible without clicking
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, st.depth < 4);
    if st.open.contains(&n.id) || !st.filter.is_empty() || st.matches.is_some() {
        state.set_open(true);
    }
    state
        .show_header(ui, |ui| show_label(ui))
        .body(|ui| {
            st.depth += 1;
            for c in &n.children {
                element_node(ui, c, st);
            }
            st.depth -= 1;
        });
}

fn view_node(ui: &mut egui::Ui, n: &ViewNode, selected: Option<u64>, clicked: &mut Option<u64>) {
    let mut label = n.class.clone();
    if let Some(l) = &n.layer_class {
        label += &format!("  ⟨{l}⟩");
    }
    if let Some(i) = &n.identifier {
        label += &format!("  #{i}");
    }
    let mut text = RichText::new(label).monospace();
    if n.hidden {
        text = text.weak();
    }
    if n.class.contains("GPUI") {
        text = text.color(Color32::from_rgb(150, 190, 255));
    }
    let is_sel = selected == Some(n.id);
    if n.children.is_empty() {
        if ui.selectable_label(is_sel, text).clicked() {
            *clicked = Some(n.id);
        }
        return;
    }
    let id = ui.make_persistent_id(n.id);
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
        .show_header(ui, |ui| {
            if ui.selectable_label(is_sel, text).clicked() {
                *clicked = Some(n.id);
            }
        })
        .body(|ui| {
            for c in &n.children {
                view_node(ui, c, selected, clicked);
            }
        });
}

impl eframe::App for Inspector {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        self.pump();
        if self.client.is_some() && self.auto_refresh && !self.picking && self.last_refresh.elapsed() > Duration::from_secs(2) {
            self.refresh();
        }
        ctx.request_repaint_after(Duration::from_millis(500));

        egui::Panel::top("top").show(root, |ui| {
            ui.horizontal(|ui| {
                ui.heading("BetterDiscord Inspector");
                ui.separator();
                let connected = self.client.is_some();
                ui.colored_label(if connected { Color32::from_rgb(110, 200, 120) } else { level_color("WARN") }, &self.status);
                if let Some(i) = &self.info {
                    ui.label(RichText::new(format!("Phoenix {} · {} frames", i.phoenix_build.as_deref().unwrap_or("?"), i.frames)).weak());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(if connected { "Reconnect" } else { "Connect" }).clicked() {
                        self.connect();
                    }
                    ui.checkbox(&mut self.auto_refresh, "auto-refresh");
                });
            });
            ui.horizontal(|ui| {
                for (t, name) in [(Tab::Elements, "Elements"), (Tab::Views, "Native views"), (Tab::Console, "Console"), (Tab::Plugins, "Plugins"), (Tab::Runtime, "Runtime")] {
                    if ui.selectable_label(self.tab == t, name).clicked() && self.tab != t {
                        self.tab = t;
                        self.refresh();
                    }
                }
            });
        });
        egui::CentralPanel::default().show(root, |ui| match self.tab {
            Tab::Elements => self.elements_tab(ui),
            Tab::Views => self.views_tab(ui),
            Tab::Console => self.console_tab(ui),
            Tab::Plugins => self.plugins_tab(ui),
            Tab::Runtime => self.runtime_tab(ui),
        });
    }
}
