// temporary: selectors against a captured gpui.tree (deleted after use)
#[test]
#[ignore]
fn live_query() {
    let Ok(p) = std::env::var("TREE") else { return };
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let ws: Vec<devtools_protocol::GpuiWindow> = serde_json::from_value(v["result"].clone()).unwrap();
    let mut t = bd_css::owned::OwnedTree::default();
    fn add(t: &mut bd_css::owned::OwnedTree, parent: Option<usize>, n: &devtools_protocol::GpuiNode) {
        let i = t.add(parent, n.identity().to_node());
        for c in &n.children {
            add(t, Some(i), c);
        }
    }
    for w in &ws {
        add(&mut t, None, &w.root);
    }
    for q in std::env::var("Q").unwrap().split(';') {
        let sel = bd_css::query::parse(q).unwrap();
        let hits = bd_css::query::query_all(&t, &sel);
        let first = hits.first().map(|&i| { let n = &t.nodes[i]; format!("{}{} .{}", n.tag, n.id.as_ref().map(|i| format!("#{i}")).unwrap_or_default(), n.classes.join(".")) });
        println!("{q:40} -> {} {}", hits.len(), first.unwrap_or_default());
    }
}
