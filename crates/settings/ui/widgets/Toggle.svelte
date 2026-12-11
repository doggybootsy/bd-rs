<script lang="rust">
	struct Props {
		label: String,
		note: String,
		on: bool,
		onchange: Callback<bool>,
	}

	let Props { label, note = String::new(), on, onchange } = $props();
</script>

<div class="row" onclick={move |_| onchange.call(!on)}>
	<div class="text">
		<text class="label">{label}</text>
		{#if !note.is_empty()}
			<text class="note">{note}</text>
		{/if}
	</div>
	<div class="switch" class:on>
		<div class="knob"></div>
	</div>
</div>

<style>
	.row {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 16px;
		padding: 12px 0px;
		border-bottom: 1px solid var(--bd-border);
	}
	.text {
		display: flex;
		flex-direction: column;
		flex: 1;
		gap: 4px;
		min-width: 0px;
	}
	.label {
		color: var(--bd-heading);
		font-size: 15px;
		font-weight: 500;
	}
	.note {
		color: var(--bd-muted);
		font-size: 13px;
	}
	/* (keeps its size beside long text) */
	.switch {
		flex-shrink: 0;
		display: flex;
		flex-direction: row;
		justify-content: flex-start;
		width: 40px;
		height: 24px;
		padding: 3px;
		border-radius: 12px;
		background-color: var(--bd-off);
	}
	.switch.on {
		justify-content: flex-end;
		background-color: var(--bd-ok);
	}
	.knob {
		width: 18px;
		height: 18px;
		border-radius: 9px;
		background-color: #ffffff;
	}
</style>
