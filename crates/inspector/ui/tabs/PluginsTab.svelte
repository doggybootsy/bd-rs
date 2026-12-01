<script lang="rust" module>
	use super::super::widgets::IconButton;
	use crate::session::{Session, icon};
</script>

<script lang="rust">
	let session = get_context::<Session>().unwrap();
</script>

<div class="panel">
	<div class="toolbar">
		<IconButton icon={icon("refresh")} onclick={move |_| session.refresh_plugins()} />
		<text class="hint">WASM plugins loaded by BetterDiscord</text>
	</div>
	<div class="table">
		<div class="tr head">
			<text class="name">Name</text>
			<text class="ver">Version</text>
			<text class="author">Author</text>
			<text class="desc">Description</text>
			<text class="state">Status</text>
			<text class="pid">Id</text>
		</div>
		{#each session.plugins.get() as p (p.id.clone())}
			<div class="tr">
				<text class="name">{p.name}</text>
				<text class="ver">{p.version}</text>
				<text class="author">{p.author}</text>
				<text class="desc">{p.description}</text>
				{#if p.failed}
					<text class="state err">● disabled (trapped)</text>
				{:else}
					<text class="state ok">● running</text>
				{/if}
				<text class="pid" title={p.id.clone()}>{p.id.get(..8).unwrap_or(&p.id)}</text>
			</div>
		{:else}
			<text class="empty">No plugins loaded. Build and install them with `bd plugins`.</text>
		{/each}
	</div>
</div>

<style>
	.panel {
		display: flex;
		flex-direction: column;
		flex: 1;
		min-height: 0px;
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
	.table {
		display: flex;
		flex-direction: column;
		overflow: scroll;
		font-size: 12px;
	}
	.tr {
		display: flex;
		flex-direction: row;
		gap: 12px;
		padding: 4px 10px;
		border-bottom: 1px solid var(--border-soft);
	}
	.tr:hover {
		background-color: var(--row-hover);
	}
	.head {
		background-color: var(--toolbar);
		color: var(--muted);
		font-size: 11px;
	}
	.name {
		width: 150px;
	}
	.ver {
		width: 70px;
	}
	.author {
		width: 120px;
	}
	.desc {
		flex: 1;
	}
	.state {
		width: 140px;
	}
	.ok {
		color: var(--ok);
	}
	.err {
		color: var(--err);
	}
	.pid {
		width: 80px;
		font-family: monospace;
		font-size: 11px;
		color: var(--muted);
	}
	.empty {
		padding: 10px;
		color: var(--muted);
	}
</style>
