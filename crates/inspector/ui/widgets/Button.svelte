<script lang="rust">
	struct Props {
		active: bool,
		children: Option<Snippet>,
	}
	
	let Props { active = false, children } = $props();
</script>

<div class="button" class:active tabindex="0">
	{#if let Some(c) = children}{@render c()}{/if}
</div>

<style>
	.button {
		padding: 3px 9px;
		border-radius: 4px;
		border: 1px solid var(--border);
		color: var(--text);
		font-size: 12px;
	}
	.button:hover {
		background-color: var(--hover);
	}
	.button:active {
		background-color: var(--active);
	}
	.button.active {
		background-color: var(--accent-bg);
		border-color: var(--accent);
		color: var(--accent);
	}
</style>
