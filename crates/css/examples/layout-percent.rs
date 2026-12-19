use bd_css::{
	Origin, PropertyId, StyleEngine, Value,
	owned::{NodeData, OwnedTree},
	values::Length,
};

fn main() {
	let mut args = std::env::args().skip(1);
	let id = args.next().expect("element ID");
	let css = std::fs::read_to_string(args.next().expect("stylesheet path")).unwrap();
	let mut engine = StyleEngine::new();
	engine.add_sheet(Origin::Theme, "layout probe", &css);
	let mut tree = OwnedTree::default();
	let mut data = NodeData::new("div");
	data.id = Some(id);
	let node = tree.add(None, data);
	let style = engine.compute(tree.node(node), None);
	for (name, property) in [("width", PropertyId::Width), ("height", PropertyId::Height)] {
		if let Some(Value::Length(Length::Percent(value))) = style.get(property) {
			println!("{name} {}", value / 100.0);
		}
	}
}
