<script lang="rust" module>
	use super::super::widgets::{Field, IconButton, Splitter};
	use super::ViewRow;
	use crate::session::{Session, icon};
</script>

<script lang="rust">
	let session = get_context::<Session>().unwrap();
	let details = $derived(session.view_details());
	let mut side_w = $state(320.0f32);
</script>

<div class="panel">
	<div class="main">
		<div class="toolbar">
			<IconButton icon={icon("refresh")} onclick={move |_| session.refresh_views()} />
			<IconButton icon={icon("clear")} onclick={move |_| session.select_view(None)} />
			<text class="hint">{if session.renderer.get() { "Native views. Phoenix elements are in Elements." } else { "Phoenix windows and accessibility geometry." }}</text>
		</div>
		<div class="tree">
			{#each session.views.get().iter().map(|w| (w.title.clone(), w.key, w.root.clone())) as (title, key, root)}
				<text class="window">{if title.is_empty() { "(untitled window)" } else { title.as_str() }}{if key { " · key window" } else { "" }}</text>
				<ViewRow node={root} depth={0} />
			{:else}
				<text class="empty">No windows (or not loaded yet).</text>
			{/each}
		</div>
	</div>
	<Splitter bind:width={side_w} min={220.0} max={800.0} />
	<div class="side" style={format!("width: {side_w}px")}>
		<text class="section">Properties</text>
		{#if let Some(fields) = details}
			{#each fields as (k, v)}
				<Field name={k} value={v} />
			{/each}
		{:else}
			<text class="empty">Select a view to inspect its properties.</text>
		{/if}
	</div>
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
		gap: 4px;
		padding: 2px 6px;
		background-color: var(--toolbar);
		border-bottom: 1px solid var(--border);
	}
	.hint {
		padding-left: 6px;
		font-size: 12px;
		color: var(--muted);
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
	.side {
		display: flex;
		flex-direction: column;
		overflow: scroll;
		padding: 6px 10px;
		gap: 2px;
	}
	.section {
		padding: 4px 0px 6px 0px;
		font-size: 11px;
		font-weight: 700;
		color: var(--muted);
	}
	.empty {
		padding: 10px 0px;
		font-size: 12px;
		color: var(--muted);
	}
</style>
