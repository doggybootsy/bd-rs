use crate::damage::Rect;
use bd_css::Origin;
use bd_css::media::{MediaContext, Platform};
use bd_ui::{El, Font, TextMeasure, Ui, tags::div};
use std::sync::{Mutex, OnceLock, mpsc};

type Bounds = [Rect; 6];
const PANELS: [&str; 8] = ["titlebar", "server-rail", "sidebar-panel", "channel-header", "chat-panel", "members-panel", "user-panels", "composer-edge"];

struct PanelMeasure;

impl TextMeasure for PanelMeasure {
	fn measure(&self, _: &str, _: &Font, _: Option<f32>) -> (f32, f32) { (0.0, 0.0) }
}

fn solve(bounds: Bounds, sheets: &[String]) -> Option<Ui> {
	let mut ui = build(bounds, sheets, div())?;
	ui.frame(&PanelMeasure);
	Some(ui)
}

fn build(bounds: Bounds, sheets: &[String], content: El) -> Option<Ui> {
	let [title, rail, sidebar, header, chat, members] = bounds;
	let width = title[2];
	let height = members[3];
	if width == 0 || height == 0 || bounds.iter().any(|&[left, top, right, bottom]| {
		left > right || top > bottom || right > width || bottom > height
	}) { return None; }
	let panel = |name: &str| div().id(name).class("panel").child(div().class("content").id(format!("{name}-content")));
	let lists = div().id("lists").class("row").children([panel("server-rail"), panel("sidebar-panel")]);
	let mut navigation = div().id("navigation").class("column").child(lists);
	if sidebar[3] < height { navigation = navigation.child(panel("user-panels")); }
	let chat_panel = div().id("chat-panel").class("panel").child(content.class("content").id("chat-panel-content"));
	let mut conversation = div().id("conversation").class("column").child(chat_panel);
	if chat[3] < height { conversation = conversation.child(panel("composer-edge")); }
	let mut body = div().id("body").class("row").child(conversation);
	if members[2] > members[0] { body = body.child(panel("members-panel")); }
	let main = div().id("main").class("column").children([panel("channel-header"), body]);
	let workspace = div().id("workspace").class("row").children([navigation, main]);
	let mut ui = Ui::new(div().id("root").class("theme-dark").class("column").children([panel("titlebar"), workspace]));
	ui.set_media(MediaContext { width: width as f32, height: height as f32, platform: Platform::Windows, ..Default::default() });
	let base = format!(r#"
		#root {{ width: 100%; height: 100%; }}
		.row, .column, .panel {{ display: flex; min-width: 0; min-height: 0; }}
		.column, .panel {{ flex-direction: column; }}
		#workspace, #lists, #body, #main, #conversation, #sidebar-panel, #chat-panel, .content {{ flex-grow: 1; }}
		#main, #conversation {{ flex-basis: 0px; }}
		#titlebar {{ height: {}px; }}
		#server-rail {{ width: {}px; }}
		#sidebar-panel {{ width: {}px; }}
		#channel-header {{ height: {}px; }}
		#members-panel {{ width: {}px; }}
		#user-panels {{ height: {}px; }}
		#composer-edge {{ height: {}px; }}
	"#, title[3], rail[2] - rail[0], sidebar[2] - sidebar[0], header[3] - header[1],
		members[2] - members[0], height - sidebar[3], height - chat[3]);
	ui.add_stylesheet(Origin::Base, "measured", &base);
	for sheet in sheets { ui.add_stylesheet(Origin::Theme, "theme", sheet); }
	Some(ui)
}

static LAST: Mutex<Option<Bounds>> = Mutex::new(None);

pub fn invalidate() {
	*LAST.lock().unwrap() = None;
}

pub fn observe(bounds: Bounds) {
	static PROBE: OnceLock<Option<mpsc::SyncSender<Bounds>>> = OnceLock::new();
	let Some(sender) = PROBE.get_or_init(|| {
		std::env::var_os("BD_LAYOUT_TRACE")?;
		std::env::var_os("BD_HOVER_LOG")?;
		let (sender, receiver) = mpsc::sync_channel(1);
		std::thread::Builder::new().name("layout-trace".into()).spawn(move || {
			for measured in receiver {
				let Some(ui) = solve(measured, &crate::style::layout_sheets()) else { continue };
				for (name, native) in PANELS.into_iter().zip(with_footers(measured)) {
					let rect = |id: &str| ui.find(id).and_then(|node| ui.rect(node));
					let Some(target) = rect(&format!("#{name}")) else { continue };
					let content = rect(&format!("#{name}-content"));
					crate::hover::event(|| format!("reflow {name} native={native:?} target={target:?} content={content:?}"));
				}
			}
		}).ok()?;
		Some(sender)
	}) else { return };
	let mut last = LAST.lock().unwrap();
	if *last != Some(bounds) && sender.try_send(bounds).is_ok() { *last = Some(bounds); }
}

fn with_footers(bounds: Bounds) -> [Rect; 8] {
	let [title, rail, sidebar, header, chat, members] = bounds;
	let user = [rail[0], sidebar[3], sidebar[2], members[3]];
	let composer = [chat[0], chat[3], chat[2], members[3]];
	[title, rail, sidebar, header, chat, members, user, composer]
}

#[cfg(test)]
mod tests {
	use super::*;
	const SAMPLE: Bounds = [[0, 0, 1100, 30], [0, 30, 70, 650], [70, 30, 330, 650],
		[330, 30, 1100, 80], [330, 80, 850, 640], [850, 80, 1100, 700]];

	fn rect(ui: &Ui, selector: &str) -> bd_ui::Rect { ui.rect(ui.find(selector).unwrap()).unwrap() }
	#[test]
	fn no_rules_preserve_every_native_slot() {
		let ui = solve(SAMPLE, &[]).unwrap();
		for (name, [left, top, right, bottom]) in PANELS.into_iter().zip(with_footers(SAMPLE)) {
			let panel = rect(&ui, &format!("#{name}"));
			assert_eq!([panel.x, panel.y, panel.w, panel.h], [left, top, right - left, bottom - top].map(|value| value as f32), "{name}");
		}
	}

	#[test]
	fn changing_sidebar_remeasures_wrapped_chat() {
		struct Wrap;
		impl TextMeasure for Wrap {
			fn measure(&self, text: &str, _: &Font, max_width: Option<f32>) -> (f32, f32) {
				let natural = text.len() as f32 * 10.0;
				let width = max_width.unwrap_or(natural).clamp(1.0, natural);
				(width, (natural / width).ceil() * 20.0)
			}
		}
		let content = div().child(div().id("message").child(El::text("a".repeat(50))));
		let mut ui = build(SAMPLE, &[], content).unwrap();
		ui.frame(&Wrap);
		assert_eq!(rect(&ui, "#message").h, 20.0);
		ui.set_stylesheet("resize", "#sidebar-panel { width: 360px; }");
		ui.frame(&Wrap);
		assert_eq!(rect(&ui, "#message").h, 40.0);
		assert_eq!(rect(&ui, "#user-panels").w, 430.0);
	}

	#[test]
	fn width_padding_and_hit_testing_follow_layout() {
		let css = ".theme-dark { --side: 30%; } #sidebar-panel { width: 310px; padding: 5px 12px; } #body { gap: 8px; } #members-panel { width: var(--side); }";
		let ui = solve(SAMPLE, &[css.into()]).unwrap();
		let chat = rect(&ui, "#chat-panel");
		assert_eq!(chat.x, 380.0);
		assert_eq!(chat.w, 496.0);
		assert_eq!(rect(&ui, "#sidebar-panel-content").w, 286.0);
		assert_eq!(rect(&ui, "#composer-edge").x, chat.x);
		assert_eq!(ui.hit(350.0, 140.0), ui.find("#sidebar-panel-content"));
		assert_eq!(ui.hit(390.0, 140.0), ui.find("#chat-panel-content"));
	}

	#[test]
	fn measured_activity_and_member_widths_reflow_across_themes() {
		for sheet in [include_str!("../../../themes/midnight.native.theme.css"), include_str!("../../../themes/discordplus-background.native.theme.css")] {
			let mut widths = Vec::new();
			for edge in [1113, 1208] {
				let bounds = [[0, 0, 1473, 33], [0, 33, 73, 808], [73, 33, 370, 808], [370, 33, 1473, 82],
					[370, 82, edge, 808], [edge, 82, 1473, 874]];
				let ui = solve(bounds, &[sheet.into()]).unwrap();
				let chat = rect(&ui, "#chat-panel");
				let members = rect(&ui, "#members-panel");
				assert!(chat.x + chat.w < members.x);
				assert!(rect(&ui, "#members-panel-content").w < members.w);
				widths.push(chat.w);
			}
			assert_eq!(widths[1] - widths[0], 95.0);
		}
	}

	#[test]
	fn hidden_members_release_space_and_missing_footers_take_none() {
		let mut bounds = SAMPLE;
		bounds[5][0] = 1100;
		bounds[4][2] = 1100;
		bounds[4][3] = 700;
		let ui = solve(bounds, &[]).unwrap();
		assert!(ui.find("#members-panel").is_none());
		assert!(ui.find("#composer-edge").is_none());
		assert_eq!(rect(&ui, "#chat-panel"), bd_ui::Rect { x: 330.0, y: 80.0, w: 770.0, h: 620.0 });
	}
}
