<script lang="rust" module>
	use super::super::widgets::{Field, IconButton};
	use crate::session::{Details, Session, icon};
</script>

<script lang="rust">
	struct Props {
		details: Details,
	}

	let Props { details, ..rest } = $props();

	let session = get_context::<Session>().unwrap();
</script>

<div class="pane">
	{#if let Some((sel, count)) = &details.selector}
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
	{#each details.css as (k, v)}
		<Field name={k} value={v} mono />
	{/each}
</div>

<style>
	.pane {
		display: flex;
		flex-direction: column;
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
</style>
