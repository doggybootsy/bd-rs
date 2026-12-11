<script lang="rust" module>
	use super::super::widgets::IconButton;
	use crate::session::{Session, icon};
</script>

<script lang="rust">
	let session = get_context::<Session>().unwrap();
</script>

<div class="panel">
	<div class="toolbar">
		<IconButton icon={icon("refresh")} onclick={move |_| session.refresh_addons()} />
		<text class="hint">Changes apply now and are saved for the next launch.</text>
	</div>
	<div class="table">
		{#if session.renderer.get()}
			<div class="section">
				<text class="title">Themes</text>
				<text class="where">{session.addons.get().themes_dir}</text>
			</div>
			<div class="tr head">
				<text class="on">On</text>
				<text class="name">Name</text>
				<text class="ver">Version</text>
				<text class="author">Author</text>
				<text class="desc">Description</text>
				<text class="file">File</text>
			</div>
			{#each session.addons.get().themes as t (t.file.clone())}
				<div class="tr" class:off={!t.enabled}>
					<div class="on">
						<div class="box" class:checked={t.enabled} onclick={move |_| session.set_addon("theme", t.file.clone(), !t.enabled)}>{if t.enabled { "✓" } else { "" }}</div>
					</div>
					<text class="name">{t.name}</text>
					<text class="ver">{t.version}</text>
					<text class="author">{t.author}</text>
					<div class="desc">
						<text>{t.description}</text>
						{#each t.errors as e (e.clone())}
							<text class="err">{e}</text>
						{/each}
					</div>
					<text class="file">{t.file}</text>
				</div>
			{:else}
				<text class="empty">No themes. Put .theme.css files in the folder above.</text>
			{/each}
		{/if}
		<div class="section">
			<text class="title">Plugins</text>
		</div>
		<div class="tr head">
			<text class="on">On</text>
			<text class="name">Name</text>
			<text class="ver">Version</text>
			<text class="author">Author</text>
			<text class="desc">Description</text>
			<text class="file">Status</text>
		</div>
		{#each session.addons.get().plugins as p (p.id.clone())}
			<div class="tr" class:off={!p.enabled}>
				<div class="on">
					<div class="box" class:checked={p.enabled} onclick={move |_| session.set_addon("plugin", p.id.clone(), !p.enabled)}>{if p.enabled { "✓" } else { "" }}</div>
				</div>
				<text class="name">{p.name}</text>
				<text class="ver">{p.version}</text>
				<text class="author">{p.author}</text>
				<text class="desc">{p.description}</text>
				{#if p.failed}
					<text class="file err">● stopped (trapped)</text>
				{:else if p.enabled}
					<text class="file ok">● running</text>
				{:else}
					<text class="file">○ off</text>
				{/if}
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
	.section {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 10px;
		padding: 10px 10px 4px 10px;
	}
	.title {
		font-size: 13px;
		font-weight: 600;
	}
	.where {
		font-family: monospace;
		font-size: 11px;
		color: var(--muted);
	}
	.tr {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 12px;
		padding: 4px 10px;
		border-bottom: 1px solid var(--border-soft);
	}
	.tr:hover {
		background-color: var(--row-hover);
	}
	.tr.off {
		color: var(--muted);
	}
	.head {
		background-color: var(--toolbar);
		color: var(--muted);
		font-size: 11px;
	}
	.on {
		width: 24px;
	}
	.box {
		width: 12px;
		height: 12px;
		border-radius: 2px;
		border: 1px solid var(--muted);
		font-size: 10px;
		line-height: 12px;
		color: var(--bg);
		padding-left: 1px;
	}
	.box:hover {
		border-color: var(--text);
	}
	.box.checked {
		background-color: var(--accent);
		border-color: var(--accent);
	}
	.name {
		width: 160px;
	}
	.ver {
		width: 60px;
	}
	.author {
		width: 110px;
	}
	.desc {
		display: flex;
		flex-direction: column;
		flex: 1;
	}
	.file {
		width: 150px;
		font-family: monospace;
		font-size: 11px;
	}
	.ok {
		color: var(--ok);
	}
	.err {
		color: var(--err);
	}
	.empty {
		padding: 10px;
		color: var(--muted);
	}
</style>
