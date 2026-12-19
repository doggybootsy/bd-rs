//! Read accessibility geometry in the selected Phoenix window.
use crate::process::{Session, visible_windows};
use anyhow::{Context, Result, bail, ensure};
use bd_css::owned::{NodeData, OwnedTree};
use bd_css::query;
use std::time::Duration;
use windows::Win32::Foundation::{E_NOTIMPL, POINT, RECT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Accessibility::{
	CUIAutomation8, IUIAutomation2, UIA_CONTROLTYPE_ID, UIA_HyperlinkControlTypeId as LINK, UIA_ListControlTypeId as LIST,
	UIA_GroupControlTypeId as GROUP, UIA_DocumentControlTypeId as DOCUMENT, UIA_EditControlTypeId as EDIT, UIA_PaneControlTypeId as PANE,
	UIA_ListItemControlTypeId as LIST_ITEM,
};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetPhysicalCursorPos, GetWindowThreadProcessId, WindowFromPhysicalPoint};

struct Apartment;
impl Drop for Apartment {
	fn drop(&mut self) {
		unsafe { CoUninitialize() };
	}
}

const LINKED_ROW: &str = "[role=list] > [role=list-item]:has(> [role=link])";

/// Takes the observed path in window-to-pointer order. This selector only
/// needs positive parent/child relationships along that path.
fn linked_row(kinds: impl Iterator<Item = UIA_CONTROLTYPE_ID>) -> Option<usize> {
	let mut tree = OwnedTree::default();
	let mut parent = None;
	for kind in kinds {
		let mut node = NodeData::new("div");
		let role = match kind {
			LIST => Some("list"),
			LIST_ITEM => Some("list-item"),
			LINK => Some("link"),
			_ => None,
		};
		if let Some(role) = role {
			node.attrs.push(("role".into(), role.into()));
		}
		parent = Some(tree.add(parent, node));
	}
	let selector = query::parse(LINKED_ROW).expect("valid built-in linked row selector");
	query::query_all(&tree, &selector).pop()
}

fn connect() -> Result<(Apartment, IUIAutomation2)> {
	unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.context("initializing UI Automation")?;
	let _apartment = Apartment;
	let automation: IUIAutomation2 = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }?;
	for result in unsafe { [automation.SetConnectionTimeout(1500), automation.SetTransactionTimeout(1500)] } {
		if let Err(e) = result
			&& e.code() != E_NOTIMPL
		{
			return Err(e).context("setting UI Automation timeouts");
		}
	}
	Ok((_apartment, automation))
}

const PANEL_IDS: &[&str] = &[
	"titlebar", "server-rail", "sidebar-panel", "channel-header", "chat-panel", "members-panel", "user-panels", "composer-edge",
	"sidebar-nav", "chat-messages-section", "members-list", "ch-wrap", "dm-wrap",
	"rail-home", "rail-guild", "rail-folder", "sidebar-channel", "chat-composer",
];

fn known_id(id: &str) -> Option<&'static str> {
	PANEL_IDS.iter().copied().find(|&name| name == id)
}

fn relative_edges(rect: RECT, origin: RECT) -> Option<[i32; 4]> {
	if rect.left >= rect.right || rect.top >= rect.bottom || rect.right <= origin.left || rect.left >= origin.right
		|| rect.bottom <= origin.top || rect.top >= origin.bottom { return None; }
	Some([rect.left - origin.left, rect.top - origin.top, rect.right - origin.left, rect.bottom - origin.top])
}

type Control = (UIA_CONTROLTYPE_ID, RECT, Option<&'static str>);

fn unique(mut candidates: impl Iterator<Item = RECT>) -> Option<RECT> {
	let first = candidates.next()?;
	candidates.next().is_none().then_some(first)
}

fn contains(outer: RECT, inner: RECT) -> bool {
	outer.left <= inner.left && outer.top <= inner.top && outer.right >= inner.right && outer.bottom >= inner.bottom
}

fn map_layout(controls: &[Control], content: RECT) -> Vec<(&'static str, RECT)> {
	let by_type = |kind| controls.iter().filter(move |entry| entry.0 == kind && contains(content, entry.1)).map(|entry| entry.1);
	let named = |kind, name| unique(controls.iter().filter(|entry| entry.0 == kind && entry.2 == Some(name)
		&& contains(content, entry.1)).map(|entry| entry.1));
	let mut result = Vec::new();
	if let Some(user) = named(GROUP, "user-panels") { result.push(("user-panels", user)); }
	let Some(composer) = named(EDIT, "chat-composer") else { return result };
	let Some(chat) = unique(by_type(DOCUMENT).filter(|doc| doc.left <= composer.left && doc.right >= composer.right
		&& doc.top < composer.top && doc.bottom <= composer.bottom)) else { return result };
	result.extend([("chat-document", chat), ("chat-composer", composer)]);
	if let Some(header) = unique(by_type(GROUP).filter(|group| group.left == chat.left && group.bottom == chat.top && group.right == content.right)) {
		result.push(("header-group", header));
	}
	if let Some(members) = unique(by_type(GROUP).filter(|group| group.left >= chat.right && group.top == chat.top
		&& group.right == content.right && group.bottom == content.bottom && by_type(LIST).any(|list| list == *group))) {
		result.push(("right-list-group", members));
	}
	result
}

pub struct LayoutSnapshot {
	pub window: usize,
	origin: RECT,
	content: RECT,
	controls: Vec<Control>,
	count: i32,
	identified: usize,
	matches: usize,
}

impl LayoutSnapshot {
	pub fn view(&self) -> devtools_protocol::ViewNode {
		use devtools_protocol::ViewNode;
		let geometry = |rect: RECT, parent: RECT| [
			f64::from(rect.left - parent.left), f64::from(rect.top - parent.top),
			f64::from(rect.right - rect.left), f64::from(rect.bottom - rect.top),
		];
		let roles = ["user-panels", "chat-document", "chat-composer", "header-group", "right-list-group"];
		let children = map_layout(&self.controls, self.content)
			.into_iter()
			.filter_map(|(role, rect)| {
				let slot = roles.iter().position(|&name| name == role)?;
				Some(ViewNode {
					id: (1 << 63) | (slot as u64 + 1),
					class: role.into(),
					frame: geometry(rect, self.content),
					hidden: false,
					flipped: false,
					layer_class: None,
					identifier: Some(role.into()),
					children: Vec::new(),
				})
			})
			.collect();
		ViewNode {
			id: 1 << 63,
			class: "Accessibility layout".into(),
			frame: geometry(self.content, self.origin),
			hidden: false,
			flipped: false,
			layer_class: None,
			identifier: None,
			children,
		}
	}
}

pub fn layout_snapshot(pid: u32) -> Result<LayoutSnapshot> {
	use windows::Win32::UI::Accessibility::{
		TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId,
		UIA_ProcessIdPropertyId,
	};
	let session = Session::running(Some(pid))?;
	let windows = visible_windows(pid)?;
	ensure!(windows.len() == 1, "expected one visible Phoenix window, found {}", windows.len());
	let window = *windows.iter().next().unwrap();
	let hwnd = windows::Win32::Foundation::HWND(window as _);
	let (_apartment, automation) = connect()?;
	let root = unsafe { automation.ElementFromHandle(hwnd) }?;
	ensure!(unsafe { root.CurrentProcessId() }? as u32 == pid, "window owner changed");
	let origin = unsafe { root.CurrentBoundingRectangle() }?;
	let cache = unsafe { automation.CreateCacheRequest() }?;
	for property in [UIA_ProcessIdPropertyId, UIA_ControlTypePropertyId, UIA_BoundingRectanglePropertyId, UIA_AutomationIdPropertyId] {
		unsafe { cache.AddProperty(property) }?;
	}
	let condition = unsafe { automation.CreateTrueCondition() }?;
	let nodes = unsafe { root.FindAllBuildCache(TreeScope_Descendants, &condition, &cache) }?;
	let count = unsafe { nodes.Length() }?;
	let mut identified = 0;
	let mut matches = 0;
	let mut controls = Vec::new();
	for index in 0..count {
		let node = unsafe { nodes.GetElement(index) }?;
		ensure!(unsafe { node.CachedProcessId() }? as u32 == pid, "unexpected control owner");
		let kind = unsafe { node.CachedControlType() }?;
		let id = unsafe { node.CachedAutomationId() }?.to_string();
		identified += usize::from(!id.is_empty());
		let known = known_id(&id);
		matches += usize::from(known.is_some());
		if known.is_none() && ![LIST, GROUP, PANE, DOCUMENT].contains(&kind) { continue; }
		let rect = unsafe { node.CachedBoundingRectangle() }?;
		if relative_edges(rect, origin).is_some() { controls.push((kind, rect, known)); }
	}
	ensure!(session.wait(0)?.is_none() && unsafe { root.CurrentBoundingRectangle() }? == origin, "window changed during snapshot");
	let panes: Vec<_> = controls.iter().filter(|entry| entry.0 == PANE).map(|entry| entry.1).collect();
	let content = unique(panes.iter().copied().filter(|rect| panes.iter().all(|other| contains(*rect, *other))))
		.context("no unique enclosing content pane")?;
	Ok(LayoutSnapshot { window, origin, content, controls, count, identified, matches })
}

pub fn layout_controls(pid: u32) -> Result<()> {
	let LayoutSnapshot { content, controls, count, identified, matches, .. } = layout_snapshot(pid)?;
	println!("content={}x{}", content.right - content.left, content.bottom - content.top);
	for (role, rect) in map_layout(&controls, content) {
		if let Some(edges) = relative_edges(rect, content) { println!("candidate={role} bounds={edges:?}"); }
	}
	for (kind, rect, known) in controls {
		if known.is_none() { continue; }
		if let Some(edges) = relative_edges(rect, content) {
			println!("type={} bounds={edges:?} automation_id={}", kind.0, known.unwrap_or("-"));
		}
	}
	println!("controls={count} nonempty_ids={identified} known_ids={matches}");
	Ok(())
}

pub fn pick(pid: Option<u32>) -> Result<()> {
	let session = Session::running(pid)?;
	let (_apartment, automation) = connect()?;
	// Asking for the root activates on-demand accessibility providers before the hit test.
	for hwnd in visible_windows(session.pid)? {
		let _ = unsafe { automation.ElementFromHandle(windows::Win32::Foundation::HWND(hwnd as _)) };
	}
	println!("Click inside Phoenix, then leave the pointer on a channel name.");
	for n in (1..=6).rev() {
		println!("Picking in {n}...");
		std::thread::sleep(Duration::from_secs(1));
	}
	let mut point = POINT::default();
	unsafe { GetPhysicalCursorPos(&mut point) }?;
	let hwnd = unsafe { GetAncestor(WindowFromPhysicalPoint(point), GA_ROOT) };
	let mut owner = 0;
	unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
	ensure!(owner == session.pid, "the pointer was outside the selected Phoenix window; try again");
	let root = unsafe { automation.ElementFromHandle(hwnd) }.context("reading the Phoenix accessibility root")?;
	let walker = unsafe { automation.RawViewWalker() }?;
	let mut current = unsafe { automation.ElementFromPoint(point) }.context("identifying the control under the pointer")?;
	let mut chain = Vec::new();
	loop {
		ensure!(
			unsafe { current.CurrentProcessId() }? as u32 == session.pid,
			"the control could not be traced back to the selected Phoenix window"
		);
		if unsafe { automation.CompareElements(&root, &current) }?.as_bool() {
			break;
		}
		ensure!(chain.len() < 64, "the accessibility ancestry exceeded 64 levels");
		let role = unsafe { current.CurrentLocalizedControlType() }
			.ok()
			.map(|s| s.to_string())
			.filter(|s| !s.is_empty());
		let kind = unsafe { current.CurrentControlType() }?;
		let r = unsafe { current.CurrentBoundingRectangle() }.context("reading the control bounds")?;
		chain.push((
			kind,
			format!(
				"{} (type {}), {} x {} px",
				role.as_deref().unwrap_or("control"),
				kind.0,
				r.right - r.left,
				r.bottom - r.top
			),
		));
		current = unsafe { walker.GetParentElement(&current) }.context("reading the parent control")?;
	}
	if chain.is_empty() {
		println!("WINDOW ONLY. Phoenix exposed its window at this point.");
	} else {
		println!("CONTROL FOUND. From the pointer up to the Phoenix window:");
		for (_, control) in &chain {
			println!("  {control}");
		}
		chain.reverse();
		if let Some(row) = linked_row(chain.iter().map(|(kind, _)| *kind)) {
			println!("CSS selector matched {LINKED_ROW}");
			println!("  {}", chain[row].1);
		}
	}
	if session.wait(0)?.is_some() {
		bail!("Phoenix exited during the check");
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn betterdirect_member_toggle_and_ambiguous_documents() {
		let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
		let content = rect(8, 0, 1481, 874);
		for (edge, field, visible) in [(1216, 993, true), (1481, 1258, false)] {
			let document = (DOCUMENT, rect(378, 82, edge, 824), None);
			let mut controls = vec![document, (EDIT, rect(450, 809, field, 865), Some("chat-composer")),
				(GROUP, rect(378, 33, 1481, 82), None), (GROUP, rect(16, 808, 370, 866), Some("user-panels"))];
			if visible {
				let members = rect(1217, 82, 1481, 874);
				controls.extend([(GROUP, members, None), (LIST, members, None)]);
			}
			let mapped = map_layout(&controls, content);
			assert_eq!(mapped.len(), 4 + usize::from(visible));
			assert_eq!(relative_edges(mapped[1].1, content), Some([370, 82, edge - 8, 824]));
			assert_eq!(mapped.iter().any(|entry| entry.0 == "right-list-group"), visible);
			controls.push(document);
			assert_eq!(map_layout(&controls, content), vec![("user-panels", controls[3].1)]);
		}
		assert_eq!(known_id("chat-composer-extra"), None);
	}

	#[test]
	fn matches_the_list_item_in_the_recorded_phoenix_channel_path() {
		// Region, navigation, list, list item, link, text on Windows x64.
		let path = [50033, 50026, 50008, 50007, 50005, 50020];
		assert_eq!(linked_row(path.into_iter().map(UIA_CONTROLTYPE_ID)), Some(3));
		// A navigation link outside a list item must not be reported as a row.
		assert_eq!(linked_row([50026, 50005, 50020].into_iter().map(UIA_CONTROLTYPE_ID)), None);
	}
}
