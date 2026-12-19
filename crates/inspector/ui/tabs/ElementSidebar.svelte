<script lang="rust" module>
	use super::super::widgets::{Field, IconButton};
	use super::{BoxModel, PropertiesPane, StylesPane};
	use crate::session::{SIDES, Session, Side, icon};
</script>

<script lang="rust">
	struct Props {}
	let Props { ..rest } = $props();
	let session = get_context::<Session>().unwrap();
	let details = $derived(session.element_details());
	let styles = $derived(session.applied_styles());
</script>

<div class="side" {...rest}>
	<div class="subtabs">
		{#each SIDES as (s, name) (name)}
			<text class="subtab" class:active={session.side.get() == s} onclick={move |_| session.side.set(s)}>{name}</text>
		{/each}
	</div>
	<div class="body">
		{#if let Some(details) = details}
			{#if session.side.get() == Side::Overview}
				<PropertiesPane {details} />

				<text class="section">Layout</text>
				{#if let Some(st) = &styles}
					{#if let Some(frame) = details.frame}
						<BoxModel {frame} edges={st.box_edges()} />
					{:else}
						<text class="empty">No measured bounds for this scope.</text>
					{/if}
					<text class="section">Styles</text>
					<StylesPane styles={st.clone()} computed={true} />
				{/if}
			{:else if session.side.get() == Side::Styles}
				{#if let Some(st) = &styles}
					<StylesPane styles={st.clone()} computed={false} />
				{/if}
			{:else if session.side.get() == Side::Properties}
				<PropertiesPane {details} />
			{:else if session.side.get() == Side::Component}
				<text class="section">GPUI element</text>
				{#each details.gpui as (k, v)}
					<Field name={k} value={v} />
				{/each}
			{:else}
				<text class="section">Box model</text>
				{#if let Some(st) = &styles}
					{#if let Some(frame) = details.frame}
						<BoxModel {frame} edges={st.box_edges()} />
					{:else}
						<text class="empty">No measured bounds for this scope.</text>
					{/if}
				{/if}
			{/if}
		{:else}
			<text class="empty">Select an element in the tree, or pick one in BetterDiscord with the arrow at the top left.</text>
		{/if}
	</div>
</div>

<style>
	.side {
		display: flex;
		flex-direction: column;
		min-height: 0px;
		background-color: var(--bg);
	}
	.subtabs {
		display: flex;
		flex-direction: row;
		padding: 0px 4px;
		background-color: var(--toolbar);
		border-bottom: 1px solid var(--border);
	}
	.subtab {
		padding: 5px 9px;
		font-size: 12px;
		color: var(--muted);
		border-bottom: 2px solid transparent;
	}
	.subtab:hover {
		color: var(--text);
		background-color: var(--hover);
	}
	.subtab.active {
		color: var(--text);
		border-bottom-color: var(--accent);
	}
	.body {
		display: flex;
		flex-direction: column;
		flex: 1;
		overflow: scroll;
		padding: 6px 10px;
		gap: 2px;
	}
	.section {
		padding: 8px 0px 4px 0px;
		font-size: 11px;
		font-weight: 700;
		color: var(--muted);
	}
	.selector {
		flex: 1;
		font-family: monospace;
		font-size: 11px;
		color: var(--tag);
		padding-top: 5px;
	}
	.warn {
		color: var(--warn);
	}
	.empty {
		padding: 10px 0px;
		font-size: 12px;
		color: var(--muted);
	}
	.box {
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: 4px;
		margin-top: 6px;
		padding: 8px 14px 14px 14px;
		border: 1px dashed var(--muted);
		background-color: var(--box-outer);
		font-family: monospace;
		font-size: 11px;
	}
	.box-label {
		color: var(--muted);
	}
	.box-xy {
		color: var(--text);
	}
	.content-box {
		display: flex;
		justify-content: center;
		align-items: center;
		width: 160px;
		height: 40px;
		border: 1px solid var(--box-border);
		background-color: var(--box-content);
		color: var(--text);
	}
</style>
