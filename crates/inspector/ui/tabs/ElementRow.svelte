<script lang="rust" module>
	use crate::session::{ENode, ElTree, Session, Shared, text_matches};
</script>

<script lang="rust">
	struct Props {
		node: Shared<ENode>,
		/// indent level (boundary rows add one each)
		depth: u32,
		/// tree level (what's open by default)
		level: u32,
	}
	let Props { node, depth, level = 0 } = $props();
	let session = get_context::<Session>().unwrap();
	let tree = get_context::<ElTree>().unwrap();

	let id = $derived(node.id);
	let shown = $derived(tree.shown.with(|s| s.as_ref().is_none_or(|s| s.contains(&id))));
	let filtering = $derived(tree.shown.with(|s| s.is_some()));
	let has_kids = $derived(!node.children.is_empty());
	let open = $derived(has_kids && (filtering || Session::is_open(session.el_open, id, level < 4)));
	let selected = $derived(session.el_selected.get() == Some(id));
	let hit = $derived(tree.hits.with(|h| h.as_ref().map(|h| h.contains(&id))));
	let dim = $derived(match hit {
		Some(h) => !h,
		None => !text_matches(&node, &tree.find.get()),
	});
	// where views/components start (like Chrome's #document in an iframe):
	// stacked, a row per type, each one level in; else one row for all
	let stacked = $derived(session.stacked_boundaries.get());
	let marks = $derived(if node.boundaries.is_empty() {
		0
	} else if stacked {
		node.boundaries.len() as u32
	} else {
		1
	});
	let base = $derived(depth + marks);
	let indent = $derived(format!("padding-left: {}px", 8 + base * 14));
	let reveal = $derived(if selected { session.picks.get().to_string() } else { String::new() });
</script>

{#if shown && node.layout_box && session.hide_layout_boxes.get()}
	<!-- layout boxes hidden: their contents take their place -->
	{#each node.children as c (c.id)}
		<ElementRow node={c} depth={depth} level={level} />
	{/each}
{:else if shown}
	{#if stacked}
		{#each node.boundaries as b, i (i)}
			<div
				class="row boundary"
				class:selected
				style={format!("padding-left: {}px", 8 + (depth + i as u32) * 14)}
				onmousedown={move |_| session.select_element(Some(id))}
				onmouseenter={move |_| session.hover_element(Some(id))}
			>
				<div class="caret"></div>
				<text class="badge" class:view={b.kind == "view"}>{b.kind}</text>
				<text class="bname plain">{b.name}</text>
				<text class="bmod">{b.module}</text>
			</div>
		{/each}
	{:else if !node.boundaries.is_empty()}
		<div
			class="row boundary"
			class:selected
			style={format!("padding-left: {}px", 8 + depth * 14)}
			onmousedown={move |_| session.select_element(Some(id))}
			onmouseenter={move |_| session.hover_element(Some(id))}
		>
			<div class="caret"></div>
			{#each node.boundaries as b, i (i)}
				{#if i > 0}
					<text class="sep">›</text>
				{/if}
				<text class="bname" class:view={b.kind == "view"}>{b.name}</text>
			{/each}
		</div>
	{/if}
	<div
		class="row"
		class:selected
		class:hit={hit == Some(true)}
		class:layout-box={node.layout_box}
		class:dim
		style={indent.clone()}
		reveal={reveal.clone()}
		onmousedown={move |_| session.select_element(Some(id))}
		onmouseenter={move |_| session.hover_element(Some(id))}
	>
		{#if has_kids}
			<div class="caret" onclick={move |e| {
				e.stop();
				Session::toggle(session.el_open, id, level < 4)
			}}>{if open { "▼" } else { "▶" }}</div>
		{:else}
			<div class="caret"></div>
		{/if}
		<text class="p">{"<"}</text>
		<text class="tag">{node.css.tag}</text>
		{#each node.attrs() as (k, v), i (i)}
			<text class="attr">{k}</text>
			<text class="p">="</text>
			<text class="value">{v}</text>
			<text class="p">"</text>
		{/each}
		<text class="p">{">"}</text>
		{#if let Some(t) = &node.content}
			<text class="content">{t}</text>
		{/if}
		{#if !has_kids}
			<text class="p">{"</"}</text>
			<text class="tag">{node.css.tag}</text>
			<text class="p">{">"}</text>
		{/if}
		{#if has_kids && !open}
			<text class="p">…{"</"}</text>
			<text class="tag">{node.css.tag}</text>
			<text class="p">{">"}</text>
		{/if}
		{#if selected}
			<text class="dollar">== $0</text>
		{/if}
	</div>
	{#if open}
		{#each node.children as c (c.id)}
			<ElementRow node={c} depth={base + 1} level={level + 1} />
		{/each}
		<div class="row closing" class:layout-box={node.layout_box} style={indent.clone()} onmouseenter={move |_| session.hover_element(Some(id))}>
			<div class="caret"></div>
			<text class="p">{"</"}</text>
			<text class="tag">{node.css.tag}</text>
			<text class="p">{">"}</text>
		</div>
	{/if}
{/if}

<style>
	.row {
		display: flex;
		flex-direction: row;
		align-items: center;
		padding-right: 10px;
		min-height: 18px;
		font-family: monospace;
		font-size: 11px;
		line-height: 16px;
	}
	.row:hover {
		background-color: var(--row-hover);
	}
	.row.selected {
		background-color: var(--selected);
	}
	.row.dim {
		opacity: 0.45;
	}
	/* no GPUI element of its own: shown, but quieter */
	.row.layout-box {
		opacity: 0.6;
	}
	.row.layout-box .tag {
		font-style: italic;
		color: var(--muted);
	}
	.row.hit .tag {
		color: var(--ok);
		font-weight: 700;
	}
	.caret {
		width: 12px;
		font-size: 8px;
		color: var(--muted);
		flex-shrink: 0;
	}
	.p {
		color: var(--punct);
		flex-shrink: 0;
	}
	.tag {
		color: var(--tag);
		flex-shrink: 0;
	}
	.attr {
		color: var(--attr);
		padding-left: 7px;
		flex-shrink: 0;
	}
	.value {
		color: var(--value);
		flex-shrink: 0;
	}
	.content {
		color: var(--text);
		flex-shrink: 0;
	}
	/* where views/components start: like Chrome's #document in an iframe */
	.row.boundary {
		font-family: system-ui;
	}
	.bname {
		flex-shrink: 0;
		padding: 0 5px;
		border-radius: 3px;
		line-height: 15px;
		color: var(--ok);
		background-color: rgba(129, 201, 149, 0.12);
	}
	.bname.view {
		color: var(--accent);
		background-color: var(--accent-bg);
	}
	/* stacked: a kind badge, the name, its module */
	.badge {
		flex-shrink: 0;
		padding: 0 5px;
		border-radius: 3px;
		font-size: 10px;
		line-height: 14px;
		color: var(--ok);
		background-color: rgba(129, 201, 149, 0.14);
	}
	.badge.view {
		color: var(--accent);
		background-color: var(--accent-bg);
	}
	.bname.plain {
		padding-left: 6px;
		color: var(--text);
		background-color: transparent;
		font-weight: 700;
	}
	.bmod {
		padding-left: 8px;
		color: var(--muted);
		min-width: 0;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.sep {
		flex-shrink: 0;
		padding: 0 4px;
		color: var(--muted);
	}
	.dollar {
		color: var(--muted);
		padding-left: 7px;
		flex-shrink: 0;
	}
</style>
