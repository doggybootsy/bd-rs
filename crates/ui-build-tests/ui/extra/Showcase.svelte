<script lang="rust" module>
	use super::store;
	use super::{Button, Table, TextField, Ticker};

	async fn load(ok: bool) -> Result<u32, String> {
		if ok { Ok(42) } else { Err("nope".into()) }
	}
</script>

<script lang="rust">
	let mut name = $state(String::from("Ada"));
	let mut clicks = store::counter(0);
	let mut generation = $state(0);
	let mut fail = $state(false);
</script>

<div class="showcase">
	<TextField label="Name" bind:value={name} class="named" placeholder="type" />
	<TextField label="Free" />
	<text class="name">hello {name}</text>

	<Button class="primary" style="padding: 4px" onclick={|_| clicks.update(|c| *c += 1)}>Click me</Button>
	<text class="clicks">{format!("{} clicks", clicks.get())}</text>

	{#snippet cell(n: u32)}<text class="cell">#{n}</text>{/snippet}
	<Table rows={vec![1, 2, 3]} row={cell} />
	<Table rows={Vec::new()} row={cell}>
		{#snippet empty()}<text class="no-rows">no rows</text>{/snippet}
	</Table>

	{#key generation}
		<Ticker />
	{/key}
	<div class="regen" onclick={|_| generation += 1}>regen</div>

	{#key fail}
		{#await load(!fail)}
			<text class="loading">loading</text>
		{:then v}
			<text class="loaded">value {v}</text>
		{:catch e}
			<text class="failed">error {e}</text>
		{/await}
	{/key}
	<div class="toggle-fail" onclick={|_| fail = !fail}>toggle</div>
</div>
