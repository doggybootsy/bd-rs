<script lang="rust">
	struct Props {
		rows: Vec<u32>,
		row: Snippet<u32>,
		empty: Option<Snippet>,
	}
	let Props { rows, row, empty } = $props();
</script>

<div class="table">
	{#each rows as r (r)}
		{@render row(r)}
	{:else}
		{#if let Some(e) = empty}{@render e()}{/if}
	{/each}
</div>
