<script lang="rust" module>
	use super::super::widgets::{Check, IconButton, Splitter, TextField};
	use super::{ElementRow, ElementSidebar};
	use crate::session::{ElTree, Session, icon};
</script>

<script lang="rust">
	let session = get_context::<Session>().unwrap();
	let tree = ElTree::new(&session);
	set_context(tree);
	// the setting outlives the inspector
	$effect(move || {
		let _ = (session.stacked_boundaries.get(), session.hide_layout_boxes.get());
		session.save_settings();
	});
</script>

<div class="panel">
	<div class="main">
		<div class="toolbar">
			<IconButton icon={icon("refresh")} onclick={move |_| session.refresh_elements()} />
			<IconButton icon={icon("clear")} onclick={move |_| session.select_element(None)} />
			<TextField bind:value={session.el_filter} placeholder="Find by text" />
			<TextField bind:value={session.el_query} placeholder="CSS selector" mono class="query" />
			{#if let Some(Ok(m)) = tree.query.get()}
				<text class="count">{m.len()} match{if m.len() == 1 { "" } else { "es" }}</text>
			{:else if let Some(Err(e)) = tree.query.get()}
				<text class="error">{e}</text>
			{/if}
			<Check label="Stacked components" bind:checked={session.stacked_boundaries} />
			<Check label="Hide layout boxes" bind:checked={session.hide_layout_boxes} />
			<div class="spacer"></div>
			{#if session.picking.get()}
				{#if let Some(h) = session.hover.get()}
					<text class="hover">{h.role} {h.label.as_deref().unwrap_or("")}</text>
				{:else}
					<text class="hover">Hover over BetterDiscord, click to select (Esc cancels)</text>
				{/if}
			{/if}
		</div>
		{#if session.elements.get().iter().any(|w| w.truncated)}
			<text class="truncated">Tree truncated (node cap reached)</text>
		{/if}
		<div class="tree" tabindex="0" onmouseleave={move |_| session.hover_element(None)} onkeydown={move |e| {
			if session.tree_key(e.key.as_deref().unwrap_or_default(), &tree) {
				e.stop();
			}
		}}>
			{#each session.elements.get().iter().map(|w| (w.title.clone(), w.root.clone())) as (title, root)}
				<text class="window">{if title.is_empty() { "(untitled window)" } else { title.as_str() }}</text>
				<ElementRow node={root} depth={0} />
			{:else}
				<text class="empty">No GPUI windows yet (or the tree is still loading).</text>
			{/each}
		</div>
		<div class="crumbs">
			{#each session.element_path() as (id, crumb), i (id)}
				<text class="crumb" class:last={Some(id) == session.el_selected.get()} onclick={move |_| session.select_element(Some(id))}>{crumb}</text>
			{/each}
		</div>
	</div>
	<Splitter bind:width={session.side_w} min={240.0} max={900.0} />
	<ElementSidebar style={format!("width: {}px", session.side_w.get())} />
</div>

<style>
	.panel {
		display: flex;
		flex-direction: row;
		flex: 1;
		min-height: 0px;
	}
	.main {
		display: flex;
		flex-direction: column;
		flex: 1;
		min-width: 0px;
	}
	.toolbar {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 6px;
		padding: 4px 8px;
		background-color: var(--toolbar);
		border-bottom: 1px solid var(--border);
	}
	.query {
		width: 260px;
	}
	.count {
		font-size: 12px;
		color: var(--ok);
	}
	.error {
		font-size: 12px;
		color: var(--err);
	}
	.spacer {
		flex: 1;
	}
	.hover {
		font-size: 12px;
		color: var(--accent);
	}
	.truncated {
		padding: 3px 10px;
		font-size: 12px;
		color: var(--warn);
		background-color: var(--warn-bg);
	}
	.tree {
		display: flex;
		flex-direction: column;
		flex: 1;
		overflow: scroll;
		padding: 4px 0px;
	}
	.window {
		padding: 6px 10px 2px 10px;
		font-size: 11px;
		color: var(--muted);
	}
	.empty {
		padding: 10px;
		color: var(--muted);
	}
	.crumbs {
		display: flex;
		flex-direction: row;
		gap: 2px;
		padding: 3px 6px;
		min-height: 22px;
		overflow-x: scroll;
		scrollbar-width: thin;
		background-color: var(--toolbar);
		border-top: 1px solid var(--border);
	}
	.crumb {
		padding: 1px 5px;
		border-radius: 3px;
		font-family: monospace;
		font-size: 11px;
		color: var(--tag);
	}
	.crumb:hover {
		background-color: var(--hover);
	}
	.crumb.last {
		background-color: var(--selected);
		color: var(--text);
	}
</style>
