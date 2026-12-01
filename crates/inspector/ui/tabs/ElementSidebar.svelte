<script lang="rust" module>
	use super::super::widgets::{Field, IconButton};
	use crate::session::{SIDES, Session, Side, icon};
</script>

<script lang="rust">
	struct Props {}
	let Props { ..rest } = $props();
	let session = get_context::<Session>().unwrap();
	let details = $derived(session.element_details());
</script>

<div class="side" {...rest}>
	<div class="subtabs">
		{#each SIDES as (s, name) (name)}
			<text class="subtab" class:active={session.side.get() == s} onclick={move |_| session.side.set(s)}>{name}</text>
		{/each}
	</div>
	<div class="body">
		{#if let Some(d) = details}
			{#if session.side.get() == Side::Properties}
				{#if let Some((sel, count)) = &d.selector}
					<text class="section">Unique selector</text>
					<div class="selector-row">
						<text class="selector">{sel}</text>
						<IconButton icon={icon("copy")} onclick={move |_| session.copy(sel.clone())} />
					</div>
					{#if session.copied.get()}
						<text class="note ok">Copied to the clipboard</text>
					{/if}
					{#if count != 1}
						<text class="note warn">Matches {count} elements</text>
					{/if}
				{/if}
				<text class="section">Element</text>
				{#each d.css as (k, v)}
					<Field name={k} value={v} mono />
				{/each}
			{:else if session.side.get() == Side::Component}
				<text class="section">GPUI element</text>
				{#each d.gpui as (k, v)}
					<Field name={k} value={v} />
				{/each}
			{:else}
				<text class="section">Bounds (window points)</text>
				<div class="box">
					<text class="box-label">position</text>
					<text class="box-xy">x {d.frame[0].round()} · y {d.frame[1].round()}</text>
					<div class="content-box">
						<text>{d.frame[2].round()} × {d.frame[3].round()}</text>
					</div>
				</div>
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
	.selector-row {
		display: flex;
		flex-direction: row;
		align-items: flex-start;
		gap: 4px;
	}
	.selector {
		flex: 1;
		font-family: monospace;
		font-size: 11px;
		color: var(--tag);
		padding-top: 5px;
	}
	.note {
		font-size: 11px;
	}
	.ok {
		color: var(--ok);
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
