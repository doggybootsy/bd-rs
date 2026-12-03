//! Matching cost on a theme-sized sheet (ignored: run with
//! `cargo test -p css --release --test bench_match -- --ignored --nocapture`).
use bd_css::owned::{NodeData, OwnedTree};
use bd_css::{Origin, StyleEngine};

fn sheet(rules: usize) -> String {
	let mut s = String::new();
	for k in 0..rules {
		match k % 5 {
			0 => s += &format!(".c{} {{ color: red; }}\n", k % 900),
			1 => s += &format!("#id{} {{ background-color: blue; }}\n", k % 300),
			2 => s += &format!(".c{} .c{} {{ padding: 2px; }}\n", k % 700, (k * 7) % 900),
			3 => s += &format!("div.c{}:hover {{ opacity: 0.5; }}\n", k % 800),
			_ => s += &format!("[role=button].c{} > text {{ font-size: 12px; }}\n", k % 600),
		}
	}
	s
}

fn tree(n: usize) -> OwnedTree {
	let mut t = OwnedTree::default();
	let mut parents = vec![];
	for i in 0..n {
		let mut d = NodeData::new(if i % 3 == 0 { "text" } else { "div" });
		d.classes = (0..5).map(|j| format!("c{}", (i * 13 + j * 101) % 1000)).collect();
		if i % 10 == 0 {
			d.id = Some(format!("id{}", i % 400));
		}
		let parent = if i == 0 { None } else { Some(parents[(i * 7919) % parents.len()]) };
		let k = t.add(parent, d);
		parents.push(k);
	}
	t
}

#[test]
#[ignore]
fn matching_a_theme_sized_sheet() {
	let mut e = StyleEngine::new();
	let (_, errs) = e.add_sheet(Origin::Theme, "big.css", &sheet(2000));
	assert!(errs.is_empty(), "{errs:?}");
	let t = tree(1000);
	let start = std::time::Instant::now();
	let mut matched = 0usize;
	for _ in 0..5 {
		for i in 0..t.len() {
			let s = e.compute(t.node(i), None);
			matched += s.props.len();
		}
	}
	let ms = start.elapsed().as_secs_f64() * 1000.0 / 5.0;
	println!("2000 rules × 1000 nodes: {ms:.2} ms per full restyle ({matched} props)");
}

#[test]
#[ignore]
fn computing_with_an_empty_sheet() {
	let mut e = StyleEngine::new();
	let _ = e.add_sheet(Origin::Theme, "empty.css", "");
	let t = tree(1000);
	let start = std::time::Instant::now();
	for _ in 0..5 {
		for i in 0..t.len() {
			let _ = e.compute(t.node(i), None);
		}
	}
	println!("empty sheet × 1000 nodes: {:.2} ms", start.elapsed().as_secs_f64() * 1000.0 / 5.0);
}
