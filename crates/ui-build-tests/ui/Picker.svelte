<script lang="rust" module>
	use super::parts::{Panel, Row};

	#[derive(Clone, PartialEq)]
	pub struct Item {
		pub id: u64,
		pub name: String,
	}
</script>

<script lang="rust">
	struct Props {
		items: Vec<Item>,
	}
	let Props { items } = $props();

	let mut filter = $state(String::new());
	let mut selected: Option<u64> = $state(None);
	let shown = $derived(items.iter().filter(|i| i.name.contains(filter.as_str())).cloned().collect::<Vec<_>>());
</script>

<Panel title="Pick one">
	<input class="filter" bind:value={filter} placeholder="Filter" />
	{#each shown as item, i (item.id)}
		{@const odd = i % 2 == 1}
		<Row label={format!("{i}: {}", item.name)} selected={selected == Some(item.id)} onpick={move |_| selected = Some(item.id)} />
		{#if odd}<text class="odd">odd</text>{/if}
	{:else}
		<text class="none">No matches for "{filter}"</text>
	{/each}
	{#if let Some(id) = selected}
		<text class="status">selected #{id}</text>
	{/if}
</Panel>
